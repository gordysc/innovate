//! Pure unit formatting, instrument grouping, attribute filtering/splitting and time bucketing for Metrics.

use std::collections::{BTreeMap, BTreeSet};

use innovate_core::format;
use innovate_core::telemetry::{Instrument, InstrumentKind, MetricData, MetricPoint, MetricSeries, MetricValue, histogram_percentile};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use rune_kit::natural_cmp;

/// Available metric lookback windows, matching Aspire's choices.
pub const WINDOWS: &[(&str, &str, u32)] = &[
    ("60", "1 min", 60),
    ("300", "5 min", 300),
    ("900", "15 min", 900),
    ("1800", "30 min", 1_800),
    ("3600", "1 hour", 3_600),
    ("10800", "3 hours", 10_800),
    ("21600", "6 hours", 21_600),
    ("43200", "12 hours", 43_200),
];

/// Upper bound on buckets plotted in one chart so long windows stay crisp and readable.
const MAX_BUCKETS: usize = 60;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CounterMode {
    #[default]
    Rate,
    Total,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HistogramMode {
    #[default]
    Percentiles,
    Count,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum SplitBy {
    #[default]
    All,
    Combined,
    Attribute(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceGroup {
    pub resource: String,
    pub meters: Vec<MeterGroup>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeterGroup {
    pub meter: String,
    /// Indexes into `app.aspire.instruments`.
    pub instruments: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttributeFacet {
    pub key: String,
    pub values: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ChartSeries {
    pub name: String,
    pub values: Vec<f32>,
    pub latest: Option<f64>,
    pub min: Option<f64>,
    pub avg: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueRow {
    pub time: String,
    pub series: String,
    pub cells: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct MetricPlot {
    pub labels: Vec<String>,
    pub series: Vec<ChartSeries>,
    pub headers: Vec<&'static str>,
    pub rows: Vec<ValueRow>,
    pub is_rate: bool,
    pub is_count: bool,
}

// UCUM unit formatting

/// Formats a metric value for people, translating UCUM units (`By`, `s`, `ms`, `%`, `{request}`, …).
pub fn format_unit_value(value: f64, unit: &str) -> String {
    if !value.is_finite() {
        return "—".to_owned();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let abs = value.abs();
    match unit.trim() {
        "By" | "B" => format!("{sign}{}", format::bytes(abs.round() as u64)),
        "By/s" | "B/s" => format!("{sign}{}", format::rate(abs)),
        "s" => format_duration_secs(value),
        "ms" => format_duration_secs(value / 1_000.0),
        "us" | "µs" => format_duration_secs(value / 1_000_000.0),
        "ns" => format_duration_secs(value / 1_000_000_000.0),
        "%" => format!("{sign}{}", format::percent(abs)),
        "" | "1" => format_compact_number(value),
        other => {
            if let Some(noun) = other.strip_prefix('{').and_then(|s| s.strip_suffix('}'))
                && !noun.is_empty()
            {
                let word = if (abs - 1.0).abs() < 1e-9 { noun.to_owned() } else { pluralize(noun) };
                format!("{} {word}", format_compact_number(value))
            } else {
                format!("{} {other}", format_compact_number(value))
            }
        }
    }
}

/// Compact format for chart Y-axis ticks (omits verbose `{noun}` words so axis stays narrow).
pub fn format_unit_axis(value: f64, unit: &str) -> String {
    if !value.is_finite() {
        return "—".to_owned();
    }
    match unit.trim() {
        "By" | "B" | "By/s" | "B/s" | "s" | "ms" | "us" | "µs" | "ns" | "%" => format_unit_value(value, unit),
        other if other.starts_with('{') && other.ends_with('}') => format_compact_number(value),
        "" | "1" => format_compact_number(value),
        other => format!("{} {other}", format_compact_number(value)),
    }
}

/// Formats a counter rate (`/s`) using the instrument's UCUM unit.
pub fn format_rate_value(per_second: f64, unit: &str) -> String {
    if !per_second.is_finite() {
        return "—".to_owned();
    }
    let sign = if per_second < 0.0 { "-" } else { "" };
    let abs = per_second.abs();
    match unit.trim() {
        "By" | "B" => format!("{sign}{}", format::rate(abs)),
        "" | "1" => format!("{}/s", format_compact_number(per_second)),
        other => {
            if let Some(noun) = other.strip_prefix('{').and_then(|s| s.strip_suffix('}'))
                && !noun.is_empty()
            {
                format!("{} {}/s", format_compact_number(per_second), pluralize(noun))
            } else {
                format!("{} {other}/s", format_compact_number(per_second))
            }
        }
    }
}

/// Compact rate format for Y-axis ticks.
pub fn format_rate_axis(per_second: f64, unit: &str) -> String {
    if !per_second.is_finite() {
        return "—".to_owned();
    }
    match unit.trim() {
        "By" | "B" => format::rate(per_second.max(0.0)),
        _ => format!("{}/s", format_compact_number(per_second)),
    }
}

/// Human-friendly name for a UCUM unit, for instrument metadata badges.
pub fn human_unit_name(unit: &str) -> String {
    match unit.trim() {
        "By" | "B" => "Bytes".to_owned(),
        "s" => "Seconds".to_owned(),
        "ms" => "Milliseconds".to_owned(),
        "us" | "µs" => "Microseconds".to_owned(),
        "ns" => "Nanoseconds".to_owned(),
        "%" => "Percent".to_owned(),
        "" | "1" => "Count".to_owned(),
        other => {
            if let Some(noun) = other.strip_prefix('{').and_then(|s| s.strip_suffix('}'))
                && !noun.is_empty()
            {
                let plural = pluralize(noun);
                let mut chars = plural.chars();
                match chars.next() {
                    Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                    None => "Count".to_owned(),
                }
            } else {
                other.to_owned()
            }
        }
    }
}

pub fn kind_label(kind: InstrumentKind) -> &'static str {
    match kind {
        InstrumentKind::Gauge => "Gauge",
        InstrumentKind::Counter => "Counter",
        InstrumentKind::UpDownCounter => "Up/down counter",
        InstrumentKind::Histogram => "Histogram",
    }
}

pub fn kind_short(kind: InstrumentKind) -> &'static str {
    match kind {
        InstrumentKind::Gauge => "Gauge",
        InstrumentKind::Counter => "Counter",
        InstrumentKind::UpDownCounter => "Up/Down",
        InstrumentKind::Histogram => "Hist",
    }
}

fn format_duration_secs(secs: f64) -> String {
    let sign = if secs < 0.0 { "-" } else { "" };
    let abs = secs.abs();
    if abs == 0.0 {
        return "0 ms".to_owned();
    }
    if abs < 1e-6 {
        return format!("{sign}{:.0} ns", abs * 1e9);
    }
    let micros = (abs * 1_000_000.0).round();
    if micros <= i64::MAX as f64 {
        format!("{sign}{}", format::duration(SignedDuration::from_micros(micros as i64)))
    } else {
        format!("{sign}{abs:.1} s")
    }
}

pub fn format_compact_number(v: f64) -> String {
    if !v.is_finite() {
        return "—".to_owned();
    }
    let sign = if v < 0.0 { "-" } else { "" };
    let abs = v.abs();
    if abs >= 1_000_000_000.0 {
        format!("{sign}{:.2}B", abs / 1_000_000_000.0)
    } else if abs >= 1_000_000.0 {
        format!("{sign}{:.2}M", abs / 1_000_000.0)
    } else if abs >= 10_000.0 {
        format!("{sign}{:.1}k", abs / 1_000.0)
    } else if (abs - abs.round()).abs() < 1e-6 {
        format!("{sign}{}", format::thousands(abs.round() as usize))
    } else if abs >= 100.0 {
        format!("{sign}{abs:.0}")
    } else if abs >= 10.0 {
        format!("{sign}{abs:.1}")
    } else {
        format!("{sign}{abs:.2}")
    }
}

fn pluralize(noun: &str) -> String {
    if noun.ends_with('s') || noun.contains(' ') { noun.to_owned() } else { format!("{noun}s") }
}

// Grouping & facets

/// Groups instruments by resource, then meter, filtered by optional resource and search text.
pub fn group_instruments(instruments: &[Instrument], resource_filter: Option<&str>, query: &str) -> Vec<ResourceGroup> {
    let q = query.trim().to_lowercase();
    let mut by_res: BTreeMap<String, BTreeMap<String, Vec<usize>>> = BTreeMap::new();
    for (idx, inst) in instruments.iter().enumerate() {
        if let Some(res) = resource_filter
            && inst.id.resource != res
        {
            continue;
        }
        if !q.is_empty() {
            let hit = inst.id.name.to_lowercase().contains(&q)
                || inst.id.meter.to_lowercase().contains(&q)
                || inst.id.resource.to_lowercase().contains(&q)
                || inst.description.to_lowercase().contains(&q);
            if !hit {
                continue;
            }
        }
        by_res.entry(inst.id.resource.clone()).or_default().entry(inst.id.meter.clone()).or_default().push(idx);
    }

    let mut groups: Vec<ResourceGroup> = by_res
        .into_iter()
        .map(|(resource, meters_map)| {
            let mut meters: Vec<MeterGroup> = meters_map
                .into_iter()
                .map(|(meter, mut list)| {
                    list.sort_by(|&a, &b| natural_cmp(&instruments[a].id.name, &instruments[b].id.name));
                    MeterGroup { meter, instruments: list }
                })
                .collect();
            meters.sort_by(|a, b| natural_cmp(&a.meter, &b.meter));
            ResourceGroup { resource, meters }
        })
        .collect();
    groups.sort_by(|a, b| natural_cmp(&a.resource, &b.resource));
    groups
}

/// Extracts all distinct attribute keys and their sorted values from `data`.
pub fn extract_facets(data: &MetricData) -> Vec<AttributeFacet> {
    let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for series in &data.series {
        for (k, v) in &series.attributes {
            map.entry(k.clone()).or_default().insert(v.clone());
        }
    }
    map.into_iter()
        .map(|(key, vals)| {
            let mut values: Vec<String> = vals.into_iter().collect();
            values.sort_by(|a, b| natural_cmp(a, b));
            AttributeFacet { key, values }
        })
        .collect()
}

// Bucketing & chart/table series construction

/// How the user chose to look at an instrument.
#[derive(Clone, Copy, Debug)]
pub struct PlotView<'a> {
    pub window_seconds: u32,
    pub split_by: &'a SplitBy,
    pub counter_mode: CounterMode,
    pub histogram_mode: HistogramMode,
}

/// Computes chart series and table rows for `instrument` and `data`, applying attribute filters,
/// splitting/aggregation, kind-specific modes and even time bucketing.
pub fn build_metric_plot(
    instrument: &Instrument,
    data: &MetricData,
    attr_filters: &BTreeMap<String, String>,
    view: &PlotView<'_>,
) -> MetricPlot {
    let matching: Vec<&MetricSeries> =
        data.series.iter().filter(|s| attr_filters.iter().all(|(fk, fv)| s.attributes.iter().any(|(k, v)| k == fk && v == fv))).collect();
    let Some(grid) = Grid::covering(matching.iter().flat_map(|s| &s.points), view.window_seconds) else {
        return MetricPlot::default();
    };
    let labels = grid.labels();
    let groups = group_series(&matching, view.split_by);

    match instrument.kind {
        InstrumentKind::Gauge | InstrumentKind::UpDownCounter => {
            build_gauge_plot(instrument, &groups, &grid, &labels, instrument.kind == InstrumentKind::UpDownCounter)
        }
        InstrumentKind::Counter => build_counter_plot(instrument, &groups, &grid, &labels, view.counter_mode),
        InstrumentKind::Histogram => build_histogram_plot(instrument, &groups, &grid, &labels, view.histogram_mode),
    }
}

/// Even slices of time, so the chart's x axis is true however irregular the points are.
struct Grid {
    origin: Timestamp,
    /// Seconds in each bucket.
    step: f64,
    len: usize,
}

impl Grid {
    fn covering<'a>(points: impl Iterator<Item = &'a MetricPoint> + Clone, window_seconds: u32) -> Option<Self> {
        let end = points.clone().map(|p| p.end).max()?;
        let start = points.clone().map(|p| p.start).min()?.max(end - SignedDuration::from_secs(i64::from(window_seconds)));
        let span = end.duration_since(start).as_secs_f64();
        // Whole reporting intervals, or a steady counter would look uneven.
        let interval = points.map(|p| p.first_reported().duration_since(p.start).as_secs_f64()).filter(|s| *s > 0.0).fold(span, f64::min);
        let interval = interval.max(1.0);
        let step = (span / MAX_BUCKETS as f64 / interval).ceil().max(1.0) * interval;
        // The slack keeps a few stray milliseconds from adding a bucket of their own.
        let len = ((span / step - 0.05).ceil().max(1.0) as usize).min(MAX_BUCKETS);
        Some(Self { origin: end - SignedDuration::from_secs_f64(step * len as f64), step, len })
    }

    fn labels(&self) -> Vec<String> {
        let tz = TimeZone::system();
        (1..=self.len)
            .map(|b| self.origin + SignedDuration::from_secs_f64(self.step * b as f64))
            .map(|end| end.to_zoned_datetime(tz.clone()).strftime("%H:%M:%S").to_string())
            .collect()
    }

    /// Where `at` is, counted in buckets.
    fn position(&self, at: Timestamp) -> f64 {
        at.duration_since(self.origin).as_secs_f64() / self.step
    }

    /// The bucket holding the moment `at`, if it isn't before the first. Each holds its end, not its start.
    fn bucket(&self, at: Timestamp) -> Option<usize> {
        let position = self.position(at);
        (position > 0.0).then(|| (position.ceil() as usize - 1).min(self.len - 1))
    }

    /// The buckets between `from` and `to`, with the seconds spent in each.
    fn overlaps(&self, from: Timestamp, to: Timestamp) -> Vec<(usize, f64)> {
        let (start, end) = (self.position(from).max(0.0), self.position(to).min(self.len as f64));
        if from >= to {
            // A moment still counts, if only just.
            return self.bucket(to).map(|b| (b, f64::EPSILON)).into_iter().collect();
        }
        (start as usize..self.len)
            .map(|b| (b, (end.min(b as f64 + 1.0) - start.max(b as f64)) * self.step))
            .take_while(|(_, seconds)| *seconds > 0.0)
            .collect()
    }
}

fn group_series<'a>(series: &[&'a MetricSeries], split_by: &SplitBy) -> Vec<(String, Vec<&'a MetricSeries>)> {
    let mut map: BTreeMap<String, Vec<&'a MetricSeries>> = BTreeMap::new();
    match split_by {
        SplitBy::Combined => {
            map.insert("All".to_owned(), series.to_vec());
        }
        SplitBy::Attribute(key) => {
            for &s in series {
                let val = s.attributes.iter().find(|(k, _)| k == key).map_or_else(|| "(none)".to_owned(), |(_, v)| v.clone());
                map.entry(val).or_default().push(s);
            }
        }
        SplitBy::All => {
            // Omit attributes that are identical across every matching series so labels stay concise.
            let varying: BTreeSet<&str> = if series.len() > 1 {
                let all_keys: BTreeSet<&str> = series.iter().flat_map(|s| s.attributes.iter().map(|(k, _)| k.as_str())).collect();
                all_keys
                    .into_iter()
                    .filter(|&k| {
                        let first = series[0].attributes.iter().find(|(ak, _)| ak == k).map(|(_, v)| v.as_str());
                        series[1..].iter().any(|s| s.attributes.iter().find(|(ak, _)| ak == k).map(|(_, v)| v.as_str()) != first)
                    })
                    .collect()
            } else {
                BTreeSet::new()
            };
            let mut uses: BTreeMap<String, BTreeSet<&[(String, String)]>> = BTreeMap::new();
            for s in series {
                uses.entry(series_label(s, &varying)).or_default().insert(&s.attributes);
            }
            for &s in series {
                let mut label = series_label(s, &varying);
                // `region=west` and `zone=west` both shorten to `west`, yet they're different series.
                if uses.get(&label).is_some_and(|same| same.len() > 1) {
                    label = s.attributes.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" · ");
                }
                map.entry(label).or_default().push(s);
            }
        }
    }
    map.into_iter().collect()
}

fn series_label(s: &MetricSeries, varying: &BTreeSet<&str>) -> String {
    if s.attributes.is_empty() {
        return "Value".to_owned();
    }
    let parts: Vec<&str> = if varying.is_empty() {
        s.attributes.iter().map(|(_, v)| v.as_str()).collect()
    } else {
        s.attributes.iter().filter(|(k, _)| varying.contains(k.as_str())).map(|(_, v)| v.as_str()).collect()
    };
    if parts.is_empty() { "Value".to_owned() } else { parts.join(" · ") }
}

fn summarize(values: &[f32]) -> (Option<f64>, Option<f64>, Option<f64>, Option<f64>) {
    let mut latest = None;
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut sum = 0.0;
    let mut count = 0_usize;
    for &v in values {
        if v.is_finite() {
            let fv = f64::from(v);
            latest = Some(fv);
            min = min.min(fv);
            max = max.max(fv);
            sum += fv;
            count += 1;
        }
    }
    if count == 0 { (None, None, None, None) } else { (latest, Some(min), Some(sum / count as f64), Some(max)) }
}

/// Orders rows by bucket, not by the clock text in them, which starts over at midnight.
fn newest_first(mut rows: Vec<(usize, ValueRow)>) -> Vec<ValueRow> {
    rows.sort_by(|(a, x), (b, y)| b.cmp(a).then_with(|| natural_cmp(&x.series, &y.series)));
    rows.into_iter().map(|(_, row)| row).collect()
}

fn build_gauge_plot(
    instrument: &Instrument,
    groups: &[(String, Vec<&MetricSeries>)],
    grid: &Grid,
    labels: &[String],
    sum_merge: bool,
) -> MetricPlot {
    let n = grid.len;
    let multi = groups.len() > 1;
    let mut chart_series = Vec::with_capacity(groups.len());
    let mut rows: Vec<(usize, ValueRow)> = Vec::new();

    for (name, members) in groups {
        let mut sums = vec![0.0_f64; n];
        let mut counts = vec![0_usize; n];
        for s in members {
            let mut per_series = vec![(0.0_f64, 0.0_f64); n];
            for p in &s.points {
                if let MetricValue::Number(v) = p.value {
                    for (b, seconds) in grid.overlaps(p.start, p.end) {
                        per_series[b].0 += v * seconds;
                        per_series[b].1 += seconds;
                    }
                }
            }
            for (b, (weighted, seconds)) in per_series.into_iter().enumerate() {
                if seconds > 0.0 {
                    sums[b] += weighted / seconds;
                    counts[b] += 1;
                }
            }
        }
        let values: Vec<f32> = (0..n)
            .map(|b| {
                if counts[b] == 0 {
                    f32::NAN
                } else if sum_merge {
                    sums[b] as f32
                } else {
                    (sums[b] / counts[b] as f64) as f32
                }
            })
            .collect();
        let (latest, min, avg, max) = summarize(&values);
        chart_series.push(ChartSeries { name: name.clone(), values: values.clone(), latest, min, avg, max });

        for (b, &v) in values.iter().enumerate().rev() {
            if v.is_finite() {
                let cells = vec![format_unit_value(f64::from(v), &instrument.unit)];
                rows.push((b, ValueRow { time: labels[b].clone(), series: name.clone(), cells }));
            }
        }
    }

    let headers = if multi { vec!["Time", "Series", "Value"] } else { vec!["Time", "Value"] };
    MetricPlot { labels: labels.to_vec(), series: chart_series, headers, rows: newest_first(rows), is_rate: false, is_count: false }
}

fn build_counter_plot(
    instrument: &Instrument,
    groups: &[(String, Vec<&MetricSeries>)],
    grid: &Grid,
    labels: &[String],
    mode: CounterMode,
) -> MetricPlot {
    let n = grid.len;
    let multi = groups.len() > 1;
    let mut chart_series = Vec::with_capacity(groups.len());
    let mut rows: Vec<(usize, ValueRow)> = Vec::new();

    for (name, members) in groups {
        let mut total_per_bucket = vec![0.0_f64; n];
        let mut total_seen = vec![false; n];
        let mut rate_per_bucket = vec![0.0_f64; n];
        let mut rate_seen = vec![false; n];

        for s in members {
            // Before its first report a counter was zero.
            let mut prev = 0.0;
            let mut latest_in_bucket: Vec<Option<f64>> = vec![None; n];
            let mut s_delta = vec![0.0_f64; n];
            let mut s_dt = vec![0.0_f64; n];
            for p in &s.points {
                let MetricValue::Number(v) = p.value else { continue };
                for (b, seconds) in grid.overlaps(p.start, p.end) {
                    latest_in_bucket[b] = Some(v);
                    s_dt[b] += seconds;
                }
                // A lower value means the counter started over.
                let increase = if v >= prev { v - prev } else { v.max(0.0) };
                let changed_by = p.first_reported();
                let took = changed_by.duration_since(p.start).as_secs_f64();
                for (b, seconds) in grid.overlaps(p.start, changed_by) {
                    s_delta[b] += if took > 0.0 { increase * seconds / took } else { increase };
                }
                prev = v;
            }
            for b in 0..n {
                if let Some(v) = latest_in_bucket[b] {
                    total_per_bucket[b] += v;
                    total_seen[b] = true;
                }
                if s_dt[b] > f64::EPSILON {
                    rate_per_bucket[b] += s_delta[b] / s_dt[b];
                    rate_seen[b] = true;
                }
            }
        }

        let rate_vals: Vec<f32> = (0..n).map(|b| if rate_seen[b] { rate_per_bucket[b] as f32 } else { f32::NAN }).collect();
        let total_vals: Vec<f32> = (0..n).map(|b| if total_seen[b] { total_per_bucket[b] as f32 } else { f32::NAN }).collect();

        let plotted = match mode {
            CounterMode::Rate => &rate_vals,
            CounterMode::Total => &total_vals,
        };
        let (latest, min, avg, max) = summarize(plotted);
        chart_series.push(ChartSeries { name: name.clone(), values: plotted.clone(), latest, min, avg, max });

        for b in (0..n).rev() {
            if total_seen[b] || rate_seen[b] {
                let r_str = if rate_seen[b] { format_rate_value(f64::from(rate_vals[b]), &instrument.unit) } else { "—".to_owned() };
                let t_str = if total_seen[b] { format_unit_value(f64::from(total_vals[b]), &instrument.unit) } else { "—".to_owned() };
                rows.push((b, ValueRow { time: labels[b].clone(), series: name.clone(), cells: vec![r_str, t_str] }));
            }
        }
    }

    let headers = if multi { vec!["Time", "Series", "Rate", "Total"] } else { vec!["Time", "Rate", "Total"] };
    MetricPlot {
        labels: labels.to_vec(),
        series: chart_series,
        headers,
        rows: newest_first(rows),
        is_rate: mode == CounterMode::Rate,
        is_count: false,
    }
}

fn histogram_delta(prev: Option<&MetricPoint>, curr: &MetricPoint) -> Option<(Vec<u64>, Vec<f64>, u64)> {
    let MetricValue::Histogram { count, counts, bounds, .. } = &curr.value else { return None };
    let (delta_counts, delta_count) = match prev.map(|p| &p.value) {
        Some(MetricValue::Histogram { count: prev_count, counts: prev_counts, .. })
            if prev_counts.len() == counts.len() && count >= prev_count =>
        {
            let dc: Vec<u64> = counts.iter().zip(prev_counts).map(|(c, p)| c.saturating_sub(*p)).collect();
            (dc, count.saturating_sub(*prev_count))
        }
        _ => (counts.clone(), *count),
    };
    Some((delta_counts, bounds.clone(), delta_count))
}

fn build_histogram_plot(
    instrument: &Instrument,
    groups: &[(String, Vec<&MetricSeries>)],
    grid: &Grid,
    labels: &[String],
    mode: HistogramMode,
) -> MetricPlot {
    let n = grid.len;
    let multi = groups.len() > 1;
    let mut chart_series = Vec::new();
    let mut rows: Vec<(usize, ValueRow)> = Vec::new();

    for (name, members) in groups {
        let mut bucket_counts: Vec<Vec<u64>> = vec![Vec::new(); n];
        let mut bucket_bounds: Vec<Vec<f64>> = vec![Vec::new(); n];
        let mut bucket_total = vec![0_u64; n];
        let mut bucket_seen = vec![false; n];

        for s in members {
            let mut prev: Option<&MetricPoint> = None;
            for p in &s.points {
                if let Some(b) = grid.bucket(p.first_reported())
                    && let Some((dc, bounds, total)) = histogram_delta(prev, p)
                {
                    if bucket_counts[b].is_empty() {
                        bucket_counts[b] = dc;
                        bucket_bounds[b] = bounds;
                    } else if bucket_counts[b].len() == dc.len() {
                        for (acc, v) in bucket_counts[b].iter_mut().zip(dc) {
                            *acc = acc.saturating_add(v);
                        }
                    }
                    bucket_total[b] = bucket_total[b].saturating_add(total);
                    bucket_seen[b] = true;
                }
                prev = Some(p);
            }
        }

        let mut p50 = vec![f32::NAN; n];
        let mut p90 = vec![f32::NAN; n];
        let mut p99 = vec![f32::NAN; n];
        let mut cnt = vec![f32::NAN; n];

        for b in 0..n {
            if !bucket_seen[b] {
                continue;
            }
            cnt[b] = bucket_total[b] as f32;
            if let Some(v) = histogram_percentile(&bucket_counts[b], &bucket_bounds[b], 50.0) {
                p50[b] = v as f32;
            }
            if let Some(v) = histogram_percentile(&bucket_counts[b], &bucket_bounds[b], 90.0) {
                p90[b] = v as f32;
            }
            if let Some(v) = histogram_percentile(&bucket_counts[b], &bucket_bounds[b], 99.0) {
                p99[b] = v as f32;
            }
        }

        match mode {
            HistogramMode::Percentiles => {
                let prefix = if multi { format!("{name} ") } else { String::new() };
                // When more than 2 dimensions are split at once, plot p50 and p99 to keep the chart legible.
                let picks: &[(&str, &Vec<f32>)] =
                    if groups.len() > 2 { &[("p50", &p50), ("p99", &p99)] } else { &[("p50", &p50), ("p90", &p90), ("p99", &p99)] };
                for &(tag, vals) in picks {
                    let (latest, min, avg, max) = summarize(vals);
                    chart_series.push(ChartSeries { name: format!("{prefix}{tag}"), values: vals.clone(), latest, min, avg, max });
                }
            }
            HistogramMode::Count => {
                let (latest, min, avg, max) = summarize(&cnt);
                chart_series.push(ChartSeries { name: name.clone(), values: cnt.clone(), latest, min, avg, max });
            }
        }

        for b in (0..n).rev() {
            if bucket_seen[b] {
                let fmt_p = |v: f32| if v.is_finite() { format_unit_value(f64::from(v), &instrument.unit) } else { "—".to_owned() };
                let cells = vec![fmt_p(p50[b]), fmt_p(p90[b]), fmt_p(p99[b]), format::thousands(bucket_total[b] as usize)];
                rows.push((b, ValueRow { time: labels[b].clone(), series: name.clone(), cells }));
            }
        }
    }

    let headers = if multi { vec!["Time", "Series", "p50", "p90", "p99", "Count"] } else { vec!["Time", "p50", "p90", "p99", "Count"] };
    MetricPlot {
        labels: labels.to_vec(),
        series: chart_series,
        headers,
        rows: newest_first(rows),
        is_rate: false,
        is_count: mode == HistogramMode::Count,
    }
}

#[cfg(test)]
mod tests {
    use innovate_core::telemetry::InstrumentId;

    use super::*;
    use crate::demo;

    fn view(split_by: &SplitBy, counter_mode: CounterMode, histogram_mode: HistogramMode) -> PlotView<'_> {
        PlotView { window_seconds: 300, split_by, counter_mode, histogram_mode }
    }

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(1_700_000_000 + second).expect("in range")
    }

    fn instrument(kind: InstrumentKind) -> Instrument {
        let id = InstrumentId { resource: "api".into(), meter: "m".into(), name: "n".into() };
        Instrument { id, kind, unit: String::new(), description: String::new() }
    }

    fn number(start: i64, end: i64, reports: u32, value: f64) -> MetricPoint {
        MetricPoint { start: at(start), end: at(end), value: MetricValue::Number(value), reports }
    }

    fn data(series: Vec<(&[(&str, &str)], Vec<MetricPoint>)>) -> MetricData {
        let series = series.into_iter().map(|(attributes, points)| MetricSeries {
            attributes: attributes.iter().map(|&(k, v)| (k.into(), v.into())).collect(),
            points,
        });
        MetricData { series: series.collect(), ..MetricData::default() }
    }

    #[test]
    fn merged_points_fill_the_time_they_cover() {
        let data = data(vec![(&[], vec![number(0, 40, 40, 2.0), number(40, 60, 20, 8.0)])]);
        let view = view(&SplitBy::Combined, CounterMode::Rate, HistogramMode::Count);
        let plot = build_metric_plot(&instrument(InstrumentKind::Gauge), &data, &BTreeMap::new(), &view);
        let values = &plot.series[0].values;
        assert_eq!((values.len(), values[0], values[39], values[40], values[59]), (60, 2.0, 2.0, 8.0, 8.0));
    }

    #[test]
    fn counters_rise_when_first_reported_and_then_rest() {
        // 10 more within the first second of a minute, after a baseline from before the window.
        let data = data(vec![(&[], vec![number(-400, -240, 160, 500.0), number(-240, 60, 300, 510.0)])]);
        let view = view(&SplitBy::Combined, CounterMode::Rate, HistogramMode::Count);
        let plot = build_metric_plot(&instrument(InstrumentKind::Counter), &data, &BTreeMap::new(), &view);
        let values = &plot.series[0].values;
        assert_eq!((values.len(), values[0], values[1]), (60, 2.0, 0.0));
        assert!(values[1..].iter().all(|v| *v == 0.0));
    }

    #[test]
    fn series_that_shorten_to_the_same_name_stay_apart() {
        let points = || vec![number(0, 10, 10, 1.0)];
        let data = data(vec![(&[("region", "west")], points()), (&[("zone", "west")], points())]);
        let view = view(&SplitBy::All, CounterMode::Rate, HistogramMode::Count);
        let plot = build_metric_plot(&instrument(InstrumentKind::Gauge), &data, &BTreeMap::new(), &view);
        assert_eq!(plot.series.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["region=west", "zone=west"]);
    }

    #[test]
    fn formats_ucum_units_for_people() {
        assert_eq!(format_unit_value(128_000_000.0, "By"), "128 MB");
        assert_eq!(format_unit_value(0.0342, "s"), "34.2 ms");
        assert_eq!(format_unit_value(12.4, "ms"), "12.4 ms");
        assert_eq!(format_unit_value(42.5, "%"), "42.5%");
        assert_eq!(format_unit_value(1.0, "{request}"), "1 request");
        assert_eq!(format_unit_value(42.0, "{request}"), "42 requests");
        assert_eq!(format_rate_value(3.5, "{request}"), "3.50 requests/s");
        assert_eq!(format_rate_value(2_000.0, "By"), "2.00 KB/s");
        assert_eq!(human_unit_name("{request}"), "Requests");
        assert_eq!(human_unit_name("By"), "Bytes");
    }

    #[test]
    fn groups_and_filters_instruments_by_resource_and_meter() {
        let app = demo::app(crate::backend::Backend::Null);
        let all = group_instruments(&app.aspire.instruments, None, "");
        assert_eq!(all.len(), 4);

        let web = group_instruments(&app.aspire.instruments, Some("webfrontend"), "");
        assert_eq!(web.len(), 1);
        assert_eq!(web[0].meters.len(), 2);

        let searched = group_instruments(&app.aspire.instruments, None, "working_set");
        assert_eq!(searched.len(), 3);
        assert!(searched.iter().all(|g| g.meters.len() == 1 && g.meters[0].instruments.len() == 1));
    }

    #[test]
    fn counter_computes_rate_and_total_and_handles_resets() {
        let base = Timestamp::from_second(1_700_000_000).expect("in range");
        let inst = Instrument {
            id: InstrumentId { resource: "api".into(), meter: "m".into(), name: "hits".into() },
            kind: InstrumentKind::Counter,
            unit: "{request}".into(),
            description: String::new(),
        };
        let pt = |s: i64, v: f64| MetricPoint {
            start: base + SignedDuration::from_secs(s - 10),
            end: base + SignedDuration::from_secs(s),
            value: MetricValue::Number(v),
            reports: 1,
        };
        let data = MetricData {
            id: inst.id.clone(),
            series: vec![MetricSeries { attributes: vec![], points: vec![pt(10, 10.0), pt(20, 30.0), pt(30, 5.0)] }],
        };
        let rate = build_metric_plot(&inst, &data, &BTreeMap::new(), &view(&SplitBy::All, CounterMode::Rate, HistogramMode::Percentiles));
        assert_eq!(rate.series.len(), 1);
        assert!((rate.series[0].values[0] - 1.0).abs() < 1e-4);
        assert!((rate.series[0].values[1] - 2.0).abs() < 1e-4);
        assert!((rate.series[0].values[2] - 0.5).abs() < 1e-4);

        let total = build_metric_plot(&inst, &data, &BTreeMap::new(), &view(&SplitBy::All, CounterMode::Total, HistogramMode::Percentiles));
        assert_eq!(total.series[0].values, [10.0, 30.0, 5.0]);
    }

    #[test]
    fn histogram_splits_filters_and_computes_percentiles_and_counts() {
        let app = demo::app(crate::backend::Backend::Null);
        let hist = app.aspire.instruments.iter().find(|i| i.kind == InstrumentKind::Histogram).expect("histogram");
        let data = demo::metric(hist, 300);

        let facets = extract_facets(&data);
        assert!(facets.iter().any(|f| f.key == "http.route" && f.values.len() == 2));

        // Combined percentiles produces p50, p90, p99 with p50 <= p90 <= p99.
        let combined =
            build_metric_plot(hist, &data, &BTreeMap::new(), &view(&SplitBy::Combined, CounterMode::Rate, HistogramMode::Percentiles));
        assert_eq!(combined.series.len(), 3);
        for i in 0..combined.labels.len() {
            let (a, b, c) = (combined.series[0].values[i], combined.series[1].values[i], combined.series[2].values[i]);
            if a.is_finite() && b.is_finite() && c.is_finite() {
                assert!(a <= b + 1e-5 && b <= c + 1e-5);
            }
        }

        // Filtering to one route yields 1 series in Count view.
        let mut filter = BTreeMap::new();
        filter.insert("http.route".into(), "/products".into());
        let count_plot = build_metric_plot(hist, &data, &filter, &view(&SplitBy::All, CounterMode::Rate, HistogramMode::Count));
        assert_eq!(count_plot.series.len(), 1);
        assert!(count_plot.is_count);
        assert!(!count_plot.rows.is_empty());
    }
}
