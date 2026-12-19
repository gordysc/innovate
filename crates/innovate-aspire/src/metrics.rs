//! Read-only SQLite WAL reader for Aspire dashboard metrics (`~/.aspire/dashboard/runs/<RunId>/dashboard.db`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use innovate_core::aspire::AppHost;
use innovate_core::telemetry::{Instrument, InstrumentId, InstrumentKind, MetricData, MetricPoint, MetricSeries, MetricValue};
use innovate_core::{Event, EventSink};
use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use tokio::sync::watch;

use crate::resources::DashboardInfo;
use crate::tools::home_dir;

/// Dashboard SQLite schema versions tested against this reader: Aspire 13.6 and Aspire 17.
pub const KNOWN_SCHEMA_VERSIONS: &[i64] = &[18, 31];

/// `.NET DateTime.Ticks` value of `1970-01-01T00:00:00Z`.
pub const DOTNET_UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Maximum skew between `aspire-dashboard`'s start time and `run.json`'s `StartedAtUtc` for a run
/// to be treated as the confirmed current run.
const CURRENT_RUN_TOLERANCE_NANOS: u128 = 60 * 1_000_000_000;

/// Result of matching a dashboard run folder under `~/.aspire/dashboard/runs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunMatch {
    /// Active run whose start time matches the current dashboard; safe to cache until restart.
    Confirmed(PathBuf),
    /// Active run matched without a confirmed start time; keep re-checking on subsequent polls.
    Provisional(PathBuf),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct RunMetadata {
    #[serde(default)]
    pub run_id: String,
    #[serde(default)]
    pub started_at_utc: Option<String>,
    #[serde(default)]
    pub ended_at_utc: Option<String>,
    #[serde(default)]
    pub application_name: String,
    #[serde(default)]
    pub database_file_name: Option<String>,
}

/// Converts .NET ticks (100ns since 0001-01-01 UTC) into a [`Timestamp`].
pub fn ticks_to_timestamp(ticks: i64) -> Timestamp {
    let nanos = i128::from(ticks.saturating_sub(DOTNET_UNIX_EPOCH_TICKS)).saturating_mul(100);
    Timestamp::from_nanosecond(nanos).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// Converts a [`Timestamp`] into .NET ticks.
pub fn timestamp_to_ticks(ts: Timestamp) -> i64 {
    let ticks_since_unix = (ts.as_nanosecond() / 100) as i64;
    DOTNET_UNIX_EPOCH_TICKS.saturating_add(ticks_since_unix)
}

/// Default location of Aspire dashboard run folders (`~/.aspire/dashboard/runs`).
pub fn default_runs_dir() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".aspire").join("dashboard").join("runs"))
}

/// Finds the current run's `dashboard.db` under `runs_dir` for the given application name(s) and
/// dashboard start time. Never settles on an ended or older run when `started_at` is known.
pub fn find_run_db(runs_dir: &Path, app_names: &[&str], started_at: Option<Timestamp>) -> Option<RunMatch> {
    let entries = fs::read_dir(runs_dir).ok()?;
    let mut best_confirmed: Option<(u128, String, PathBuf)> = None;
    let mut best_provisional: Option<(i128, String, PathBuf)> = None;

    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let meta_path = dir.join("run.json");
        let Ok(text) = fs::read_to_string(&meta_path) else {
            continue;
        };
        let Ok(meta) = serde_json::from_str::<RunMetadata>(&text) else {
            continue;
        };
        if !app_names.iter().any(|n| !n.is_empty() && meta.application_name.eq_ignore_ascii_case(n)) {
            continue;
        }
        let db_name = meta.database_file_name.as_deref().filter(|s| !s.is_empty()).unwrap_or("dashboard.db");
        let db_path = dir.join(db_name);
        if !db_path.is_file() {
            continue;
        }

        let is_active = meta.ended_at_utc.as_deref().is_none_or(|s| s.trim().is_empty());
        if !is_active {
            continue;
        }
        let run_started = meta.started_at_utc.as_deref().and_then(|s| s.trim().parse::<Timestamp>().ok());

        match (started_at, run_started) {
            (Some(target), Some(actual)) => {
                let dist = target.as_nanosecond().abs_diff(actual.as_nanosecond());
                if dist > CURRENT_RUN_TOLERANCE_NANOS {
                    // Older (or unrelated) run with the same application name; keep waiting for the current run.
                    continue;
                }
                let is_better = best_confirmed
                    .as_ref()
                    .is_none_or(|(best_dist, best_id, _)| dist < *best_dist || (dist == *best_dist && meta.run_id > *best_id));
                if is_better {
                    best_confirmed = Some((dist, meta.run_id, db_path));
                }
            }
            (Some(_), None) | (None, None) => {
                let is_better =
                    best_provisional.as_ref().is_none_or(|(best_ts, best_id, _)| *best_ts == i128::MIN && meta.run_id > *best_id);
                if is_better {
                    best_provisional = Some((i128::MIN, meta.run_id, db_path));
                }
            }
            (None, Some(actual)) => {
                let ts = actual.as_nanosecond();
                let is_better = best_provisional
                    .as_ref()
                    .is_none_or(|(best_ts, best_id, _)| ts > *best_ts || (ts == *best_ts && meta.run_id > *best_id));
                if is_better {
                    best_provisional = Some((ts, meta.run_id, db_path));
                }
            }
        }
    }

    if let Some((_, _, path)) = best_confirmed {
        Some(RunMatch::Confirmed(path))
    } else {
        best_provisional.map(|(_, _, path)| RunMatch::Provisional(path))
    }
}

fn open_readonly(db_path: &Path) -> Result<Connection, rusqlite::Error> {
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(Duration::from_millis(500))?;
    let _ = conn.execute_batch("PRAGMA query_only = ON;");
    Ok(conn)
}

