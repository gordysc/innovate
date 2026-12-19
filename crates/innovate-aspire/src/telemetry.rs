//! Aspire dashboard HTTPS telemetry client for OTLP structured logs and trace spans.

use std::collections::HashSet;
use std::time::Duration;

use futures_util::StreamExt;
use innovate_core::telemetry::{LogEntry, Severity, Span, SpanEvent, SpanKind, SpanLink};
use innovate_core::{Event, EventSink};
use jiff::Timestamp;
use reqwest::header::{ACCEPT, HeaderMap, HeaderValue};
use serde::Deserialize;
use tokio::time::Instant;
use url::{Host, Url};

use crate::cli::redact_secrets;
use crate::resources::{DashboardInfo, SecretString};

const BATCH_INTERVAL: Duration = Duration::from_millis(50);
const BATCH_MAX_ITEMS: usize = 200;
const MAX_SEEN_SPANS: usize = 50_000;

/// Returns `true` only when `url` points to a loopback address (`localhost`, `*.localhost`,
/// `127.0.0.0/8` or `::1`). Self-signed certificates are accepted only for these hosts.
pub fn is_loopback_url(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(domain)) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            lower == "localhost" || lower.ends_with(".localhost")
        }
        None => false,
    }
}

/// Builds a rustls-backed HTTP client that accepts self-signed certificates only for loopback
/// URLs and refuses redirects so a loopback URL cannot redirect to a remote host without TLS
/// verification.
pub fn build_client(base_url: &str) -> Result<reqwest::Client, String> {
    let parsed = Url::parse(base_url).map_err(|e| format!("Invalid dashboard address: {e}"))?;
    let loopback = is_loopback_url(&parsed);
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .danger_accept_invalid_certs(loopback)
        .build()
        .map_err(|e| format!("Couldn't build HTTPS client: {e}"))
}

fn build_headers(api_key: Option<&SecretString>) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/x-ndjson, application/json"));
    if let Some(key) = api_key {
        let value = HeaderValue::from_str(key.expose()).map_err(|_| "Dashboard API key contains invalid header characters.".to_owned())?;
        headers.insert("x-api-key", value);
    }
    Ok(headers)
}

/// Follows `/api/telemetry/logs?follow=true` for one AppHost run until aborted.
pub async fn watch_logs(path: String, dashboard: DashboardInfo, events: EventSink, initial_reset: bool) {
    let url = format!("{}/api/telemetry/logs?follow=true", dashboard.base_url.trim_end_matches('/'));
    let client = match build_client(&dashboard.base_url) {
        Ok(c) => c,
        Err(reason) => {
            events(Event::TelemetryUnavailable { path, reason });
            return;
        }
    };
    let headers = match build_headers(dashboard.api_key.as_ref()) {
        Ok(h) => h,
        Err(reason) => {
            events(Event::TelemetryUnavailable { path, reason });
            return;
        }
    };

    let mut reset_pending = initial_reset;
    let mut last_id: Option<u64> = None;
    let mut fallback_id: u64 = 1;
    let mut backoff = Duration::from_millis(500);
    let mut last_error: Option<String> = None;

    loop {
        match client.get(&url).headers(headers.clone()).send().await {
            Ok(resp) if resp.status().is_success() => {
                backoff = Duration::from_millis(500);
                last_error = None;
                let mut stream = resp.bytes_stream();
                let mut buf: Vec<u8> = Vec::new();
                let mut batch: Vec<LogEntry> = Vec::new();
                let flush = tokio::time::sleep(BATCH_INTERVAL);
                tokio::pin!(flush);

                loop {
                    tokio::select! {
                        biased;
                        chunk = stream.next() => {
                            match chunk {
                                Some(Ok(bytes)) => {
                                    buf.extend_from_slice(&bytes);
                                    for line in drain_lines(&mut buf) {
                                        for entry in accept_otlp_logs_line(&line, &mut fallback_id, &mut last_id) {
                                            if batch.is_empty() {
                                                flush.as_mut().reset(Instant::now() + BATCH_INTERVAL);
                                            }
                                            batch.push(entry);
                                            if batch.len() >= BATCH_MAX_ITEMS {
                                                let entries = std::mem::take(&mut batch);
                                                let reset = std::mem::take(&mut reset_pending);
                                                events(Event::Logs { path: path.clone(), reset, entries });
                                            }
                                        }
                                    }
                                }
                                Some(Err(error)) => {
                                    tracing::debug!(error = %redact_secrets(&error.to_string()), "telemetry logs stream interrupted");
                                    break;
                                }
                                None => {
                                    if !buf.is_empty() {
                                        let tail = String::from_utf8_lossy(&buf);
                                        batch.extend(accept_otlp_logs_line(tail.trim(), &mut fallback_id, &mut last_id));
                                        buf.clear();
                                    }
                                    break;
                                }
                            }
                        }
                        () = &mut flush, if !batch.is_empty() => {
                            let entries = std::mem::take(&mut batch);
                            let reset = std::mem::take(&mut reset_pending);
                            events(Event::Logs { path: path.clone(), reset, entries });
                        }
                    }
                }

                if !batch.is_empty() {
                    let reset = std::mem::take(&mut reset_pending);
                    events(Event::Logs { path: path.clone(), reset, entries: batch });
                }
            }
            Ok(resp) => {
                let reason = format!("Dashboard logs API returned HTTP {}", resp.status().as_u16());
                if last_error.as_deref() != Some(reason.as_str()) {
                    last_error = Some(reason.clone());
                    events(Event::TelemetryUnavailable { path: path.clone(), reason });
                }
            }
            Err(error) => {
                let reason = format!("Couldn't connect to dashboard logs API: {}", redact_secrets(&error.to_string()));
                if last_error.as_deref() != Some(reason.as_str()) {
                    last_error = Some(reason.clone());
                    events(Event::TelemetryUnavailable { path: path.clone(), reason });
                }
            }
        }

        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(5));
    }
}

