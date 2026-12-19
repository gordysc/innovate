//! OpenTelemetry logs, traces and metrics, and the maths the UI needs on them.
//!
//! OpenTelemetry (OTel) is the standard way .NET services report what they do. The Aspire
//! dashboard collects it; `innovate-aspire` reads it from there into these types. A *log* is a
//! single record. A *span* is one timed piece of work, and a *trace* is the tree of spans one
//! request caused across services. A *metric* is a number measured over time.

// `BTreeMap` keeps its keys sorted, which makes grouping spans into traces come out in a fixed order.
use std::collections::{BTreeMap, HashMap};

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

/// How serious a log record is. Declared from least to most serious, so the derived ordering
/// (`PartialOrd`, `Ord`) lets `Warning` be compared as greater than `Debug`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Severity {
    /// The most detailed level, usually off.
    Trace,
    /// Detail for developers.
    Debug,
    /// Normal events. Also what an unspecified severity counts as.
    #[default]
    Information,
    /// Something unexpected that the service coped with.
    Warning,
    /// An operation failed.
    Error,
    /// The service can't carry on.
    Critical,
}

impl Severity {
    /// Every level, least serious first, for filter menus.
    pub const ALL: [Severity; 6] = [Self::Trace, Self::Debug, Self::Information, Self::Warning, Self::Error, Self::Critical];

    /// From an OTLP severity number: four steps per level, from 1. Zero means unspecified.
    ///
    /// OTLP is OpenTelemetry's wire format. Numbers 9 to 12 are the `Information` band, and any
    /// number that fits no band (including 0) also gives `Information`.
    pub fn from_number(n: i64) -> Self {
        // `1..=4` is an inclusive range pattern, and `21..` matches 21 and everything above.
        match n {
            1..=4 => Self::Trace,
            5..=8 => Self::Debug,
            13..=16 => Self::Warning,
            17..=20 => Self::Error,
            21.. => Self::Critical,
            _ => Self::Information,
        }
    }

    /// The word to show for this level.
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
    /// When it was written.
    pub at: Timestamp,
    /// How serious it is.
    pub severity: Severity,
    /// The service name, matching [`crate::aspire::Resource::display_name`].
    pub resource: String,
    /// The resource's instance ID, which tells replicas apart.
    pub instance: String,
    /// The text of the record.
    pub message: String,
    /// The logger's category, such as `Microsoft.Hosting.Lifetime`.
    pub source: String,
    /// The name of the event, when the code logged a named one.
    pub event_name: Option<String>,
    /// Extra `(key, value)` pairs the code attached.
    pub attributes: Vec<(String, String)>,
    /// The trace this record was written during, to link to it.
    pub trace_id: Option<String>,
    /// The span this record was written during.
    pub span_id: Option<String>,
}

impl LogEntry {
    /// Case-insensitive search over the message, source, resource and attributes.
    ///
    /// Surrounding spaces in `query` are ignored, and an empty query matches everything.
    pub fn matches(&self, query: &str) -> bool {
        // Shadowing: this `query` is a new variable that hides the parameter, so the trimmed,
        // lower-cased text is the only one in reach below.
        let query = query.trim().to_lowercase();
        // `||` stops at the first `true`, so the cheaper checks come first.
        query.is_empty()
            || [&self.message, &self.source, &self.resource].into_iter().any(|s| s.to_lowercase().contains(&query))
            || self.attributes.iter().any(|(k, v)| k.to_lowercase().contains(&query) || v.to_lowercase().contains(&query))
    }
}

/// What part a span played in a request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SpanKind {
    /// Work inside one service. Also what an unknown number gives.
    #[default]
    Internal,
    /// Handling a request that came in.
    Server,
    /// Making a request to another service.
    Client,
    /// Sending a message to a queue or broker.
    Producer,
    /// Receiving a message from a queue or broker.
    Consumer,
}