fn read_schema_version(conn: &Connection) -> Option<i64> {
    conn.query_row("SELECT version FROM dashboard_schema LIMIT 1", [], |row| row.get::<_, i64>(0)).ok()
}

/// Reads the schema version and all available metric instruments from `db_path`.
pub fn load_instruments(db_path: &Path) -> Result<Vec<Instrument>, String> {
    let conn = open_readonly(db_path).map_err(|e| format!("Couldn't open metrics database: {e}"))?;
    let version = read_schema_version(&conn);
    match query_instruments(&conn) {
        Ok(instruments) => Ok(instruments),
        Err(err) => Err(schema_error(version, &err)),
    }
}

/// Reads points for one watched instrument over the last `seconds` ending at `now`.
pub fn load_metric_data(db_path: &Path, id: &InstrumentId, seconds: u32, now: Timestamp) -> Result<MetricData, String> {
    let conn = open_readonly(db_path).map_err(|e| format!("Couldn't open metrics database: {e}"))?;
    let version = read_schema_version(&conn);
    match query_metric_data(&conn, id, seconds, now) {
        Ok(data) => Ok(data),
        Err(err) => Err(schema_error(version, &err)),
    }
}

fn schema_error(version: Option<i64>, err: &rusqlite::Error) -> String {
    // SQLite's own words. The error's `Display` would add the whole query.
    let cause = match err {
        rusqlite::Error::SqlInputError { msg, .. } => msg.clone(),
        other => other.to_string(),
    };
    match version {
        Some(v) if KNOWN_SCHEMA_VERSIONS.contains(&v) => format!("Couldn't read this AppHost's metrics: {cause}."),
        version => {
            let version = version.map_or_else(|| "unknown".to_owned(), |v| v.to_string());
            format!(
                "Innovate can't read metrics from this version of Aspire yet. Look for an Innovate update, or open the AppHost's dashboard to see them. (Schema {version}: {cause}.)"
            )
        }
    }
}

/// How a dashboard writes down when a point began and ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PointTimes {
    /// .NET ticks, up to Aspire 13.6.
    Ticks,
    /// Nanoseconds since 1970, from Aspire 17.
    UnixNanos,
}

impl PointTimes {
    /// Asks the table itself, since previews between two releases have schema versions of their own.
    fn of(conn: &Connection) -> Result<Self, rusqlite::Error> {
        let nanos = "SELECT EXISTS (SELECT 1 FROM pragma_table_info('telemetry_metric_points') WHERE name = 'end_time_unix_nano')";
        Ok(if conn.query_row(nanos, [], |row| row.get(0))? { Self::UnixNanos } else { Self::Ticks })
    }

    fn columns(self) -> (&'static str, &'static str) {
        match self {
            Self::Ticks => ("start_time_ticks", "end_time_ticks"),
            Self::UnixNanos => ("start_time_unix_nano", "end_time_unix_nano"),
        }
    }

    fn read(self, stored: i64) -> Timestamp {
        match self {
            Self::Ticks => ticks_to_timestamp(stored),
            Self::UnixNanos => Timestamp::from_nanosecond(i128::from(stored)).unwrap_or(Timestamp::UNIX_EPOCH),
        }
    }

    fn write(self, at: Timestamp) -> i64 {
        match self {
            Self::Ticks => timestamp_to_ticks(at),
            Self::UnixNanos => i64::try_from(at.as_nanosecond()).unwrap_or(i64::MAX),
        }
    }
}

/// The query for one dimension's points since `?2`, oldest first. The last point before that is read
/// too: a counter's first increase inside the window is measured from it.
fn points_query(times: PointTimes, version: Option<i64>) -> String {
    let (start, end) = times.columns();
    // Schema 31 indexes the minute a point ended in, and not the exact time. Going by the minute
    // first keeps each poll quick after hours of points.
    let (before, newest, since) = if version == Some(31) {
        (
            "AND end_time_bucket <= ?2 / 60000000000",
            "end_time_bucket DESC,",
            "AND end_time_bucket >= coalesce((SELECT end_time_bucket FROM telemetry_metric_points
                                               WHERE dimension_id = ?1 AND end_time_bucket <= ?2 / 60000000000 AND end_time_unix_nano < ?2
                                               ORDER BY end_time_bucket DESC LIMIT 1), 0)",
        )
    } else {
        ("", "", "")
    };
    format!(
        "SELECT point_type, {start}, {end},
                integer_value, double_value, histogram_sum, histogram_count,
                bucket_counts, explicit_bounds, repeat_count
         FROM telemetry_metric_points
         WHERE dimension_id = ?1 {since}
           AND ({end} >= ?2
                OR point_id = (SELECT point_id FROM telemetry_metric_points
                               WHERE dimension_id = ?1 {before} AND {end} < ?2
                               ORDER BY {newest} {end} DESC, point_id DESC LIMIT 1))
         ORDER BY {start} ASC, {end} ASC, point_id ASC"
    )
}

/// OpenTelemetry's "delta" temporality, where each point holds only what was added since the last.
const DELTA: i64 = 1;

