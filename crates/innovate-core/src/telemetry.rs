//! OpenTelemetry logs, traces and metrics, and the maths the UI needs on them.

use std::collections::{BTreeMap, HashMap};

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Severity {
    Trace,
    Debug,
    #[default]
    Information,
    Warning,
    Error,
    Critical,
}

impl Severity {
    pub const ALL: [Severity; 6] = [Self::Trace, Self::Debug, Self::Information, Self::Warning, Self::Error, Self::Critical];

    /// From an OTLP severity number: four steps per level, from 1. Zero means unspecified.
    pub fn from_number(n: i64) -> Self {
        match n {
            1..=4 => Self::Trace,
            5..=8 => Self::Debug,
            13..=16 => Self::Warning,
            17..=20 => Self::Error,
            21.. => Self::Critical,
            _ => Self::Information,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Trace => "Trace",
            Self::Debug => "Debug",
            Self::Information => "Info",
            Self::Warning => "Warning",
            Self::Error => "Error",
            Self::Critical => "Critical",
        }
    }
}

/// One structured log record.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    /// The dashboard's ID for it: unique and increasing within a run.
    pub id: u64,
    pub at: Timestamp,
    pub severity: Severity,
    /// The service name, matching [`crate::aspire::Resource::display_name`].
    pub resource: String,
    /// The resource's instance ID, which tells replicas apart.
    pub instance: String,
    pub message: String,
    /// The logger's category, such as `Microsoft.Hosting.Lifetime`.
    pub source: String,
    pub event_name: Option<String>,
    pub attributes: Vec<(String, String)>,
    pub trace_id: Option<String>,
    pub span_id: Option<String>,
}