impl SpanKind {
    /// From an OTLP span kind number: 2 is server, 3 client, 4 producer, 5 consumer. Anything else,
    /// such as 1 (internal) or 0 (unspecified), is `Internal`.
    pub fn from_number(n: i64) -> Self {
        match n {
            2 => Self::Server,
            3 => Self::Client,
            4 => Self::Producer,
            5 => Self::Consumer,
            _ => Self::Internal,
        }
    }

    /// The word to show for this kind.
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

/// One timed piece of work, such as handling a web request or running a database query.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Span {
    /// The trace it belongs to. Every span of one request shares it.
    pub trace_id: String,
    /// Unique among the spans of its trace.
    pub span_id: String,
    /// The span that caused this one. `None` for the first span of a trace.
    pub parent_id: Option<String>,
    /// What the work was, such as `GET /weather`.
    pub name: String,
    /// What part it played.
    pub kind: SpanKind,
    /// The service that did the work.
    pub resource: String,
    /// The resource's instance ID, which tells replicas apart.
    pub instance: String,
    /// The instrumentation library, such as `System.Net.Http`.
    pub scope: String,
    /// When the work began.
    pub start: Timestamp,
    /// When the work ended.
    pub end: Timestamp,
    /// Whether the work failed.
    pub error: bool,
    /// What went wrong, when the service said.
    pub status_message: Option<String>,
    /// Extra `(key, value)` pairs, such as `http.route`.
    pub attributes: Vec<(String, String)>,
    /// Things that happened during the span, such as a logged exception.
    pub events: Vec<SpanEvent>,
    /// Spans in other traces this one is related to.
    pub links: Vec<SpanLink>,
}

impl Span {
    /// How long it took, never negative even if the clocks that stamped the ends disagree.
    pub fn duration(&self) -> SignedDuration {
        self.end.duration_since(self.start).max(SignedDuration::ZERO)
    }

    /// The value of the first attribute called `key`, if any.
    pub fn attribute(&self, key: &str) -> Option<&str> {
        // `find` borrows each `(String, String)` pair; the pattern `|(k, _)|` takes the pair apart.
        // `as_str` turns the `&String` into the `&str` returned, which borrows from `self`.
        self.attributes.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// `GET /weather`, `redis PING`: the name with the detail that tells it from its siblings.
    ///
    /// Web spans give the HTTP method and route, and database spans prefix the database system.
    /// Both old and new OpenTelemetry attribute names are understood. Any other span is just its name.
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

/// Something that happened at one moment inside a span.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpanEvent {
    /// What happened, such as `exception`.
    pub name: String,
    /// When it happened.
    pub at: Timestamp,
    /// Extra `(key, value)` pairs.
    pub attributes: Vec<(String, String)>,
}

/// A pointer to a span in another trace.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpanLink {
    /// The other span's trace.
    pub trace_id: String,
    /// The other span.
    pub span_id: String,
}

/// A trace: its spans in waterfall order, each after its parent, with its depth.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trace {
    /// The ID its spans share.
    pub id: String,
    /// The first span's [`Span::summary`], which names what the whole request was.
    pub title: String,
    /// The service of the first span.
    pub root_resource: String,
    /// When its earliest span began.
    pub start: Timestamp,
    /// When its last span ended.
    pub end: Timestamp,
    /// How many of its spans failed.
    pub errors: usize,
    /// Each span with its depth, `0` for a root. This is waterfall order: a span comes after its
    /// parent, and its children follow it before its next sibling.
    pub spans: Vec<(Span, usize)>,
    /// Each resource with its span count, in order of first appearance.
    pub resources: Vec<(String, usize)>,
}

impl Trace {
    /// How long it took, from its first span's start to its last span's end.
    pub fn duration(&self) -> SignedDuration {
        self.end.duration_since(self.start).max(SignedDuration::ZERO)
    }