/// Adds up points that each hold only what's new, since the rest of the app expects running totals.
/// Totals start from the first point read.
fn accumulate(points: &mut Vec<MetricPoint>) {
    // A point sent again replaces the one before it, and points can arrive out of order.
    points.sort_by_key(|p| p.end);
    points.reverse();
    points.dedup_by_key(|p| p.end);
    points.reverse();

    let mut total: Option<MetricValue> = None;
    for point in points {
        point.start = point.start.min(point.end);
        let sum = match (total.take(), &point.value) {
            (Some(MetricValue::Number(total)), MetricValue::Number(new)) => MetricValue::Number(total + new * f64::from(point.reports)),
            (
                Some(MetricValue::Histogram { sum, count, counts, bounds }),
                MetricValue::Histogram { sum: new_sum, count: new_count, counts: new_counts, bounds: new_bounds },
            ) if bounds == *new_bounds && counts.len() == new_counts.len() => MetricValue::Histogram {
                sum: sum + new_sum,
                count: count.saturating_add(*new_count),
                counts: counts.iter().zip(new_counts).map(|(a, b)| a.saturating_add(*b)).collect(),
                bounds,
            },
            (_, first) => first.clone(),
        };
        point.reports = 1;
        point.value = sum.clone();
        total = Some(sum);
    }
}

fn map_instrument_kind(instrument_type: i64, is_monotonic: i64) -> InstrumentKind {
    match instrument_type {
        1 => InstrumentKind::Gauge,
        2 if is_monotonic != 0 => InstrumentKind::Counter,
        2 => InstrumentKind::UpDownCounter,
        3 => InstrumentKind::Histogram,
        _ => InstrumentKind::Gauge,
    }
}

fn query_instruments(conn: &Connection) -> Result<Vec<Instrument>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT r.resource_name, s.scope_name, i.instrument_name,
                i.instrument_type, i.is_monotonic, i.unit, i.description
         FROM telemetry_metric_instruments i
         JOIN telemetry_resources r ON r.resource_id = i.resource_id
         JOIN telemetry_scopes s ON s.scope_id = i.scope_id
         ORDER BY r.resource_name, s.scope_name, i.instrument_name",
    )?;
    let rows = stmt.query_map([], |row| {
        let resource: String = row.get(0)?;
        let meter: String = row.get(1)?;
        let name: String = row.get(2)?;
        let instrument_type: i64 = row.get(3)?;
        let is_monotonic: i64 = row.get(4)?;
        let unit: String = row.get(5)?;
        let description: String = row.get(6)?;
        Ok(Instrument {
            id: InstrumentId { resource, meter, name },
            kind: map_instrument_kind(instrument_type, is_monotonic),
            unit,
            description,
        })
    })?;

    let mut by_id: BTreeMap<InstrumentId, Instrument> = BTreeMap::new();
    for row in rows {
        let inst = row?;
        by_id.entry(inst.id.clone()).or_insert(inst);
    }
    Ok(by_id.into_values().collect())
}

