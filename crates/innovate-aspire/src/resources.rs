//! Resource snapshots and follow streaming (`aspire describe`), secret redaction and dashboard
//! credential extraction.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::process::Stdio;
use std::time::Duration;

use innovate_core::aspire::{HealthReport, Relationship, Resource, ResourceCommand, ResourceHealth, ResourceUrl, ResourceVolume};
use innovate_core::{Event, EventSink};
use jiff::Timestamp;
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::watch;
use tokio::time::Instant;
use url::Url;

use crate::cli::run_checked;
use crate::tools::ToolEnv;

const THROTTLE_INTERVAL: Duration = Duration::from_millis(200);

/// Wrapper around an API key that never reveals its contents in `Debug` logs.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// Connection and matching details discovered from the hidden `aspire-dashboard` resource.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DashboardInfo {
    /// Base URL without path or login token, e.g. `https://localhost:17143`.
    pub base_url: String,
    pub api_key: Option<SecretString>,
    /// `ASPIRE_DASHBOARD_APPLICATION_NAME`, matching `run.json`'s `ApplicationName`.
    pub app_name: Option<String>,
    /// Dashboard start timestamp, used to match the right SQLite run folder.
    pub started_at: Option<Timestamp>,
    /// Unique resource name (changes on AppHost restart).
    pub resource_name: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum DescribePayload {
    Wrapped { resources: Vec<RawResource> },
    List(Vec<RawResource>),
    Single(Box<RawResource>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawResource {
    #[serde(default)]
    name: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    resource_type: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    health_status: Option<String>,
    #[serde(default)]
    exit_code: Option<i64>,
    #[serde(default)]
    creation_timestamp: Option<String>,
    #[serde(default)]
    start_timestamp: Option<String>,
    #[serde(default)]
    stop_timestamp: Option<String>,
    #[serde(default)]
    source: String,
    #[serde(default)]
    urls: Vec<RawUrl>,
    #[serde(default)]
    environment: RawEnvironment,
    #[serde(default)]
    properties: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    volumes: Vec<RawVolume>,
    #[serde(default)]
    health_reports: RawHealthReports,
    #[serde(default)]
    relationships: Vec<RawRelationship>,
    #[serde(default)]
    commands: RawCommands,
    #[serde(default)]
    dashboard_url: Option<String>,
    #[serde(default)]
    is_hidden: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawUrl {
    #[serde(default)]
    name: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    url: String,
}

#[derive(Default, Deserialize)]
#[serde(untagged)]
enum RawEnvironment {
    #[default]
    Empty,
    Map(BTreeMap<String, Option<String>>),
    List(Vec<RawEnvPair>),
}

#[derive(Deserialize)]
struct RawEnvPair {
    #[serde(default)]
    name: String,
    #[serde(default)]
    value: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawVolume {
    #[serde(default)]
    source: String,
    #[serde(default)]
    target: String,
    #[serde(default, alias = "mount_type")]
    mount_type: String,
    #[serde(default, alias = "readOnly", alias = "read_only")]
    is_read_only: bool,
}

#[derive(Default, Deserialize)]
#[serde(untagged)]
enum RawHealthReports {
    #[default]
    Empty,
    Map(BTreeMap<String, RawHealthReportBody>),
    List(Vec<RawHealthReportItem>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHealthReportBody {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    exception: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHealthReportItem {
    #[serde(default, alias = "key")]
    name: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    exception: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRelationship {
    #[serde(default, rename = "type", alias = "kind")]
    kind: String,
    #[serde(default, alias = "resource")]
    resource_name: String,
}

#[derive(Default, Deserialize)]
#[serde(untagged)]
enum RawCommands {
    #[default]
    Empty,
    Map(BTreeMap<String, RawCommandBody>),
    List(Vec<RawCommandItem>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCommandBody {
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    is_enabled: Option<bool>,
    #[serde(default)]
    sort_order: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCommandItem {
    #[serde(default)]
    name: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    is_enabled: Option<bool>,
    #[serde(default)]
    sort_order: Option<i64>,
}

/// A parsed resource alongside any dashboard credentials extracted before redaction.
pub struct ParsedResource {
    pub resource: Resource,
    pub dashboard: Option<DashboardInfo>,
}

/// Parses output from `aspire describe --format Json` (snapshot or single NDJSON line).
pub fn parse_describe_json(json: &str) -> Result<Vec<ParsedResource>, serde_json::Error> {
    let payload: DescribePayload = serde_json::from_str(json.trim())?;
    let raws = match payload {
        DescribePayload::Wrapped { resources } | DescribePayload::List(resources) => resources,
        DescribePayload::Single(one) => vec![*one],
    };
    Ok(raws.into_iter().filter(|r| !r.name.is_empty()).map(convert_resource).collect())
}

fn convert_resource(raw: RawResource) -> ParsedResource {
    let created = raw.creation_timestamp.as_deref().and_then(parse_timestamp);
    let started = raw.start_timestamp.as_deref().and_then(parse_timestamp);
    let stopped = raw.stop_timestamp.as_deref().and_then(parse_timestamp);

    let raw_env: Vec<(String, Option<String>)> = match raw.environment {
        RawEnvironment::Empty => Vec::new(),
        RawEnvironment::Map(m) => m.into_iter().collect(),
        RawEnvironment::List(list) => {
            let mut pairs: Vec<_> = list.into_iter().map(|e| (e.name, e.value)).collect();
            pairs.sort_by(|a, b| a.0.cmp(&b.0));
            pairs
        }
    };

    let display_name = if raw.display_name.is_empty() { raw.name.clone() } else { raw.display_name };
    let dashboard = extract_dashboard_info(&raw.name, &display_name, &raw.urls, &raw_env, started.or(created));

    let environment = raw_env.into_iter().map(|(k, v)| if is_sensitive_key(&k) { (k, None) } else { (k, v) }).collect();

    let properties =
        raw.properties.into_iter().map(|(k, v)| if is_sensitive_key(&k) { (k, serde_json::Value::Null) } else { (k, v) }).collect();

    let urls = raw
        .urls
        .into_iter()
        .filter(|u| !u.url.is_empty())
        .map(|u| ResourceUrl { name: u.name, display_name: u.display_name, url: strip_login_token(&u.url) })
        .collect();

    let volumes = raw
        .volumes
        .into_iter()
        .map(|v| ResourceVolume { source: v.source, target: v.target, mount_type: v.mount_type, read_only: v.is_read_only })
        .collect();

    let health_reports = match raw.health_reports {
        RawHealthReports::Empty => Vec::new(),
        RawHealthReports::Map(m) => m
            .into_iter()
            .map(|(name, b)| HealthReport { name, status: b.status, description: b.description, exception: b.exception })
            .collect(),
        RawHealthReports::List(list) => list
            .into_iter()
            .map(|i| HealthReport { name: i.name, status: i.status, description: i.description, exception: i.exception })
            .collect(),
    };

    let relationships = raw
        .relationships
        .into_iter()
        .filter(|r| !r.resource_name.is_empty())
        .map(|r| Relationship { kind: r.kind, resource: r.resource_name })
        .collect();

    let mut command_rows: Vec<(i64, ResourceCommand)> = match raw.commands {
        RawCommands::Empty => Vec::new(),
        RawCommands::Map(m) => m
            .into_iter()
            .map(|(name, b)| {
                let enabled = command_enabled(b.state.as_deref(), b.is_enabled);
                let display_name = if b.display_name.is_empty() { name.clone() } else { b.display_name };
                (b.sort_order.unwrap_or(i64::MAX), ResourceCommand { name, display_name, description: b.description, enabled })
            })
            .collect(),
        RawCommands::List(list) => list
            .into_iter()
            .map(|i| {
                let enabled = command_enabled(i.state.as_deref(), i.is_enabled);
                let display_name = if i.display_name.is_empty() { i.name.clone() } else { i.display_name };
                (i.sort_order.unwrap_or(i64::MAX), ResourceCommand { name: i.name, display_name, description: i.description, enabled })
            })
            .collect(),
    };
    command_rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    let commands = command_rows.into_iter().map(|(_, c)| c).collect();

    let hidden =
        raw.is_hidden.unwrap_or_else(|| raw.state.eq_ignore_ascii_case("Hidden") || is_known_hidden_resource(&raw.name, &display_name));

    let resource = Resource {
        name: raw.name,
        display_name,
        kind: raw.resource_type,
        state: raw.state,
        health: raw.health_status.as_deref().and_then(parse_health),
        exit_code: raw.exit_code,
        created,
        started,
        stopped,
        source: raw.source,
        urls,
        environment,
        properties,
        volumes,
        health_reports,
        relationships,
        commands,
        dashboard_url: raw.dashboard_url.map(|u| strip_login_token(&u)),
        hidden,
    };

    ParsedResource { resource, dashboard }
}

fn is_known_hidden_resource(name: &str, display_name: &str) -> bool {
    display_name.eq_ignore_ascii_case("aspire-dashboard")
        || name.starts_with("aspire-dashboard")
        || name.starts_with("__")
        || display_name.starts_with("__")
        || display_name.ends_with("-rebuilder")
}

fn extract_dashboard_info(
    name: &str,
    display_name: &str,
    urls: &[RawUrl],
    env: &[(String, Option<String>)],
    started_at: Option<Timestamp>,
) -> Option<DashboardInfo> {
    if !display_name.eq_ignore_ascii_case("aspire-dashboard") && !name.starts_with("aspire-dashboard") {
        return None;
    }

    let env_get = |key: &str| {
        env.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .and_then(|(_, v)| v.as_deref())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
    };

    // Prefer the dashboard's HTTPS web endpoint, then HTTP, then env fallback.
    let base_url = urls
        .iter()
        .find(|u| u.name.eq_ignore_ascii_case("https") && u.url.starts_with("https://"))
        .or_else(|| urls.iter().find(|u| !u.name.to_ascii_lowercase().contains("otlp") && u.url.starts_with("https://")))
        .or_else(|| urls.iter().find(|u| u.name.eq_ignore_ascii_case("http") && u.url.starts_with("http://")))
        .and_then(|u| normalize_base_url(&u.url))
        .or_else(|| env_get("DASHBOARD__FRONTEND__PUBLICURL").and_then(|u| normalize_base_url(&u)))
        .or_else(|| env_get("ASPNETCORE_URLS").and_then(|u| u.split(';').find_map(normalize_base_url)))?;

    let api_key = env_get("DASHBOARD__API__PRIMARYAPIKEY").map(SecretString::new);
    let app_name = env_get("ASPIRE_DASHBOARD_APPLICATION_NAME");

    Some(DashboardInfo { base_url, api_key, app_name, started_at, resource_name: name.to_owned() })
}

/// Strips path, query and login token from a URL, leaving `scheme://host[:port]`.
pub fn normalize_base_url(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw.trim()).ok()?;
    let host = parsed.host_str()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    match parsed.port() {
        Some(port) => Some(format!("{scheme}://{host}:{port}")),
        None => Some(format!("{scheme}://{host}")),
    }
}

/// Removes `?t=...` / `?token=...` query parameters (and `/login` path when a login token was
/// present) so login tokens are never returned in `Resource.urls` or `Resource.dashboard_url`.
pub fn strip_login_token(raw: &str) -> String {
    let Ok(mut parsed) = Url::parse(raw) else {
        return raw.to_owned();
    };
    let mut had_token = false;
    let kept: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| {
            if k.eq_ignore_ascii_case("t") || k.eq_ignore_ascii_case("token") {
                had_token = true;
                false
            } else {
                true
            }
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if !had_token {
        return raw.to_owned();
    }
    if kept.is_empty() {
        parsed.set_query(None);
        if parsed.path() == "/login" {
            parsed.set_path("");
        }
    } else {
        let mut pairs = parsed.query_pairs_mut();
        pairs.clear();
        for (k, v) in kept {
            pairs.append_pair(&k, &v);
        }
    }
    parsed.to_string().trim_end_matches('/').to_owned()
}

/// Returns true if an environment variable or property key may carry a secret.
pub fn is_sensitive_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    upper.contains("APIKEY")
        || upper.contains("API_KEY")
        || upper.contains("TOKEN")
        || upper.contains("PASSWORD")
        || upper.contains("SECRET")
        || upper.contains("PRIVATEKEY")
        || upper.contains("PRIVATE_KEY")
        || upper.contains("CREDENTIAL")
        || upper.starts_with("CONNECTIONSTRINGS__")
        || upper == "OTEL_EXPORTER_OTLP_HEADERS"
        || upper == "AUTHORIZATION"
}

fn parse_health(s: &str) -> Option<ResourceHealth> {
    match s.trim().to_ascii_lowercase().as_str() {
        "healthy" => Some(ResourceHealth::Healthy),
        "degraded" => Some(ResourceHealth::Degraded),
        "unhealthy" => Some(ResourceHealth::Unhealthy),
        _ => None,
    }
}

fn command_enabled(state: Option<&str>, is_enabled: Option<bool>) -> bool {
    if let Some(enabled) = is_enabled {
        return enabled;
    }
    state.is_none_or(|s| s.eq_ignore_ascii_case("Enabled"))
}

fn parse_timestamp(s: &str) -> Option<Timestamp> {
    s.trim().parse().ok()
}

/// Holds the current resource map for one selected AppHost and merges `--include-hidden` initial
/// snapshots with live `--follow` updates.
#[derive(Default)]
pub struct ResourceStore {
    by_name: HashMap<String, Resource>,
    seen_in_follow: HashSet<String>,
}

impl ResourceStore {
    pub fn apply_initial_snapshot(&mut self, items: Vec<Resource>) {
        self.by_name.clear();
        self.seen_in_follow.clear();
        for r in items {
            self.by_name.insert(r.name.clone(), r);
        }
    }

    pub fn apply_follow_update(&mut self, mut r: Resource) {
        self.seen_in_follow.insert(r.name.clone());
        // `--follow` only streams visible resources unless their state transitions to Hidden.
        r.hidden = r.state.eq_ignore_ascii_case("Hidden");
        self.by_name.insert(r.name.clone(), r);
    }

    /// Marks any resource that appeared only in `--include-hidden` (and never in `--follow`) as
    /// hidden once `--follow` has produced its initial burst.
    pub fn mark_unseen_hidden(&mut self) {
        if self.seen_in_follow.is_empty() {
            return;
        }
        for (name, res) in &mut self.by_name {
            if !self.seen_in_follow.contains(name) {
                res.hidden = true;
            }
        }
    }

    pub fn snapshot(&self) -> Vec<Resource> {
        let mut list: Vec<Resource> = self.by_name.values().cloned().collect();
        list.sort_by(|a, b| {
            a.hidden
                .cmp(&b.hidden)
                .then_with(|| a.display_name.to_ascii_lowercase().cmp(&b.display_name.to_ascii_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });
        list
    }
}

/// Streams resources for the selected AppHost: first runs `aspire describe --format Json
/// --include-hidden` to discover every resource (including the hidden `aspire-dashboard`), then
/// follows live changes with `--follow`. Emits whole lists at most 5 times per second.
pub async fn watch_resources(tools: ToolEnv, path: String, events: EventSink, dashboard_tx: watch::Sender<Option<DashboardInfo>>) {
    let mut backoff = Duration::from_millis(500);
    let mut store = ResourceStore::default();

    loop {
        // 1. One-shot snapshot with hidden resources to pick up `aspire-dashboard` credentials.
        let initial_cmd = tools.aspire_command(["describe", "--format", "Json", "--include-hidden", "--apphost", &path]);
        match run_checked(initial_cmd, "aspire describe").await {
            Ok(stdout) => match parse_describe_json(&stdout) {
                Ok(parsed) => {
                    backoff = Duration::from_millis(500);
                    let mut initial = Vec::with_capacity(parsed.len());
                    let mut found_dashboard = None;
                    for item in parsed {
                        if item.dashboard.is_some() {
                            found_dashboard = item.dashboard;
                        }
                        initial.push(item.resource);
                    }
                    if let Some(info) = found_dashboard {
                        let _ = dashboard_tx.send(Some(info));
                    }
                    store.apply_initial_snapshot(initial);
                    events(Event::Resources { path: path.clone(), resources: store.snapshot() });
                }
                Err(error) => {
                    tracing::warn!(%error, "failed to parse initial aspire describe output");
                }
            },
            Err(error) => {
                tracing::debug!(%error, "initial aspire describe failed; retrying");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(5));
                continue;
            }
        }

        // 2. Follow live resource changes (NDJSON, one object per line).
        let mut follow_cmd = tools.aspire_command(["describe", "--format", "Json", "--follow", "--apphost", &path]);
        follow_cmd.stdout(Stdio::piped()).stderr(Stdio::null());

        match follow_cmd.spawn() {
            Ok(mut child) => {
                if let Some(stdout) = child.stdout.take() {
                    let mut lines = BufReader::new(stdout).lines();
                    let mut dirty = false;
                    let mut reconciled_hidden = false;
                    let mut last_emit = Instant::now();
                    let flush_sleep = tokio::time::sleep(THROTTLE_INTERVAL);
                    tokio::pin!(flush_sleep);

                    loop {
                        tokio::select! {
                            biased;
                            line_res = lines.next_line() => {
                                match line_res {
                                    Ok(Some(line)) => {
                                        let trimmed = line.trim();
                                        if trimmed.is_empty() {
                                            continue;
                                        }
                                        if let Ok(parsed) = parse_describe_json(trimmed) {
                                            for item in parsed {
                                                if let Some(info) = item.dashboard {
                                                    let _ = dashboard_tx.send(Some(info));
                                                }
                                                store.apply_follow_update(item.resource);
                                                dirty = true;
                                            }
                                            if dirty && last_emit.elapsed() >= THROTTLE_INTERVAL {
                                                if !reconciled_hidden {
                                                    store.mark_unseen_hidden();
                                                    reconciled_hidden = true;
                                                }
                                                events(Event::Resources { path: path.clone(), resources: store.snapshot() });
                                                dirty = false;
                                                last_emit = Instant::now();
                                            } else if dirty {
                                                flush_sleep.as_mut().reset(last_emit + THROTTLE_INTERVAL);
                                            }
                                        }
                                    }
                                    Ok(None) | Err(_) => {
                                        if dirty {
                                            if !reconciled_hidden {
                                                store.mark_unseen_hidden();
                                            }
                                            events(Event::Resources { path: path.clone(), resources: store.snapshot() });
                                        }
                                        break;
                                    }
                                }
                            }
                            () = &mut flush_sleep, if dirty => {
                                if !reconciled_hidden {
                                    store.mark_unseen_hidden();
                                    reconciled_hidden = true;
                                }
                                events(Event::Resources { path: path.clone(), resources: store.snapshot() });
                                dirty = false;
                                last_emit = Instant::now();
                            }
                        }
                    }
                }
                let _ = child.wait().await;
            }
            Err(error) => {
                tracing::warn!(%error, "failed to spawn aspire describe --follow");
            }
        }

        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_describe_snapshot_extracts_dashboard_and_redacts_secrets() {
        let fixture = r#"{
          "resources": [
            {
              "name": "aspire-dashboard-abc123",
              "displayName": "aspire-dashboard",
              "resourceType": "Executable",
              "state": "Running",
              "startTimestamp": "2026-12-19T16:49:33Z",
              "source": "Aspire.Dashboard",
              "urls": [
                { "name": "otlp-grpc", "url": "https://localhost:21252" },
                { "name": "http", "displayName": "Dashboard (http)", "url": "http://localhost:15025/login?t=tok_demo_001" },
                { "name": "https", "displayName": "Dashboard (https)", "url": "https://localhost:17143/login?t=tok_demo_001" }
              ],
              "environment": {
                "ASPIRE_DASHBOARD_APPLICATION_NAME": "Shop",
                "DASHBOARD__API__PRIMARYAPIKEY": "api_demo_key_999",
                "DASHBOARD__FRONTEND__BROWSERTOKEN": "tok_demo_001",
                "ASPNETCORE_ENVIRONMENT": "Development"
              }
            },
            {
              "name": "apiservice-xyz",
              "displayName": "apiservice",
              "resourceType": "Project",
              "state": "Running",
              "healthStatus": "Healthy",
              "creationTimestamp": "2026-12-19T16:49:34+00:00",
              "source": "Shop.ApiService.csproj",
              "urls": [{ "name": "https", "url": "https://localhost:7361" }],
              "volumes": [{ "source": "data", "target": "/data", "mountType": "volume", "isReadOnly": true }],
              "environment": {
                "ASPNETCORE_ENVIRONMENT": "Development",
                "ConnectionStrings__cache": null,
                "OTEL_EXPORTER_OTLP_HEADERS": "x-otlp-api-key=secret_otlp"
              },
              "properties": {
                "executable.pid": 12345,
                "unknownExtra": "kept"
              },
              "healthReports": {
                "ready": { "status": "Healthy", "description": "ok" }
              },
              "relationships": [
                { "type": "WaitFor", "resourceName": "cache-1" }
              ],
              "commands": {
                "rebuild": { "displayName": "Rebuild", "description": "Rebuild app", "state": "Enabled", "sortOrder": 3 },
                "stop": { "displayName": "Stop", "description": "Stop app", "state": "Disabled", "sortOrder": 1 }
              },
              "dashboardUrl": "https://localhost:17143/?resource=apiservice-xyz"
            }
          ]
        }"#;

        let parsed = parse_describe_json(fixture).expect("parse");
        assert_eq!(parsed.len(), 2);

        let dash = parsed[0].dashboard.as_ref().expect("dashboard info");
        assert_eq!(dash.base_url, "https://localhost:17143");
        assert_eq!(dash.api_key.as_ref().map(SecretString::expose), Some("api_demo_key_999"));
        assert_eq!(dash.app_name.as_deref(), Some("Shop"));
        assert_eq!(format!("{:?}", dash.api_key), "Some([redacted])");

        // Secret env vars and login tokens must never survive in emitted Resource.
        let dash_res = &parsed[0].resource;
        assert!(dash_res.hidden);
        for url in &dash_res.urls {
            assert!(!url.url.contains("tok_demo_001"), "token leaked in url: {}", url.url);
        }
        assert!(dash_res.environment.iter().any(|(k, v)| k == "DASHBOARD__API__PRIMARYAPIKEY" && v.is_none()));
        assert!(dash_res.environment.iter().any(|(k, v)| k == "DASHBOARD__FRONTEND__BROWSERTOKEN" && v.is_none()));
        assert!(dash_res.environment.iter().any(|(k, v)| k == "ASPNETCORE_ENVIRONMENT" && v.as_deref() == Some("Development")));

        let api = &parsed[1].resource;
        assert!(!api.hidden);
        assert_eq!(api.health, Some(ResourceHealth::Healthy));
        assert_eq!(api.volumes.len(), 1);
        assert!(api.volumes[0].read_only);
        assert_eq!(api.commands.len(), 2);
        assert_eq!(api.commands[0].name, "stop");
        assert!(!api.commands[0].enabled);
        assert_eq!(api.commands[1].name, "rebuild");
        assert!(api.commands[1].enabled);
        assert!(api.environment.iter().any(|(k, v)| k == "OTEL_EXPORTER_OTLP_HEADERS" && v.is_none()));
    }

    #[test]
    fn parses_follow_single_object_with_missing_optional_fields() {
        let line = r#"{"name":"cache-1","resourceType":"Container","state":"Running"}"#;
        let parsed = parse_describe_json(line).expect("parse");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].resource.display_name, "cache-1");
        assert!(!parsed[0].resource.hidden);
    }

    #[test]
    fn resource_store_marks_initial_only_resources_hidden_after_follow() {
        let mut store = ResourceStore::default();
        store.apply_initial_snapshot(vec![
            Resource { name: "visible-1".into(), display_name: "visible".into(), ..Resource::default() },
            Resource { name: "custom-internal-1".into(), display_name: "custom-internal".into(), ..Resource::default() },
        ]);
        store.apply_follow_update(Resource { name: "visible-1".into(), display_name: "visible".into(), ..Resource::default() });
        store.mark_unseen_hidden();

        let snap = store.snapshot();
        assert_eq!(snap.len(), 2);
        assert!(!snap.iter().find(|r| r.name == "visible-1").expect("visible").hidden);
        assert!(snap.iter().find(|r| r.name == "custom-internal-1").expect("hidden").hidden);
    }
}