    /// Where a span sits in the trace, as `(offset, width)` fractions of its duration.
    ///
    /// Both are between 0 and 1 and `offset + width` never passes 1, so a bar drawn from them
    /// always fits its row. A trace with no length gives `(0.0, 1.0)`, a full bar.
    pub fn extent(&self, span: &Span) -> (f32, f32) {
        let total = self.duration().as_secs_f64();
        if total <= 0.0 {
            return (0.0, 1.0);
        }
        let offset = (span.start.duration_since(self.start).as_secs_f64() / total).clamp(0.0, 1.0);
        let width = (span.duration().as_secs_f64() / total).clamp(0.0, 1.0 - offset);
        // `as f32` rounds to the nearest `f32`. That is fine for a position on screen.
        (offset as f32, width as f32)
    }

    /// Orders one trace's spans into a tree. Spans whose parent is missing become roots, and a
    /// parent cycle can't loop: every span appears exactly once. Empty input gives `None`.
    ///
    /// Takes the spans by value (`mut spans`) because it sorts them and then moves each into the
    /// result. Spans repeated with the same ID are kept once.
    pub fn assemble(mut spans: Vec<Span>) -> Option<Trace> {
        // Sorting by start time (then ID, to make ties repeatable) means siblings come out in the
        // order they began. A tuple compares field by field.
        spans.sort_by(|a, b| (a.start, &a.span_id).cmp(&(b.start, &b.span_id)));
        // `dedup_by` removes only neighbouring repeats. Copies of one span share a start time, so
        // the sort above puts them side by side.
        spans.dedup_by(|a, b| a.span_id == b.span_id);
        // `?` on an `Option` returns `None` from this function when there are no spans.
        let (start, end) = (spans.first()?.start, spans.iter().map(|s| s.end).max()?);
        // Maps a span ID to its position. The `&str` keys borrow from `spans`, so `spans` can't be
        // changed while this exists. That is why the final `take` below comes last.
        let index: HashMap<&str, usize> = spans.iter().enumerate().map(|(i, s)| (s.span_id.as_str(), i)).collect();
        // Positions rather than the spans themselves: `children[p]` lists the positions of `p`'s
        // children, so no span is copied.
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); spans.len()];
        let mut roots = Vec::new();
        for (i, span) in spans.iter().enumerate() {
            // A span with no parent, an unknown parent, or itself as parent is a root.
            // `&&p` takes apart the `&&usize` that `filter` passes in.
            match span.parent_id.as_deref().and_then(|p| index.get(p)).filter(|&&p| p != i) {
                Some(&p) => children[p].push(i),
                None => roots.push(i),
            }
        }
        let mut order = Vec::with_capacity(spans.len());
        let mut seen = vec![false; spans.len()];
        // Anything a cycle keeps away from the roots is visited as a root of its own.
        for root in roots.into_iter().chain(0..spans.len()) {
            // Depth-first walk with an explicit stack instead of recursion, so a very deep trace
            // can't overflow the call stack.
            let mut stack = vec![(root, 0)];
            while let Some((i, depth)) = stack.pop() {
                // `mem::replace` sets `seen[i]` to true and hands back the old value, so one call
                // both checks and marks. Already seen means skip.
                if std::mem::replace(&mut seen[i], true) {
                    continue;
                }
                order.push((i, depth));
                // The stack pops the last item first, so children are pushed in reverse to visit
                // them in their sorted order.
                stack.extend(children[i].iter().rev().map(|&c| (c, depth + 1)));
            }
        }
        // A `Vec` of pairs rather than a map, to keep the order of first appearance.
        let mut resources: Vec<(String, usize)> = Vec::new();
        for (i, _) in &order {
            let name = &spans[*i].resource;
            match resources.iter_mut().find(|(r, _)| r == name) {
                Some((_, n)) => *n += 1,
                None => resources.push((name.clone(), 1)),
            }
        }
        // Indexing is safe here: `spans` is not empty (`first()?` above), and `order` holds every
        // span, so `order[0]` exists. It is the first root.
        let first = &spans[order[0].0];
        Some(Trace {
            id: first.trace_id.clone(),
            title: first.summary(),
            root_resource: first.resource.clone(),
            start,
            end,
            errors: spans.iter().filter(|s| s.error).count(),
            resources,
            // `mem::take` moves a span out and leaves `Span::default()` behind, because a `Vec`
            // can't hand over an element by index. That is why `Span` derives `Default`. Nothing
            // reads `spans` after this, and `first` is not used again.
            spans: order.iter().map(|&(i, depth)| (std::mem::take(&mut spans[i]), depth)).collect(),
        })
    }

    /// Groups loose spans into traces, newest first.
    ///
    /// `spans` is anything that can be iterated by value: a `Vec`, an iterator, and so on
    /// (`impl Trait` in argument position is a generic parameter written inline).
    pub fn group(spans: impl IntoIterator<Item = Span>) -> Vec<Trace> {
        let mut by_id: BTreeMap<String, Vec<Span>> = BTreeMap::new();
        for span in spans {
            // The key is cloned because `span` itself is moved into the vector on the same line.
            // `entry` finds the slot with one lookup and `or_default` makes an empty `Vec` if it
            // is new.
            by_id.entry(span.trace_id.clone()).or_default().push(span);
        }
        // `filter_map` drops the `None`s (a group `assemble` can't build, which can't happen for a
        // non-empty group). `collect` builds a `Vec` because of the annotation on `traces`.
        let mut traces: Vec<Trace> = by_id.into_values().filter_map(Trace::assemble).collect();
        // `b` before `a` sorts newest first.
        traces.sort_by(|a, b| (b.start, &b.id).cmp(&(a.start, &a.id)));
        traces
    }
}