/// Follows `/api/telemetry/spans?follow=true` for one AppHost run until aborted.
pub async fn watch_spans(path: String, dashboard: DashboardInfo, events: EventSink, initial_reset: bool) {
    let url = format!("{}/api/telemetry/spans?follow=true", dashboard.base_url.trim_end_matches('/'));
    let client = match build_client(&dashboard.base_url) {
        Ok(c) => c,
        Err(reason) => {
            events(Event::TelemetryUnavailable { path, reason });
            return;
        }
    };
    let headers = match build_headers(dashboard.api_key.as_ref()) {
        Ok(h) => h,
        Err(reason) => {
            events(Event::TelemetryUnavailable { path, reason });
            return;
        }
    };

    let mut reset_pending = initial_reset;
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut backoff = Duration::from_millis(500);
    let mut last_error: Option<String> = None;

    loop {
        match client.get(&url).headers(headers.clone()).send().await {
            Ok(resp) if resp.status().is_success() => {
                backoff = Duration::from_millis(500);
                last_error = None;
                let mut stream = resp.bytes_stream();
                let mut buf: Vec<u8> = Vec::new();
                let mut batch: Vec<Span> = Vec::new();
                let flush = tokio::time::sleep(BATCH_INTERVAL);
                tokio::pin!(flush);

                loop {
                    tokio::select! {
                        biased;
                        chunk = stream.next() => {
                            match chunk {
                                Some(Ok(bytes)) => {
                                    buf.extend_from_slice(&bytes);
                                    for line in drain_lines(&mut buf) {
                                        if let Ok(spans) = parse_otlp_spans_line(&line) {
                                            for span in spans {
                                                let key = (span.trace_id.clone(), span.span_id.clone());
                                                if seen.len() >= MAX_SEEN_SPANS {
                                                    seen.clear();
                                                }
                                                if !seen.insert(key) {
                                                    continue;
                                                }
                                                if batch.is_empty() {
                                                    flush.as_mut().reset(Instant::now() + BATCH_INTERVAL);
                                                }
                                                batch.push(span);
                                                if batch.len() >= BATCH_MAX_ITEMS {
                                                    let spans = std::mem::take(&mut batch);
                                                    let reset = std::mem::take(&mut reset_pending);
                                                    events(Event::Spans { path: path.clone(), reset, spans });
                                                }
                                            }
                                        }
                                    }
                                }
                                Some(Err(error)) => {
                                    tracing::debug!(error = %redact_secrets(&error.to_string()), "telemetry spans stream interrupted");
                                    break;
                                }
                                None => {
                                    if !buf.is_empty() {
                                        let tail = String::from_utf8_lossy(&buf);
                                        if let Ok(spans) = parse_otlp_spans_line(tail.trim()) {
                                            for span in spans {
                                                if seen.insert((span.trace_id.clone(), span.span_id.clone())) {
                                                    batch.push(span);
                                                }
                                            }
                                        }
                                        buf.clear();
                                    }
                                    break;
                                }
                            }
                        }
                        () = &mut flush, if !batch.is_empty() => {
                            let spans = std::mem::take(&mut batch);
                            let reset = std::mem::take(&mut reset_pending);
                            events(Event::Spans { path: path.clone(), reset, spans });
                        }
                    }
                }

                if !batch.is_empty() {
                    let reset = std::mem::take(&mut reset_pending);
                    events(Event::Spans { path: path.clone(), reset, spans: batch });
                }
            }
            Ok(resp) => {
                let reason = format!("Dashboard traces API returned HTTP {}", resp.status().as_u16());
                if last_error.as_deref() != Some(reason.as_str()) {
                    last_error = Some(reason.clone());
                    events(Event::TelemetryUnavailable { path: path.clone(), reason });
                }
            }
            Err(error) => {
                let reason = format!("Couldn't connect to dashboard traces API: {}", redact_secrets(&error.to_string()));
                if last_error.as_deref() != Some(reason.as_str()) {
                    last_error = Some(reason.clone());
                    events(Event::TelemetryUnavailable { path: path.clone(), reason });
                }
            }
        }

        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(5));
    }
}