fn query_metric_data(conn: &Connection, id: &InstrumentId, seconds: u32, now: Timestamp) -> Result<MetricData, rusqlite::Error> {
    let times = PointTimes::of(conn)?;
    let mut inst_stmt = conn.prepare(
        "SELECT i.instrument_id, r.instance_id, i.aggregation_temporality
         FROM telemetry_metric_instruments i
         JOIN telemetry_resources r ON r.resource_id = i.resource_id
         JOIN telemetry_scopes s ON s.scope_id = i.scope_id
         WHERE r.resource_name = ?1 AND s.scope_name = ?2 AND i.instrument_name = ?3
         ORDER BY i.instrument_id",
    )?;
    let instruments: Vec<(i64, Option<String>, i64)> = inst_stmt
        .query_map((&id.resource, &id.meter, &id.name), |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?;

    if instruments.is_empty() {
        return Ok(MetricData { id: id.clone(), series: Vec::new() });
    }

    let multiple_instances = instruments.len() > 1;
    let cutoff = times.write(now - SignedDuration::from_secs(i64::from(seconds.max(1))));

    let mut dim_stmt =
        conn.prepare("SELECT dimension_id FROM telemetry_metric_dimensions WHERE instrument_id = ?1 ORDER BY dimension_id")?;
    let mut attr_stmt = conn.prepare(
        "SELECT attribute_key, attribute_value
         FROM telemetry_metric_dimension_attributes
         WHERE dimension_id = ?1
         ORDER BY ordinal",
    )?;
    let mut point_stmt = conn.prepare(&points_query(times, read_schema_version(conn)))?;

    let mut series_map: BTreeMap<Vec<(String, String)>, Vec<MetricPoint>> = BTreeMap::new();

    for (instrument_id, instance_id, temporality) in instruments {
        let dim_ids: Vec<i64> = dim_stmt.query_map([instrument_id], |row| row.get(0))?.collect::<Result<_, _>>()?;
        for dim_id in dim_ids {
            let mut attrs: Vec<(String, String)> =
                attr_stmt.query_map([dim_id], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<Result<_, _>>()?;
            if multiple_instances
                && let Some(inst) = instance_id.as_deref().filter(|s| !s.is_empty())
                && !attrs.iter().any(|(k, _)| k == "service.instance.id")
            {
                attrs.push(("service.instance.id".into(), inst.to_owned()));
            }

            let mut points: Vec<MetricPoint> = point_stmt
                .query_map((dim_id, cutoff), |row| {
                    let point_type: i64 = row.get(0)?;
                    let start: i64 = row.get(1)?;
                    let end: i64 = row.get(2)?;
                    let int_val: Option<i64> = row.get(3)?;
                    let dbl_val: Option<f64> = row.get(4)?;
                    let hist_sum: Option<f64> = row.get(5)?;
                    let hist_count: Option<i64> = row.get(6)?;
                    let bucket_counts: Option<Vec<u8>> = row.get(7)?;
                    let explicit_bounds: Option<Vec<u8>> = row.get(8)?;
                    let repeats: i64 = row.get(9)?;

                    let value = match point_type {
                        1 => MetricValue::Number(int_val.unwrap_or(0) as f64),
                        2 => MetricValue::Number(dbl_val.unwrap_or(0.0)),
                        3 => MetricValue::Histogram {
                            sum: hist_sum.unwrap_or(0.0),
                            count: hist_count.unwrap_or(0).max(0) as u64,
                            counts: decode_le_u64s(bucket_counts.as_deref().unwrap_or(&[])),
                            bounds: decode_le_f64s(explicit_bounds.as_deref().unwrap_or(&[])),
                        },
                        _ => MetricValue::Number(dbl_val.or_else(|| int_val.map(|v| v as f64)).unwrap_or(0.0)),
                    };

                    Ok(MetricPoint {
                        start: times.read(start),
                        end: times.read(end),
                        reports: u32::try_from(repeats).unwrap_or(1).max(1),
                        value,
                    })
                })?
                .collect::<Result<_, _>>()?;
            if temporality == DELTA {
                accumulate(&mut points);
            }

            if !points.is_empty() {
                series_map.entry(attrs).or_default().extend(points);
            }
        }
    }

    let series = series_map
        .into_iter()
        .map(|(attributes, mut points)| {
            points.sort_by_key(|p| (p.start, p.end));
            MetricSeries { attributes, points }
        })
        .collect();

    Ok(MetricData { id: id.clone(), series })
}

/// Decodes a little-endian `u64` BLOB (`bucket_counts`).
pub fn decode_le_u64s(bytes: &[u8]) -> Vec<u64> {
    bytes.as_chunks::<8>().0.iter().copied().map(u64::from_le_bytes).collect()
}

/// Decodes a little-endian `f64` BLOB (`explicit_bounds`).
pub fn decode_le_f64s(bytes: &[u8]) -> Vec<f64> {
    bytes.as_chunks::<8>().0.iter().copied().map(f64::from_le_bytes).collect()
}

/// Polls the matched `dashboard.db` roughly once per second, emitting `Event::Instruments` when
/// the instrument list changes and `Event::Metric` only for the watched instrument.
pub async fn watch_metrics(
    path: String,
    mut dashboard_rx: watch::Receiver<Option<DashboardInfo>>,
    mut metric_rx: watch::Receiver<Option<(InstrumentId, u32)>>,
    events: EventSink,
    runs_dir: Option<PathBuf>,
) {
    let Some(runs_dir) = runs_dir.or_else(default_runs_dir) else {
        events(Event::MetricsUnavailable { path, reason: "Couldn't locate home directory for dashboard metrics.".into() });
        return;
    };

    let host_name = AppHost { path: path.clone(), ..AppHost::default() }.name().to_owned();
    let mut last_instruments: Option<Vec<Instrument>> = None;
    let mut last_error: Option<String> = None;
    let mut confirmed_db: Option<PathBuf> = None;
    let mut active_db: Option<PathBuf> = None;
    let mut ticker = tokio::time::interval(POLL_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            _ = ticker.tick() => {}
            res = dashboard_rx.changed() => {
                if res.is_err() {
                    return;
                }
                // Force re-discovery of the SQLite file when the dashboard restarts.
                confirmed_db = None;
                active_db = None;
                last_instruments = None;
            }
            res = metric_rx.changed() => {
                if res.is_err() {
                    return;
                }
            }
        }

        let dashboard = dashboard_rx.borrow().clone();
        let watched = metric_rx.borrow().clone();

        let runs_dir_clone = runs_dir.clone();
        let host_name_clone = host_name.clone();
        let db_path = match &confirmed_db {
            Some(p) if p.is_file() => Some(p.clone()),
            _ => {
                confirmed_db = None;
                let app_name = dashboard.as_ref().and_then(|d| d.app_name.clone());
                let started_at = dashboard.as_ref().and_then(|d| d.started_at);
                let found = tokio::task::spawn_blocking(move || {
                    let mut names: Vec<&str> = Vec::new();
                    if let Some(name) = app_name.as_deref() {
                        names.push(name);
                    }
                    names.push(host_name_clone.as_str());
                    find_run_db(&runs_dir_clone, &names, started_at)
                })
                .await
                .ok()
                .flatten();

                match found {
                    Some(RunMatch::Confirmed(p)) => {
                        confirmed_db = Some(p.clone());
                        Some(p)
                    }
                    Some(RunMatch::Provisional(p)) => Some(p),
                    None => None,
                }
            }
        };

        let Some(db_path) = db_path else {
            continue;
        };
        if active_db.as_ref() != Some(&db_path) {
            active_db = Some(db_path.clone());
            last_instruments = None;
            last_error = None;
        }

        let db_for_read = db_path.clone();
        let watched_clone = watched.clone();
        let poll_result = tokio::task::spawn_blocking(move || {
            let instruments = load_instruments(&db_for_read)?;
            let metric = match watched_clone {
                Some((id, seconds)) => Some(load_metric_data(&db_for_read, &id, seconds, Timestamp::now())?),
                None => None,
            };
            Ok::<_, String>((instruments, metric))
        })
        .await;

        match poll_result {
            Ok(Ok((instruments, metric))) => {
                last_error = None;
                if last_instruments.as_ref() != Some(&instruments) {
                    last_instruments = Some(instruments.clone());
                    events(Event::Instruments { path: path.clone(), instruments });
                }
                if let Some(data) = metric {
                    events(Event::Metric { path: path.clone(), data });
                }
            }
            Ok(Err(reason)) => {
                if last_error.as_deref() != Some(reason.as_str()) {
                    last_error = Some(reason.clone());
                    events(Event::MetricsUnavailable { path: path.clone(), reason });
                }
            }
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICKS_PER_SECOND: i64 = 10_000_000;

    /// The points table as Aspire 17 makes it, with its index.
    const POINTS_31: &str = "DROP TABLE telemetry_metric_points;
        CREATE TABLE telemetry_metric_points (
            point_id INTEGER PRIMARY KEY AUTOINCREMENT,
            dimension_id INTEGER NOT NULL,
            point_type INTEGER NOT NULL,
            start_time_unix_nano INTEGER NOT NULL,
            end_time_unix_nano INTEGER NOT NULL,
            end_time_bucket INTEGER NOT NULL,
            repeat_count INTEGER NOT NULL,
            integer_value INTEGER NULL,
            double_value REAL NULL,
            histogram_sum REAL NULL,
            histogram_count INTEGER NULL,
            histogram_aggregation_start_unix_nano INTEGER NULL,
            histogram_aggregation_id INTEGER NULL,
            bucket_counts BLOB NULL,
            explicit_bounds BLOB NULL,
            flags INTEGER NOT NULL
        ) STRICT;
        CREATE INDEX ix_telemetry_metric_points_time
            ON telemetry_metric_points(dimension_id, end_time_bucket, start_time_unix_nano, point_id);";

    /// One counter called `requests`, with `(start, end, value, repeats)` points in seconds before `now`.
    fn requests(
        schema_version: i64,
        temporality: i64,
        now: Timestamp,
        points: &[(i64, i64, i64, i64)],
    ) -> Vec<(i64, i64, MetricValue, u32)> {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("dashboard.db");
        let conn = create_test_db(&db, schema_version);
        conn.execute_batch(&format!(
            "{POINTS_31}
             INSERT INTO telemetry_resources (resource_name, instance_id) VALUES ('api', 'i1');
             INSERT INTO telemetry_scopes (scope_name, scope_version) VALUES ('App', '');
             INSERT INTO telemetry_metric_instruments (resource_id, scope_id, instrument_name, description, unit, instrument_type, aggregation_temporality, is_monotonic)
                 VALUES (1, 1, 'requests', '', '', 2, {temporality}, 1);
             INSERT INTO telemetry_metric_dimensions (instrument_id, attribute_hash) VALUES (1, 1);"
        ))
        .expect("schema 31");
        let nanos = |ago: i64| i64::try_from((now - SignedDuration::from_secs(ago)).as_nanosecond()).expect("in range");
        for &(start, end, value, repeats) in points {
            conn.execute(
                "INSERT INTO telemetry_metric_points (dimension_id, point_type, start_time_unix_nano, end_time_unix_nano, end_time_bucket, repeat_count, integer_value, flags)
                 VALUES (1, 1, ?1, ?2, ?2 / 60000000000, ?3, ?4, 0)",
                (nanos(start), nanos(end), repeats, value),
            )
            .expect("point");
        }
        let id = InstrumentId { resource: "api".into(), meter: "App".into(), name: "requests".into() };
        let data = load_metric_data(&db, &id, 60, now).expect("metric");
        let ago = |at: Timestamp| now.duration_since(at).as_secs();
        data.series.into_iter().flat_map(|s| s.points).map(|p| (ago(p.start), ago(p.end), p.value, p.reports)).collect()
    }

    #[test]
    fn reads_points_from_aspire_17() {
        let now = Timestamp::from_second(1_800_000_030).expect("ts");
        let points = [(900, 600, 4, 1), (600, 300, 5, 2), (300, 40, 12, 3), (40, 10, 20, 1)];
        let in_window =
            [(600, 300, MetricValue::Number(5.0), 2), (300, 40, MetricValue::Number(12.0), 3), (40, 10, MetricValue::Number(20.0), 1)];
        assert_eq!(requests(31, 2, now, &points), in_window);
        // A preview with the same columns and another version works too.
        assert_eq!(requests(29, 2, now, &points), in_window);
        // Nothing before the window, then nothing in it.
        assert_eq!(requests(31, 2, now, &points[3..]), in_window[2..]);
        assert_eq!(requests(31, 2, now, &points[..2]), in_window[..1]);
    }

    #[test]
    fn adds_up_points_that_hold_only_what_is_new() {
        let now = Timestamp::from_second(1_800_000_030).expect("ts");
        // The second one was sent again, after the third.
        let points = [(100, 90, 3, 1), (90, 50, 2, 1), (50, 40, 4, 1), (40, 50, 2, 1)];
        let totals: Vec<_> = requests(31, DELTA, now, &points).into_iter().map(|(_, end, value, _)| (end, value)).collect();
        assert_eq!(totals, [(90, MetricValue::Number(3.0)), (50, MetricValue::Number(5.0)), (40, MetricValue::Number(9.0))]);
    }

    fn create_test_db(path: &Path, schema_version: i64) -> Connection {
        let conn = Connection::open(path).expect("open");
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE dashboard_schema (version INTEGER NOT NULL) STRICT;
             CREATE TABLE telemetry_resources (
                 resource_id INTEGER PRIMARY KEY AUTOINCREMENT,
                 resource_name TEXT NOT NULL,
                 instance_id TEXT NULL
             ) STRICT;
             CREATE TABLE telemetry_scopes (
                 scope_id INTEGER PRIMARY KEY AUTOINCREMENT,
                 scope_name TEXT NOT NULL UNIQUE,
                 scope_version TEXT NOT NULL
             ) STRICT;
             CREATE TABLE telemetry_metric_instruments (
                 instrument_id INTEGER PRIMARY KEY AUTOINCREMENT,
                 resource_id INTEGER NOT NULL,
                 scope_id INTEGER NOT NULL,
                 instrument_name TEXT NOT NULL,
                 description TEXT NOT NULL,
                 unit TEXT NOT NULL,
                 instrument_type INTEGER NOT NULL,
                 aggregation_temporality INTEGER NOT NULL,
                 is_monotonic INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE telemetry_metric_dimensions (
                 dimension_id INTEGER PRIMARY KEY AUTOINCREMENT,
                 instrument_id INTEGER NOT NULL,
                 attribute_hash INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE telemetry_metric_dimension_attributes (
                 dimension_id INTEGER NOT NULL,
                 ordinal INTEGER NOT NULL,
                 attribute_key TEXT NOT NULL,
                 attribute_value TEXT NOT NULL
             ) STRICT;
             CREATE TABLE telemetry_metric_points (
                 point_id INTEGER PRIMARY KEY AUTOINCREMENT,
                 dimension_id INTEGER NOT NULL,
                 point_type INTEGER NOT NULL,
                 start_time_ticks INTEGER NOT NULL,
                 end_time_ticks INTEGER NOT NULL,
                 repeat_count INTEGER NOT NULL,
                 integer_value INTEGER NULL,
                 double_value REAL NULL,
                 histogram_sum REAL NULL,
                 histogram_count INTEGER NULL,
                 bucket_counts BLOB NULL,
                 explicit_bounds BLOB NULL,
                 flags INTEGER NOT NULL
             ) STRICT;",
        )
        .expect("schema");
        conn.execute("INSERT INTO dashboard_schema (version) VALUES (?1)", [schema_version]).expect("ver");
        conn
    }

    #[test]
    fn converts_dotnet_ticks_roundtrip() {
        let ts = ticks_to_timestamp(639_332_957_741_595_752);
        assert_eq!(ts.as_nanosecond(), 1_797_698_974_159_575_200);
        assert_eq!(timestamp_to_ticks(ts), 639_332_957_741_595_752);
    }

    #[test]
    fn reads_instruments_numbers_and_histogram_blobs_readonly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("dashboard.db");
        let conn = create_test_db(&db_path, 18);

        conn.execute("INSERT INTO telemetry_resources (resource_name, instance_id) VALUES ('apiservice', 'abc')", []).expect("res");
        conn.execute("INSERT INTO telemetry_scopes (scope_name, scope_version) VALUES ('System.Runtime', '')", []).expect("scope1");
        conn.execute("INSERT INTO telemetry_scopes (scope_name, scope_version) VALUES ('Kestrel', '')", []).expect("scope2");

        // Gauge (type 1), Counter (type 2 monotonic), UpDownCounter (type 2 non-monotonic), Histogram (type 3)
        conn.execute(
            "INSERT INTO telemetry_metric_instruments (resource_id, scope_id, instrument_name, description, unit, instrument_type, aggregation_temporality, is_monotonic)
             VALUES (1, 1, 'cpu.load', 'CPU load', '1', 1, 2, 0),
                    (1, 1, 'gc.collections', 'GC count', '{collection}', 2, 2, 1),
                    (1, 2, 'active.connections', 'Active', '{connection}', 2, 2, 0),
                    (1, 2, 'request.duration', 'Latency', 's', 3, 2, 0)",
            [],
        )
        .expect("inst");

        let now = Timestamp::from_second(1_800_000_000).expect("ts");
        let t_old = timestamp_to_ticks(now) - 600 * TICKS_PER_SECOND;
        let t_recent = timestamp_to_ticks(now) - 10 * TICKS_PER_SECOND;

        // Dimensions for gc.collections (2), active.connections (3), request.duration (4)
        conn.execute("INSERT INTO telemetry_metric_dimensions (instrument_id, attribute_hash) VALUES (2, 1), (3, 2), (4, 3)", [])
            .expect("dims");
        conn.execute("INSERT INTO telemetry_metric_dimension_attributes VALUES (1, 0, 'gen', 'gen2')", []).expect("attr1");
        conn.execute("INSERT INTO telemetry_metric_dimension_attributes VALUES (3, 0, 'route', '/weather')", []).expect("attr3");

        // Int points: two before the window, one inside it that was reported three times.
        conn.execute(
            "INSERT INTO telemetry_metric_points (dimension_id, point_type, start_time_ticks, end_time_ticks, repeat_count, integer_value, flags)
             VALUES (1, 1, ?1, ?1, 1, 4, 0), (1, 1, ?2, ?2, 1, 5, 0), (1, 1, ?3, ?3, 3, 12, 0)",
            (t_old - TICKS_PER_SECOND, t_old, t_recent),
        )
        .expect("int points");

        // Double point
        conn.execute(
            "INSERT INTO telemetry_metric_points (dimension_id, point_type, start_time_ticks, end_time_ticks, repeat_count, double_value, flags)
             VALUES (2, 2, ?1, ?1, 1, 4.5, 0)",
            [t_recent],
        )
        .expect("dbl point");

        // Histogram point with little-endian u64 counts and f64 bounds
        let counts_blob: Vec<u8> = [0_u64, 2, 1].into_iter().flat_map(u64::to_le_bytes).collect();
        let bounds_blob: Vec<u8> = [0.05_f64, 0.25].into_iter().flat_map(f64::to_le_bytes).collect();
        conn.execute(
            "INSERT INTO telemetry_metric_points (dimension_id, point_type, start_time_ticks, end_time_ticks, repeat_count, histogram_sum, histogram_count, bucket_counts, explicit_bounds, flags)
             VALUES (3, 3, ?1, ?1, 1, 0.42, 3, ?2, ?3, 0)",
            (t_recent, counts_blob, bounds_blob),
        )
        .expect("hist point");

        let instruments = load_instruments(&db_path).expect("instruments");
        assert_eq!(instruments.len(), 4);
        let kind_of = |name: &str| instruments.iter().find(|i| i.id.name == name).expect("inst").kind;
        assert_eq!(kind_of("cpu.load"), InstrumentKind::Gauge);
        assert_eq!(kind_of("gc.collections"), InstrumentKind::Counter);
        assert_eq!(kind_of("active.connections"), InstrumentKind::UpDownCounter);
        assert_eq!(kind_of("request.duration"), InstrumentKind::Histogram);

        // A 60 second window holds the recent point, after the one before the window as its baseline.
        let gc = load_metric_data(
            &db_path,
            &InstrumentId { resource: "apiservice".into(), meter: "System.Runtime".into(), name: "gc.collections".into() },
            60,
            now,
        )
        .expect("gc");
        assert_eq!(gc.series.len(), 1);
        assert_eq!(gc.series[0].attributes, vec![("gen".into(), "gen2".into())]);
        let points: Vec<_> = gc.series[0].points.iter().map(|p| (p.value.clone(), p.reports)).collect();
        assert_eq!(points, [(MetricValue::Number(5.0), 1), (MetricValue::Number(12.0), 3)]);

        let hist = load_metric_data(
            &db_path,
            &InstrumentId { resource: "apiservice".into(), meter: "Kestrel".into(), name: "request.duration".into() },
            60,
            now,
        )
        .expect("hist");
        assert_eq!(hist.series.len(), 1);
        assert_eq!(
            hist.series[0].points[0].value,
            MetricValue::Histogram { sum: 0.42, count: 3, counts: vec![0, 2, 1], bounds: vec![0.05, 0.25] }
        );
    }

    #[test]
    fn unknown_schema_version_tries_anyway_and_reports_clear_fallback_on_incompatible_tables() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Compatible future schema version still works!
        let compat = dir.path().join("compat.db");
        let _c1 = create_test_db(&compat, 99);
        assert!(load_instruments(&compat).is_ok());

        // Incompatible future schema version produces a clear error naming the version.
        let broken = dir.path().join("broken.db");
        let c2 = Connection::open(&broken).expect("open");
        c2.execute_batch("CREATE TABLE dashboard_schema (version INTEGER NOT NULL) STRICT; INSERT INTO dashboard_schema VALUES (99);")
            .expect("init");
        let err = load_instruments(&broken).expect_err("should fail");
        assert!(err.contains("Schema 99: no such table"), "{err}");
        assert!(!err.contains("SELECT"), "the query is no use to anyone reading this: {err}");
    }

    #[test]
    fn matches_run_by_application_name_and_closest_start_time() {
        let runs = tempfile::tempdir().expect("tempdir");
        let write_run = |id: &str, app: &str, started: &str, ended: Option<&str>| {
            let d = runs.path().join(id);
            fs::create_dir_all(&d).expect("mkdir");
            fs::write(d.join("dashboard.db"), b"").expect("db");
            let ended_json = match ended {
                Some(e) => format!("\"{e}\""),
                None => "null".into(),
            };
            fs::write(
                d.join("run.json"),
                format!(
                    r#"{{"SchemaVersion":18,"RunId":"{id}","StartedAtUtc":"{started}","EndedAtUtc":{ended_json},"ApplicationName":"{app}","DatabaseFileName":"dashboard.db"}}"#
                ),
            )
            .expect("json");
        };

        write_run("run1", "Shop", "2026-12-19T15:00:00Z", Some("2026-12-19T15:30:00Z"));
        write_run("run2", "Shop", "2026-12-19T16:49:32Z", None);
        write_run("run3", "Other", "2026-12-19T16:49:33Z", None);

        let target = "2026-12-19T16:49:33Z".parse::<Timestamp>().expect("ts");
        let matched = find_run_db(runs.path(), &["Shop"], Some(target)).expect("found");
        let RunMatch::Confirmed(matched_path) = matched else {
            panic!("expected Confirmed match, got {matched:?}");
        };
        assert!(matched_path.starts_with(runs.path().join("run2")), "{matched_path:?}");

        // When only an older run exists for the current dashboard start time, do not settle on it.
        let later = "2026-12-19T18:00:00Z".parse::<Timestamp>().expect("ts");
        assert_eq!(find_run_db(runs.path(), &["Shop"], Some(later)), None);
    }

    #[tokio::test]
    async fn watch_metrics_keeps_looking_until_current_run_db_appears() {
        use std::sync::{Arc, Mutex};

        let runs = tempfile::tempdir().expect("tempdir");

        // Pre-existing older active run with the same application name (different instrument).
        let old_dir = runs.path().join("20261219T140000Z");
        fs::create_dir_all(&old_dir).expect("mkdir");
        fs::write(
            old_dir.join("run.json"),
            r#"{"SchemaVersion":18,"RunId":"20261219T140000Z","StartedAtUtc":"2026-12-19T14:00:00Z","EndedAtUtc":null,"ApplicationName":"Shop","DatabaseFileName":"dashboard.db"}"#,
        )
        .expect("old run.json");
        let old_conn = create_test_db(&old_dir.join("dashboard.db"), 18);
        old_conn.execute("INSERT INTO telemetry_resources (resource_name, instance_id) VALUES ('api', 'old')", []).expect("res");
        old_conn.execute("INSERT INTO telemetry_scopes (scope_name, scope_version) VALUES ('App', '')", []).expect("scope");
        old_conn
            .execute(
                "INSERT INTO telemetry_metric_instruments (resource_id, scope_id, instrument_name, description, unit, instrument_type, aggregation_temporality, is_monotonic)
                 VALUES (1, 1, 'old.metric', 'Old', '1', 1, 2, 0)",
                [],
            )
            .expect("old inst");
        drop(old_conn);

        let collected: Arc<Mutex<Vec<Event>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_ref = collected.clone();
        let sink: EventSink = Arc::new(move |ev| {
            sink_ref.lock().expect("lock").push(ev);
        });

        let current_start = "2026-12-19T16:49:33Z".parse::<Timestamp>().expect("ts");
        let (_dash_tx, dash_rx) = watch::channel(Some(DashboardInfo {
            base_url: "https://localhost:17143".into(),
            api_key: None,
            app_name: Some("Shop".into()),
            started_at: Some(current_start),
            resource_name: "aspire-dashboard-new".into(),
        }));
        let (_metric_tx, metric_rx) = watch::channel(None);

        let task = tokio::spawn(watch_metrics(
            "/src/Shop/Shop.AppHost/Shop.AppHost.csproj".into(),
            dash_rx,
            metric_rx,
            sink,
            Some(runs.path().to_path_buf()),
        ));

        // Give the initial poll a moment; it must NOT settle on `old.metric`.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            !collected.lock().expect("lock").iter().any(|e| matches!(e, Event::Instruments { .. })),
            "must not emit instruments from an older run"
        );

        // Now create the current run's database on disk; the next poll must pick it up.
        let new_dir = runs.path().join("20261219T164932Z");
        fs::create_dir_all(&new_dir).expect("mkdir");
        fs::write(
            new_dir.join("run.json"),
            r#"{"SchemaVersion":18,"RunId":"20261219T164932Z","StartedAtUtc":"2026-12-19T16:49:32Z","EndedAtUtc":null,"ApplicationName":"Shop","DatabaseFileName":"dashboard.db"}"#,
        )
        .expect("new run.json");
        let new_conn = create_test_db(&new_dir.join("dashboard.db"), 18);
        new_conn.execute("INSERT INTO telemetry_resources (resource_name, instance_id) VALUES ('api', 'new')", []).expect("res");
        new_conn.execute("INSERT INTO telemetry_scopes (scope_name, scope_version) VALUES ('App', '')", []).expect("scope");
        new_conn
            .execute(
                "INSERT INTO telemetry_metric_instruments (resource_id, scope_id, instrument_name, description, unit, instrument_type, aggregation_temporality, is_monotonic)
                 VALUES (1, 1, 'current.metric', 'Current', '1', 1, 2, 0)",
                [],
            )
            .expect("new inst");
        drop(new_conn);

        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        loop {
            let found = collected.lock().expect("lock").iter().any(|e| {
                matches!(e, Event::Instruments { instruments, .. } if instruments.len() == 1 && instruments[0].id.name == "current.metric")
            });
            if found {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "timed out waiting for current run's instruments");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        task.abort();
    }

    #[tokio::test]
    async fn watch_metrics_polls_points_only_for_watched_instrument() {
        use std::sync::{Arc, Mutex};

        let runs = tempfile::tempdir().expect("tempdir");
        let run_dir = runs.path().join("20261219T164932Z");
        fs::create_dir_all(&run_dir).expect("mkdir");
        fs::write(
            run_dir.join("run.json"),
            r#"{"SchemaVersion":18,"RunId":"20261219T164932Z","StartedAtUtc":"2026-12-19T16:49:32Z","EndedAtUtc":null,"ApplicationName":"Shop","DatabaseFileName":"dashboard.db"}"#,
        )
        .expect("run.json");
        let db_path = run_dir.join("dashboard.db");
        let conn = create_test_db(&db_path, 18);
        conn.execute("INSERT INTO telemetry_resources (resource_name, instance_id) VALUES ('api', 'i1')", []).expect("res");
        conn.execute("INSERT INTO telemetry_scopes (scope_name, scope_version) VALUES ('App', '')", []).expect("scope");
        conn.execute(
            "INSERT INTO telemetry_metric_instruments (resource_id, scope_id, instrument_name, description, unit, instrument_type, aggregation_temporality, is_monotonic)
             VALUES (1, 1, 'requests', 'Requests', '{req}', 2, 2, 1)",
            [],
        )
        .expect("inst");
        conn.execute("INSERT INTO telemetry_metric_dimensions (instrument_id, attribute_hash) VALUES (1, 1)", []).expect("dim");
        let now_ticks = timestamp_to_ticks(Timestamp::now());
        conn.execute(
            "INSERT INTO telemetry_metric_points (dimension_id, point_type, start_time_ticks, end_time_ticks, repeat_count, integer_value, flags)
             VALUES (1, 1, ?1, ?1, 1, 9, 0)",
            [now_ticks],
        )
        .expect("pt");
        drop(conn);

        let collected: Arc<Mutex<Vec<Event>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_ref = collected.clone();
        let sink: EventSink = Arc::new(move |ev| {
            sink_ref.lock().expect("lock").push(ev);
        });

        let (_dash_tx, dash_rx) = watch::channel(Some(DashboardInfo {
            base_url: "https://localhost:17143".into(),
            api_key: None,
            app_name: Some("Shop".into()),
            started_at: None,
            resource_name: "aspire-dashboard-1".into(),
        }));
        let (metric_tx, metric_rx) = watch::channel(None);

        let task = tokio::spawn(watch_metrics(
            "/src/Shop/Shop.AppHost/Shop.AppHost.csproj".into(),
            dash_rx,
            metric_rx,
            sink,
            Some(runs.path().to_path_buf()),
        ));

        // Wait for instruments list, verify NO Metric event is emitted while unwatched.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let has_instruments = collected
                .lock()
                .expect("lock")
                .iter()
                .any(|e| matches!(e, Event::Instruments { instruments, .. } if instruments.len() == 1));
            if has_instruments {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "timed out waiting for instruments");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            !collected.lock().expect("lock").iter().any(|e| matches!(e, Event::Metric { .. })),
            "must not poll metric points before an instrument is watched"
        );

        // Now watch the instrument; metric points should arrive immediately.
        let id = InstrumentId { resource: "api".into(), meter: "App".into(), name: "requests".into() };
        metric_tx.send(Some((id.clone(), 300))).expect("send");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let has_metric = collected
                .lock()
                .expect("lock")
                .iter()
                .any(|e| matches!(e, Event::Metric { data, .. } if data.id == id && !data.series.is_empty()));
            if has_metric {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "timed out waiting for watched metric");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        task.abort();
    }
}