/// What a metric measures and how its numbers behave.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InstrumentKind {
    /// A value that goes up and down, such as memory in use.
    #[default]
    Gauge,
    /// A total that only goes up, such as requests served.
    Counter,
    /// A total that goes up and down, such as requests in progress.
    UpDownCounter,
    /// A spread of values in buckets, such as how long requests took.
    Histogram,
}

/// What identifies an instrument: the same name can come from several meters and resources.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct InstrumentId {
    /// The service that reports it.
    pub resource: String,
    /// The group of instruments, usually a library, that it belongs to.
    pub meter: String,
    /// The instrument's own name, such as `http.server.request.duration`.
    pub name: String,
}

/// A thing a service measures, such as request time or memory use.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Instrument {
    /// Which one it is.
    pub id: InstrumentId,
    /// How its numbers behave.
    pub kind: InstrumentKind,
    /// A UCUM unit such as `s`, `By` or `{request}`.
    pub unit: String,
    /// What it measures, in the service's words.
    pub description: String,
}

/// One instrument's points over a window of time, one series per combination of attributes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MetricData {
    /// The instrument they belong to.
    pub id: InstrumentId,
    /// A line for each combination of attributes, such as each HTTP route.
    pub series: Vec<MetricSeries>,
}

/// The points of one instrument for one combination of attributes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MetricSeries {
    /// The `(key, value)` pairs that tell this series from its siblings.
    pub attributes: Vec<(String, String)>,
    /// Oldest first.
    pub points: Vec<MetricPoint>,
}

/// A value over a stretch of time. See [`Self::reports`] for why that is a stretch and not a moment.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MetricPoint {
    /// The end of the point before, or when measuring began.
    pub start: Timestamp,
    /// When the value was last reported. Unchanged values are merged into one point.
    pub end: Timestamp,
    /// What was measured.
    pub value: MetricValue,
    /// How many reports were merged, evenly spaced from `start` to `end`.
    pub reports: u32,
}