fn drain_lines(buf: &mut Vec<u8>) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    while let Some(rel) = buf[start..].iter().position(|&b| b == b'\n') {
        let end = start + rel;
        let slice = &buf[start..end];
        let trimmed = String::from_utf8_lossy(slice).trim().to_owned();
        if !trimmed.is_empty() {
            out.push(trimmed);
        }
        start = end + 1;
    }
    if start > 0 {
        buf.drain(..start);
    }
    out
}

// --- OTLP JSON types ---

#[derive(Deserialize)]
#[serde(untagged)]
enum OtlpLogsEnvelope {
    Wrapped { data: OtlpLogsData },
    Direct(OtlpLogsData),
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OtlpLogsData {
    #[serde(default)]
    resource_logs: Vec<OtlpResourceLogs>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OtlpResourceLogs {
    #[serde(default)]
    resource: OtlpResource,
    #[serde(default)]
    scope_logs: Vec<OtlpScopeLogs>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OtlpScopeLogs {
    #[serde(default)]
    scope: OtlpScope,
    #[serde(default)]
    log_records: Vec<OtlpLogRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OtlpLogRecord {
    #[serde(default)]
    time_unix_nano: Option<NanoTime>,
    #[serde(default)]
    observed_time_unix_nano: Option<NanoTime>,
    #[serde(default)]
    severity_number: Option<SeverityInput>,
    #[serde(default)]
    severity_text: Option<String>,
    #[serde(default)]
    body: Option<OtlpAnyValue>,
    #[serde(default)]
    attributes: Vec<OtlpKeyValue>,
    #[serde(default)]
    trace_id: Option<String>,
    #[serde(default)]
    span_id: Option<String>,
    #[serde(default)]
    event_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OtlpSpansEnvelope {
    Wrapped { data: OtlpSpansData },
    Direct(OtlpSpansData),
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OtlpSpansData {
    #[serde(default)]
    resource_spans: Vec<OtlpResourceSpans>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OtlpResourceSpans {
    #[serde(default)]
    resource: OtlpResource,
    #[serde(default)]
    scope_spans: Vec<OtlpScopeSpans>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OtlpScopeSpans {
    #[serde(default)]
    scope: OtlpScope,
    #[serde(default)]
    spans: Vec<OtlpSpan>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OtlpSpan {
    #[serde(default)]
    trace_id: String,
    #[serde(default)]
    span_id: String,
    #[serde(default)]
    parent_span_id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    kind: Option<SpanKindInput>,
    #[serde(default)]
    start_time_unix_nano: Option<NanoTime>,
    #[serde(default)]
    end_time_unix_nano: Option<NanoTime>,
    #[serde(default)]
    attributes: Vec<OtlpKeyValue>,
    #[serde(default)]
    events: Vec<OtlpSpanEvent>,
    #[serde(default)]
    links: Vec<OtlpSpanLink>,
    #[serde(default)]
    status: Option<OtlpStatus>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OtlpSpanEvent {
    #[serde(default)]
    name: String,
    #[serde(default)]
    time_unix_nano: Option<NanoTime>,
    #[serde(default)]
    attributes: Vec<OtlpKeyValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OtlpSpanLink {
    #[serde(default)]
    trace_id: String,
    #[serde(default)]
    span_id: String,
}

#[derive(Deserialize)]
struct OtlpStatus {
    #[serde(default)]
    code: Option<StatusCodeInput>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Default, Deserialize)]
struct OtlpResource {
    #[serde(default)]
    attributes: Vec<OtlpKeyValue>,
}

#[derive(Default, Deserialize)]
struct OtlpScope {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct OtlpKeyValue {
    #[serde(default)]
    key: String,
    #[serde(default)]
    value: Option<OtlpAnyValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OtlpAnyValue {
    string_value: Option<String>,
    int_value: Option<IntOrString>,
    double_value: Option<f64>,
    bool_value: Option<bool>,
    bytes_value: Option<String>,
    array_value: Option<OtlpArrayValue>,
    kvlist_value: Option<OtlpKvList>,
}

#[derive(Deserialize)]
struct OtlpArrayValue {
    #[serde(default)]
    values: Vec<OtlpAnyValue>,
}

#[derive(Deserialize)]
struct OtlpKvList {
    #[serde(default)]
    values: Vec<OtlpKeyValue>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum IntOrString {
    Int(i64),
    Str(String),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum NanoTime {
    Str(String),
    Int(i64),
    UInt(u64),
}

impl NanoTime {
    fn to_timestamp(&self) -> Option<Timestamp> {
        let nanos: i128 = match self {
            Self::Str(s) => s.trim().parse().ok()?,
            Self::Int(i) => i128::from(*i),
            Self::UInt(u) => i128::from(*u),
        };
        if nanos == 0 {
            return None;
        }
        Timestamp::from_nanosecond(nanos).ok()
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SeverityInput {
    Num(i64),
    Text(String),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SpanKindInput {
    Num(i64),
    Text(String),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StatusCodeInput {
    Num(i64),
    Text(String),
}

impl OtlpAnyValue {
    fn to_display_string(&self) -> String {
        if let Some(s) = &self.string_value {
            return s.clone();
        }
        if let Some(i) = &self.int_value {
            return match i {
                IntOrString::Int(n) => n.to_string(),
                IntOrString::Str(s) => s.clone(),
            };
        }
        if let Some(d) = self.double_value {
            return d.to_string();
        }
        if let Some(b) = self.bool_value {
            return b.to_string();
        }
        if let Some(bytes) = &self.bytes_value {
            return bytes.clone();
        }
        if let Some(arr) = &self.array_value {
            let parts: Vec<String> = arr.values.iter().map(Self::to_display_string).collect();
            return format!("[{}]", parts.join(", "));
        }
        if let Some(kv) = &self.kvlist_value {
            let parts: Vec<String> = kv
                .values
                .iter()
                .map(|item| format!("{}={}", item.key, item.value.as_ref().map_or_else(String::new, Self::to_display_string)))
                .collect();
            return format!("{{{}}}", parts.join(", "));
        }
        String::new()
    }
}

fn resource_identity(attrs: &[OtlpKeyValue]) -> (String, String) {
    let mut name = String::new();
    let mut instance = String::new();
    for kv in attrs {
        let Some(val) = &kv.value else {
            continue;
        };
        match kv.key.as_str() {
            "service.name" => name = val.to_display_string(),
            "service.instance.id" => instance = val.to_display_string(),
            _ => {}
        }
    }
    (name, instance)
}

fn parse_severity(num: Option<&SeverityInput>, text: Option<&str>) -> Severity {
    if let Some(input) = num {
        match input {
            SeverityInput::Num(n) if *n > 0 => return Severity::from_number(*n),
            SeverityInput::Text(s) => {
                if let Some(sev) = severity_from_text(s) {
                    return sev;
                }
            }
            _ => {}
        }
    }
    text.and_then(severity_from_text).unwrap_or(Severity::Information)
}

fn severity_from_text(text: &str) -> Option<Severity> {
    let lower = text.trim().to_ascii_lowercase();
    if lower.contains("trace") {
        Some(Severity::Trace)
    } else if lower.contains("debug") {
        Some(Severity::Debug)
    } else if lower.contains("warn") {
        Some(Severity::Warning)
    } else if lower.contains("fatal") || lower.contains("crit") {
        Some(Severity::Critical)
    } else if lower.contains("err") {
        Some(Severity::Error)
    } else if lower.contains("info") {
        Some(Severity::Information)
    } else {
        None
    }
}

fn parse_span_kind(input: Option<&SpanKindInput>) -> SpanKind {
    match input {
        Some(SpanKindInput::Num(n)) => SpanKind::from_number(*n),
        Some(SpanKindInput::Text(s)) => {
            let lower = s.trim().to_ascii_lowercase();
            if lower.contains("server") {
                SpanKind::Server
            } else if lower.contains("client") {
                SpanKind::Client
            } else if lower.contains("producer") {
                SpanKind::Producer
            } else if lower.contains("consumer") {
                SpanKind::Consumer
            } else {
                SpanKind::Internal
            }
        }
        None => SpanKind::Internal,
    }
}

fn status_is_error(status: Option<&OtlpStatus>) -> (bool, Option<String>) {
    let Some(st) = status else {
        return (false, None);
    };
    let is_err = match st.code.as_ref() {
        Some(StatusCodeInput::Num(n)) => *n == 2,
        Some(StatusCodeInput::Text(s)) => s.to_ascii_lowercase().contains("error"),
        None => false,
    };
    let msg = st.message.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(ToOwned::to_owned);
    (is_err, msg)
}

fn decode_attrs(raw: Vec<OtlpKeyValue>) -> Vec<(String, String)> {
    raw.into_iter()
        .filter(|kv| !kv.key.is_empty())
        .map(|kv| (kv.key, kv.value.as_ref().map_or_else(String::new, OtlpAnyValue::to_display_string)))
        .collect()
}

/// Parses one OTLP JSON log export line (bare or wrapped in `{"data": ...}`) into [`LogEntry`]s,
/// sorted by `aspire.log_id` so interleaved resources never drop records at a reconnect cutoff.
pub fn parse_otlp_logs_line(json: &str, fallback_id: &mut u64) -> Result<Vec<LogEntry>, serde_json::Error> {
    let data = match serde_json::from_str::<OtlpLogsEnvelope>(json.trim())? {
        OtlpLogsEnvelope::Wrapped { data } | OtlpLogsEnvelope::Direct(data) => data,
    };
    let mut staged: Vec<(Option<u64>, LogEntry)> = Vec::new();
    let mut max_explicit: Option<u64> = None;
    for rl in data.resource_logs {
        let (resource, instance) = resource_identity(&rl.resource.attributes);
        for sl in rl.scope_logs {
            let source = sl.scope.name;
            for rec in sl.log_records {
                let mut log_id: Option<u64> = None;
                let mut attributes = Vec::with_capacity(rec.attributes.len());
                for kv in rec.attributes {
                    if kv.key.is_empty() {
                        continue;
                    }
                    let val = kv.value.as_ref().map_or_else(String::new, OtlpAnyValue::to_display_string);
                    if kv.key == "aspire.log_id"
                        && let Ok(parsed) = val.trim().parse::<u64>()
                    {
                        log_id = Some(parsed);
                        continue;
                    }
                    attributes.push((kv.key, val));
                }
                if let Some(id) = log_id {
                    max_explicit = Some(max_explicit.map_or(id, |cur| cur.max(id)));
                }
                let at = rec
                    .time_unix_nano
                    .as_ref()
                    .and_then(NanoTime::to_timestamp)
                    .or_else(|| rec.observed_time_unix_nano.as_ref().and_then(NanoTime::to_timestamp))
                    .unwrap_or(Timestamp::UNIX_EPOCH);
                let severity = parse_severity(rec.severity_number.as_ref(), rec.severity_text.as_deref());
                let message = rec.body.as_ref().map_or_else(String::new, OtlpAnyValue::to_display_string);
                staged.push((
                    log_id,
                    LogEntry {
                        id: log_id.unwrap_or(0),
                        at,
                        severity,
                        resource: resource.clone(),
                        instance: instance.clone(),
                        message,
                        source: source.clone(),
                        event_name: rec.event_name.filter(|s| !s.is_empty()),
                        attributes,
                        trace_id: rec.trace_id.filter(|s| !s.is_empty()),
                        span_id: rec.span_id.filter(|s| !s.is_empty()),
                    },
                ));
            }
        }
    }
    if let Some(max_id) = max_explicit {
        *fallback_id = (*fallback_id).max(max_id.saturating_add(1));
    }
    let mut out = Vec::with_capacity(staged.len());
    for (explicit_id, mut entry) in staged {
        if explicit_id.is_none() {
            entry.id = *fallback_id;
            *fallback_id = fallback_id.saturating_add(1);
        }
        out.push(entry);
    }
    out.sort_by_key(|e| e.id);
    Ok(out)
}

/// Parses one payload, sorts by `aspire.log_id`, and returns only records newer than `last_id`.
fn accept_otlp_logs_line(line: &str, fallback_id: &mut u64, last_id: &mut Option<u64>) -> Vec<LogEntry> {
    if line.is_empty() {
        return Vec::new();
    }
    let Ok(entries) = parse_otlp_logs_line(line, fallback_id) else {
        return Vec::new();
    };
    let mut accepted = Vec::with_capacity(entries.len());
    for entry in entries {
        if last_id.is_some_and(|prev| entry.id <= prev) {
            continue;
        }
        *last_id = Some(entry.id);
        accepted.push(entry);
    }
    accepted
}

/// Parses one OTLP JSON spans export line (bare or wrapped in `{"data": ...}`) into [`Span`]s.
pub fn parse_otlp_spans_line(json: &str) -> Result<Vec<Span>, serde_json::Error> {
    let data = match serde_json::from_str::<OtlpSpansEnvelope>(json.trim())? {
        OtlpSpansEnvelope::Wrapped { data } | OtlpSpansEnvelope::Direct(data) => data,
    };
    let mut out = Vec::new();
    for rs in data.resource_spans {
        let (resource, instance) = resource_identity(&rs.resource.attributes);
        for ss in rs.scope_spans {
            let scope = ss.scope.name;
            for sp in ss.spans {
                if sp.trace_id.is_empty() || sp.span_id.is_empty() {
                    continue;
                }
                let start = sp.start_time_unix_nano.as_ref().and_then(NanoTime::to_timestamp).unwrap_or(Timestamp::UNIX_EPOCH);
                let end = sp.end_time_unix_nano.as_ref().and_then(NanoTime::to_timestamp).unwrap_or(start);
                let (error, status_message) = status_is_error(sp.status.as_ref());
                let events = sp
                    .events
                    .into_iter()
                    .map(|ev| SpanEvent {
                        name: ev.name,
                        at: ev.time_unix_nano.as_ref().and_then(NanoTime::to_timestamp).unwrap_or(start),
                        attributes: decode_attrs(ev.attributes),
                    })
                    .collect();
                let links = sp
                    .links
                    .into_iter()
                    .filter(|l| !l.trace_id.is_empty() && !l.span_id.is_empty())
                    .map(|l| SpanLink { trace_id: l.trace_id, span_id: l.span_id })
                    .collect();
                out.push(Span {
                    trace_id: sp.trace_id,
                    span_id: sp.span_id,
                    parent_id: sp.parent_span_id.filter(|s| !s.is_empty()),
                    name: sp.name,
                    kind: parse_span_kind(sp.kind.as_ref()),
                    resource: resource.clone(),
                    instance: instance.clone(),
                    scope: scope.clone(),
                    start,
                    end,
                    error,
                    status_message,
                    attributes: decode_attrs(sp.attributes),
                    events,
                    links,
                });
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn loopback_detection_allows_local_and_rejects_remote() {
        for ok in ["https://localhost:17143", "https://app.localhost:17143", "https://127.0.0.1:17143", "https://[::1]:17143"] {
            assert!(is_loopback_url(&Url::parse(ok).expect("url")), "{ok}");
        }
        for bad in ["https://example.com:17143", "https://10.0.0.5:17143", "https://localhost.example.com"] {
            assert!(!is_loopback_url(&Url::parse(bad).expect("url")), "{bad}");
        }
    }

    #[test]
    fn parses_otlp_logs_with_aspire_log_id_and_missing_fields() {
        let line = r#"{"resourceLogs":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"apiservice"}},{"key":"service.instance.id","value":{"stringValue":"inst1"}}]},"scopeLogs":[{"scope":{"name":"Microsoft.Hosting.Lifetime"},"logRecords":[{"timeUnixNano":"1797698974222830700","severityNumber":17,"severityText":"Error","body":{"stringValue":"Boom"},"attributes":[{"key":"aspire.log_id","value":{"stringValue":"42"}},{"key":"Retry","value":{"intValue":"3"}}],"traceId":"t1","spanId":"s1","eventName":"Failed","unknownField":true}]}]}]}"#;
        let mut fallback = 1;
        let entries = parse_otlp_logs_line(line, &mut fallback).expect("parse logs");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, 42);
        assert_eq!(entries[0].severity, Severity::Error);
        assert_eq!(entries[0].resource, "apiservice");
        assert_eq!(entries[0].instance, "inst1");
        assert_eq!(entries[0].source, "Microsoft.Hosting.Lifetime");
        assert_eq!(entries[0].message, "Boom");
        assert_eq!(entries[0].trace_id.as_deref(), Some("t1"));
        assert_eq!(entries[0].event_name.as_deref(), Some("Failed"));
        assert_eq!(entries[0].attributes, vec![("Retry".into(), "3".into())]);
    }

    #[test]
    fn parses_otlp_spans_with_events_links_and_error_status() {
        let line = r#"{"resourceSpans":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"web"}}]},"scopeSpans":[{"scope":{"name":"Microsoft.AspNetCore"},"spans":[{"traceId":"tr1","spanId":"sp2","parentSpanId":"sp1","name":"GET /weather","kind":2,"startTimeUnixNano":"1797698985895232000","endTimeUnixNano":"1797698986035463600","status":{"code":2,"message":"timeout"},"attributes":[{"key":"http.request.method","value":{"stringValue":"GET"}}],"events":[{"name":"exception","timeUnixNano":"1797698986000000000","attributes":[{"key":"exception.type","value":{"stringValue":"TimeoutException"}}]}],"links":[{"traceId":"tr0","spanId":"sp0"}]}]}]}]}"#;
        let spans = parse_otlp_spans_line(line).expect("parse spans");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].kind, SpanKind::Server);
        assert_eq!(spans[0].parent_id.as_deref(), Some("sp1"));
        assert!(spans[0].error);
        assert_eq!(spans[0].status_message.as_deref(), Some("timeout"));
        assert_eq!(spans[0].events.len(), 1);
        assert_eq!(spans[0].links.len(), 1);
    }

    #[tokio::test]
    async fn streams_logs_and_spans_from_local_self_signed_https_server() {
        #[expect(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).expect("cert");
        let cert_der = rustls::pki_types::CertificateDer::from(cert.cert);
        let key_der =
            rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
        let server_cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(vec![cert_der], key_der)
            .expect("tls config");
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_cfg));

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        let log_line = r#"{"resourceLogs":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"api"}}]},"scopeLogs":[{"scope":{"name":"App"},"logRecords":[{"timeUnixNano":"1797698974222830700","severityNumber":9,"body":{"stringValue":"hello"},"attributes":[{"key":"aspire.log_id","value":{"stringValue":"7"}}]}]}]}]}"#;
        let span_line = r#"{"resourceSpans":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"api"}}]},"scopeSpans":[{"scope":{"name":"App"},"spans":[{"traceId":"aaa","spanId":"bbb","name":"GET /","kind":2,"startTimeUnixNano":"1797698985000000000","endTimeUnixNano":"1797698985100000000"}]}]}]}"#;

        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let acceptor = acceptor.clone();
                let log_body = format!("{log_line}\n");
                let span_body = format!("{span_line}\n");
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(stream).await else {
                        return;
                    };
                    let mut req_buf = [0u8; 4096];
                    let n = tls.read(&mut req_buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&req_buf[..n]);
                    if !req.to_ascii_lowercase().contains("x-api-key: test-key-123") {
                        let _ = tls.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n").await;
                        return;
                    }
                    let body = if req.contains("/api/telemetry/logs") { log_body } else { span_body };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = tls.write_all(resp.as_bytes()).await;
                    let _ = tls.shutdown().await;
                });
            }
        });

        let collected: Arc<Mutex<Vec<Event>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_ref = collected.clone();
        let sink: EventSink = Arc::new(move |ev| {
            sink_ref.lock().expect("lock").push(ev);
        });
        let dash = DashboardInfo {
            base_url: format!("https://127.0.0.1:{}", addr.port()),
            api_key: Some(SecretString::new("test-key-123".into())),
            app_name: Some("Shop".into()),
            started_at: None,
            resource_name: "aspire-dashboard-1".into(),
        };

        let log_task = tokio::spawn(watch_logs("/shop".into(), dash.clone(), sink.clone(), true));
        let span_task = tokio::spawn(watch_spans("/shop".into(), dash, sink, true));

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (got_log, got_span) = {
                let guard = collected.lock().expect("lock");
                (
                    guard.iter().any(|e| matches!(e, Event::Logs { entries, reset: true, .. } if entries.len() == 1 && entries[0].id == 7)),
                    guard
                        .iter()
                        .any(|e| matches!(e, Event::Spans { spans, reset: true, .. } if spans.len() == 1 && spans[0].span_id == "bbb")),
                )
            };
            if got_log && got_span {
                break;
            }
            assert!(Instant::now() < deadline, "timed out waiting for logs/spans; got {:?}", collected.lock().expect("lock"));
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        log_task.abort();
        span_task.abort();
        server.abort();
    }

    #[tokio::test]
    async fn unauthorized_dashboard_emits_unavailable_without_leaking_api_key() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let _ = sock.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
            }
        });

        let collected: Arc<Mutex<Vec<Event>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_ref = collected.clone();
        let sink: EventSink = Arc::new(move |ev| {
            sink_ref.lock().expect("lock").push(ev);
        });
        let secret = "super-secret-api-key-value";
        let dash = DashboardInfo {
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            api_key: Some(SecretString::new(secret.into())),
            app_name: Some("Shop".into()),
            started_at: None,
            resource_name: "aspire-dashboard-1".into(),
        };

        let task = tokio::spawn(watch_logs("/shop".into(), dash, sink, true));
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let reason = {
                let guard = collected.lock().expect("lock");
                guard.iter().find_map(|e| match e {
                    Event::TelemetryUnavailable { reason, .. } => Some(reason.clone()),
                    _ => None,
                })
            };
            if let Some(reason) = reason {
                assert!(reason.contains("401"), "{reason}");
                assert!(!reason.contains(secret), "secret leaked: {reason}");
                break;
            }
            assert!(Instant::now() < deadline, "timed out waiting for TelemetryUnavailable");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        task.abort();
        server.abort();
    }

    #[tokio::test]
    async fn interleaved_resources_in_stream_and_final_line_keep_every_log_id() {
        let line_one = r#"{"resourceLogs":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"api"}}]},"scopeLogs":[{"scope":{"name":"A"},"logRecords":[{"body":{"stringValue":"one"},"attributes":[{"key":"aspire.log_id","value":{"stringValue":"1"}}]},{"body":{"stringValue":"three"},"attributes":[{"key":"aspire.log_id","value":{"stringValue":"3"}}]}]}]},{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"web"}}]},"scopeLogs":[{"scope":{"name":"B"},"logRecords":[{"body":{"stringValue":"two"},"attributes":[{"key":"aspire.log_id","value":{"stringValue":"2"}}]}]}]}]}"#;
        // Final payload has NO trailing newline so it exercises the EOF buffered tail path.
        let line_two = r#"{"resourceLogs":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"api"}}]},"scopeLogs":[{"scope":{"name":"A"},"logRecords":[{"body":{"stringValue":"four"},"attributes":[{"key":"aspire.log_id","value":{"stringValue":"4"}}]},{"body":{"stringValue":"six"},"attributes":[{"key":"aspire.log_id","value":{"stringValue":"6"}}]}]}]},{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"web"}}]},"scopeLogs":[{"scope":{"name":"B"},"logRecords":[{"body":{"stringValue":"five"},"attributes":[{"key":"aspire.log_id","value":{"stringValue":"5"}}]}]}]}]}"#;
        let body = format!("{line_one}\n{line_two}");

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });

        let collected: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));
        let ids_ref = collected.clone();
        let sink: EventSink = Arc::new(move |ev| {
            if let Event::Logs { entries, .. } = ev {
                ids_ref.lock().expect("lock").extend(entries.into_iter().map(|e| e.id));
            }
        });
        let dash = DashboardInfo {
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            api_key: None,
            app_name: Some("Shop".into()),
            started_at: None,
            resource_name: "aspire-dashboard-1".into(),
        };

        let task = tokio::spawn(watch_logs("/shop".into(), dash, sink, false));
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let got = collected.lock().expect("lock").clone();
            if got.len() >= 6 {
                assert_eq!(got, vec![1, 2, 3, 4, 5, 6]);
                break;
            }
            assert!(Instant::now() < deadline, "timed out waiting for 6 log IDs, got {got:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        task.abort();
        server.abort();
    }
}