impl LogEntry {
    /// Case-insensitive search over the message, source, resource and attributes.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || [&self.message, &self.source, &self.resource].into_iter().any(|s| s.to_lowercase().contains(&query))
            || self.attributes.iter().any(|(k, v)| k.to_lowercase().contains(&query) || v.to_lowercase().contains(&query))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SpanKind {
    #[default]
    Internal,
    Server,
    Client,
    Producer,
    Consumer,
}

impl SpanKind {
    pub fn from_number(n: i64) -> Self {
        match n {
            2 => Self::Server,
            3 => Self::Client,
            4 => Self::Producer,
            5 => Self::Consumer,
            _ => Self::Internal,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Internal => "Internal",
            Self::Server => "Server",
            Self::Client => "Client",
            Self::Producer => "Producer",
            Self::Consumer => "Consumer",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub trace_id: String,
    pub span_id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub kind: SpanKind,
    pub resource: String,
    pub instance: String,
    /// The instrumentation library, such as `System.Net.Http`.
    pub scope: String,
    pub start: Timestamp,
    pub end: Timestamp,
    pub error: bool,
    pub status_message: Option<String>,
    pub attributes: Vec<(String, String)>,
    pub events: Vec<SpanEvent>,
    pub links: Vec<SpanLink>,
}

impl Span {
    pub fn duration(&self) -> SignedDuration {
        self.end.duration_since(self.start).max(SignedDuration::ZERO)
    }

    pub fn attribute(&self, key: &str) -> Option<&str> {
        self.attributes.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// `GET /weather`, `redis PING`: the name with the detail that tells it from its siblings.
    pub fn summary(&self) -> String {
        let http = self.attribute("http.request.method").or_else(|| self.attribute("http.method"));
        if let Some(method) = http {
            let target = self.attribute("http.route").or_else(|| self.attribute("url.path")).or_else(|| self.attribute("url.full"));
            return target.map_or_else(|| self.name.clone(), |t| format!("{method} {t}"));
        }
        match self.attribute("db.system").or_else(|| self.attribute("db.system.name")) {
            Some(db) => format!("{db} {}", self.name),
            None => self.name.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpanEvent {
    pub name: String,
    pub at: Timestamp,
    pub attributes: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpanLink {
    pub trace_id: String,
    pub span_id: String,
}

/// A trace: its spans in waterfall order, each after its parent, with its depth.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trace {
    pub id: String,
    pub title: String,
    pub root_resource: String,
    pub start: Timestamp,
    pub end: Timestamp,
    pub errors: usize,
    pub spans: Vec<(Span, usize)>,
    /// Each resource with its span count, in order of first appearance.
    pub resources: Vec<(String, usize)>,
}

impl Trace {
    pub fn duration(&self) -> SignedDuration {
        self.end.duration_since(self.start).max(SignedDuration::ZERO)
    }

    /// Where a span sits in the trace, as `(offset, width)` fractions of its duration.
    pub fn extent(&self, span: &Span) -> (f32, f32) {
        let total = self.duration().as_secs_f64();
        if total <= 0.0 {
            return (0.0, 1.0);
        }
        let offset = (span.start.duration_since(self.start).as_secs_f64() / total).clamp(0.0, 1.0);
        let width = (span.duration().as_secs_f64() / total).clamp(0.0, 1.0 - offset);
        (offset as f32, width as f32)
    }

    /// Orders one trace's spans into a tree. Spans whose parent is missing become roots, and a
    /// parent cycle can't loop: every span appears exactly once. Empty input gives `None`.
    pub fn assemble(mut spans: Vec<Span>) -> Option<Trace> {
        spans.sort_by(|a, b| (a.start, &a.span_id).cmp(&(b.start, &b.span_id)));
        spans.dedup_by(|a, b| a.span_id == b.span_id);
        let (start, end) = (spans.first()?.start, spans.iter().map(|s| s.end).max()?);
        let index: HashMap<&str, usize> = spans.iter().enumerate().map(|(i, s)| (s.span_id.as_str(), i)).collect();
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); spans.len()];
        let mut roots = Vec::new();
        for (i, span) in spans.iter().enumerate() {
            match span.parent_id.as_deref().and_then(|p| index.get(p)).filter(|&&p| p != i) {
                Some(&p) => children[p].push(i),
                None => roots.push(i),
            }
        }
        let mut order = Vec::with_capacity(spans.len());
        let mut seen = vec![false; spans.len()];
        // Anything a cycle keeps away from the roots is visited as a root of its own.
        for root in roots.into_iter().chain(0..spans.len()) {
            let mut stack = vec![(root, 0)];
            while let Some((i, depth)) = stack.pop() {
                if std::mem::replace(&mut seen[i], true) {
                    continue;
                }
                order.push((i, depth));
                stack.extend(children[i].iter().rev().map(|&c| (c, depth + 1)));
            }
        }
        let mut resources: Vec<(String, usize)> = Vec::new();
        for (i, _) in &order {
            let name = &spans[*i].resource;
            match resources.iter_mut().find(|(r, _)| r == name) {
                Some((_, n)) => *n += 1,
                None => resources.push((name.clone(), 1)),
            }
        }
        let first = &spans[order[0].0];
        Some(Trace {
            id: first.trace_id.clone(),
            title: first.summary(),
            root_resource: first.resource.clone(),
            start,
            end,
            errors: spans.iter().filter(|s| s.error).count(),
            resources,
            spans: order.iter().map(|&(i, depth)| (std::mem::take(&mut spans[i]), depth)).collect(),
        })
    }

    /// Groups loose spans into traces, newest first.
    pub fn group(spans: impl IntoIterator<Item = Span>) -> Vec<Trace> {
        let mut by_id: BTreeMap<String, Vec<Span>> = BTreeMap::new();
        for span in spans {
            by_id.entry(span.trace_id.clone()).or_default().push(span);
        }
        let mut traces: Vec<Trace> = by_id.into_values().filter_map(Trace::assemble).collect();
        traces.sort_by(|a, b| (b.start, &b.id).cmp(&(a.start, &a.id)));
        traces
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InstrumentKind {
    #[default]
    Gauge,
    Counter,
    UpDownCounter,
    Histogram,
}

/// What identifies an instrument: the same name can come from several meters and resources.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct InstrumentId {
    pub resource: String,
    pub meter: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Instrument {
    pub id: InstrumentId,
    pub kind: InstrumentKind,
    /// A UCUM unit such as `s`, `By` or `{request}`.
    pub unit: String,
    pub description: String,
}

/// One instrument's points over a window of time, one series per combination of attributes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MetricData {
    pub id: InstrumentId,
    pub series: Vec<MetricSeries>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MetricSeries {
    pub attributes: Vec<(String, String)>,
    /// Oldest first.
    pub points: Vec<MetricPoint>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MetricPoint {
    /// The end of the point before, or when measuring began.
    pub start: Timestamp,
    /// When the value was last reported. Unchanged values are merged into one point.
    pub end: Timestamp,
    pub value: MetricValue,
    /// How many reports were merged, evenly spaced from `start` to `end`.
    pub reports: u32,
}

impl MetricPoint {
    /// When the value was first reported, so whatever changed did so between `start` and this.
    pub fn first_reported(&self) -> Timestamp {
        let nanos = self.end.duration_since(self.start).as_nanos() / i128::from(self.reports.max(1));
        self.start + SignedDuration::from_nanos_i128(nanos)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MetricValue {
    Number(f64),
    /// Cumulative since the process started. `bounds` has one fewer entry than `counts`.
    Histogram {
        sum: f64,
        count: u64,
        counts: Vec<u64>,
        bounds: Vec<f64>,
    },
}

impl Default for MetricValue {
    fn default() -> Self {
        Self::Number(0.0)
    }
}

/// Estimates percentile `p` (0–100) of a histogram by interpolating inside the bucket it falls
/// in. The last bucket has no upper bound, so it reports its lower one. `None` when empty.
pub fn histogram_percentile(counts: &[u64], bounds: &[f64], p: f64) -> Option<f64> {
    let total: u64 = counts.iter().sum();
    if total == 0 || bounds.is_empty() {
        return None;
    }
    let rank = (p.clamp(0.0, 100.0) / 100.0) * total as f64;
    let mut seen = 0.0;
    for (i, &count) in counts.iter().enumerate() {
        let count = count as f64;
        if count > 0.0 && seen + count >= rank {
            let lower = if i == 0 { 0.0 } else { *bounds.get(i - 1)? };
            let Some(&upper) = bounds.get(i) else { return Some(lower) };
            return Some(lower + (upper - lower) * ((rank - seen) / count).clamp(0.0, 1.0));
        }
        seen += count;
    }
    bounds.last().copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: i64) -> Timestamp {
        Timestamp::from_millisecond(1_700_000_000_000 + ms).expect("in range")
    }

    fn span(id: &str, parent: Option<&str>, start: i64, end: i64) -> Span {
        Span {
            trace_id: "t".into(),
            span_id: id.into(),
            parent_id: parent.map(Into::into),
            name: id.into(),
            resource: if id == "db" { "cache" } else { "web" }.into(),
            start: at(start),
            end: at(end),
            ..Span::default()
        }
    }

    #[test]
    fn spans_follow_their_parents_with_depth() {
        let t = Trace::assemble(vec![
            span("db", Some("call"), 30, 40),
            span("root", None, 0, 100),
            span("call", Some("root"), 10, 90),
            span("late", Some("root"), 95, 99),
        ])
        .expect("spans");
        let order: Vec<_> = t.spans.iter().map(|(s, d)| (s.span_id.as_str(), *d)).collect();
        assert_eq!(order, [("root", 0), ("call", 1), ("db", 2), ("late", 1)]);
        assert_eq!(t.resources, [("web".to_owned(), 3), ("cache".to_owned(), 1)]);
        let (offset, width) = t.extent(&t.spans[1].0);
        assert!((offset - 0.1).abs() < 1e-5 && (width - 0.8).abs() < 1e-5);
    }

    #[test]
    fn orphans_and_cycles_still_appear_once() {
        let t = Trace::assemble(vec![
            span("a", Some("b"), 0, 10),
            span("b", Some("a"), 5, 10),
            span("orphan", Some("gone"), 2, 3),
            span("me", Some("me"), 4, 5),
        ])
        .expect("spans");
        let mut ids: Vec<_> = t.spans.iter().map(|(s, _)| s.span_id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, ["a", "b", "me", "orphan"]);
        assert!(Trace::assemble(Vec::new()).is_none());
    }

    #[test]
    fn a_zero_length_trace_fills_its_row() {
        let t = Trace::assemble(vec![span("a", None, 5, 5)]).expect("spans");
        assert_eq!(t.extent(&t.spans[0].0), (0.0, 1.0));
    }

    #[test]
    fn percentiles_interpolate_and_survive_the_open_bucket() {
        let bounds = [1.0, 2.0, 4.0];
        assert_eq!(histogram_percentile(&[0, 10, 0, 0], &bounds, 50.0), Some(1.5));
        assert_eq!(histogram_percentile(&[0, 0, 0, 3], &bounds, 99.0), Some(4.0));
        assert_eq!(histogram_percentile(&[0, 0, 0, 0], &bounds, 50.0), None);
        assert_eq!(histogram_percentile(&[5], &[], 50.0), None);
    }

    #[test]
    fn severity_numbers_map_to_levels() {
        assert_eq!(
            [0, 1, 5, 9, 13, 17, 21, 24].map(Severity::from_number),
            [
                Severity::Information,
                Severity::Trace,
                Severity::Debug,
                Severity::Information,
                Severity::Warning,
                Severity::Error,
                Severity::Critical,
                Severity::Critical,
            ]
        );
    }
}