impl MetricPoint {
    /// When the value was first reported, so whatever changed did so between `start` and this.
    ///
    /// Reports are evenly spaced, so this is one report's share of the span from `start`.
    pub fn first_reported(&self) -> Timestamp {
        // `max(1)` avoids dividing by zero when `reports` is 0. Nanoseconds are an `i128`, and
        // `i128::from(u32)` can't lose anything, unlike an `as` cast.
        let nanos = self.end.duration_since(self.start).as_nanos() / i128::from(self.reports.max(1));
        self.start + SignedDuration::from_nanos_i128(nanos)
    }
}

/// What a point measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MetricValue {
    /// A single reading, for gauges and counters.
    Number(f64),
    /// Cumulative since the process started. `bounds` has one fewer entry than `counts`.
    Histogram {
        /// The total of every value recorded.
        sum: f64,
        /// How many values were recorded.
        count: u64,
        /// How many values fell in each bucket.
        counts: Vec<u64>,
        /// The upper edge of each bucket but the last, which has no upper edge.
        bounds: Vec<f64>,
    },
}

// Written by hand because `#[derive(Default)]` on an enum with data needs a `#[default]` unit
// variant, and `Number` carries a value.
impl Default for MetricValue {
    fn default() -> Self {
        Self::Number(0.0)
    }
}

/// Estimates percentile `p` (0–100) of a histogram by interpolating inside the bucket it falls
/// in. The last bucket has no upper bound, so it reports its lower one. `None` when empty.
///
/// `counts` and `bounds` are as in [`MetricValue::Histogram`]. Both are slices (`&[T]`), so a
/// `Vec` can be passed by borrowing it.
pub fn histogram_percentile(counts: &[u64], bounds: &[f64], p: f64) -> Option<f64> {
    let total: u64 = counts.iter().sum();
    if total == 0 || bounds.is_empty() {
        return None;
    }
    // The position, counted in values, of the one we want. `as f64` is exact for counts below 2^53.
    let rank = (p.clamp(0.0, 100.0) / 100.0) * total as f64;
    let mut seen = 0.0;
    for (i, &count) in counts.iter().enumerate() {
        let count = count as f64;
        if count > 0.0 && seen + count >= rank {
            // `get` returns `None` instead of panicking when `bounds` is too short, and `?` passes
            // that `None` up to the caller.
            let lower = if i == 0 { 0.0 } else { *bounds.get(i - 1)? };
            // `let ... else` binds `upper` or runs the `else` block, which must leave. No upper
            // bound means this is the open last bucket.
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

    /// A timestamp `ms` milliseconds after a fixed start.
    fn at(ms: i64) -> Timestamp {
        Timestamp::from_millisecond(1_700_000_000_000 + ms).expect("in range")
    }

    /// A span with the given ID, parent and times in milliseconds. The span called `db` belongs to
    /// the `cache` resource, and every other one to `web`.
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

    /// Spans come out parent first, children in start order, each with its depth.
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

    /// Spans with a missing parent, a parent cycle or themselves as parent still appear exactly once.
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

    /// A trace with no length gives a full-width bar.
    #[test]
    fn a_zero_length_trace_fills_its_row() {
        let t = Trace::assemble(vec![span("a", None, 5, 5)]).expect("spans");
        assert_eq!(t.extent(&t.spans[0].0), (0.0, 1.0));
    }

    /// Percentiles are interpolated inside a bucket, and the open last bucket gives its lower edge.
    #[test]
    fn percentiles_interpolate_and_survive_the_open_bucket() {
        let bounds = [1.0, 2.0, 4.0];
        assert_eq!(histogram_percentile(&[0, 10, 0, 0], &bounds, 50.0), Some(1.5));
        assert_eq!(histogram_percentile(&[0, 0, 0, 3], &bounds, 99.0), Some(4.0));
        assert_eq!(histogram_percentile(&[0, 0, 0, 0], &bounds, 50.0), None);
        assert_eq!(histogram_percentile(&[5], &[], 50.0), None);
    }

    /// Each OTLP severity number lands on the right level, including the edges of each band.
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
