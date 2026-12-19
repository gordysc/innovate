//! Live stats and log streams for Docker containers.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bollard::Docker;
use bollard::container::LogOutput;
use bollard::models::{ContainerCpuStats, ContainerStatsResponse};
use bollard::query_parameters::{LogsOptionsBuilder, StatsOptionsBuilder};
use futures_util::StreamExt;
use innovate_core::docker::StatsSample;
use innovate_core::{Event, EventSink, LogLine, LogSource};
use jiff::Timestamp;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::{Interval, MissedTickBehavior, interval};

use crate::lists::parse_timestamp;

const STATS_FLUSH_INTERVAL: Duration = Duration::from_secs(1);
const LOG_FLUSH_INTERVAL: Duration = Duration::from_millis(100);
const LOG_TAIL_LINES: &str = "2000";
const MAX_LINE_BYTES: usize = 256 * 1024;

// ---------------------------------------------------------------------------
// Stats streaming
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct PrevTotals {
    at: Timestamp,
    net_rx: u64,
    net_tx: u64,
    block_read: u64,
    block_write: u64,
    cpu_total: u64,
    system_cpu: u64,
}

/// Stateful per-container calculator turning raw Docker stats frames into [`StatsSample`]s.
#[derive(Clone, Debug, Default)]
pub struct StatsCalculator {
    prev: Option<PrevTotals>,
}

impl StatsCalculator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, frame: &ContainerStatsResponse) -> StatsSample {
        let at = frame.read.as_deref().and_then(parse_timestamp).unwrap_or_else(Timestamp::now);

        let cpu_percent = compute_cpu_percent(frame, self.prev.as_ref());
        let (memory, memory_limit) = compute_memory(frame);
        let (net_rx, net_tx) = sum_network_bytes(frame);
        let (block_read, block_write) = sum_block_bytes(frame);
        let pids = frame.pids_stats.as_ref().and_then(|p| p.current).unwrap_or(0);

        let (net_rx_rate, net_tx_rate, block_read_rate, block_write_rate) = match self.prev {
            Some(prev) => {
                let dt = at.duration_since(prev.at).as_secs_f64();
                if dt > 0.0 {
                    (
                        net_rx.saturating_sub(prev.net_rx) as f64 / dt,
                        net_tx.saturating_sub(prev.net_tx) as f64 / dt,
                        block_read.saturating_sub(prev.block_read) as f64 / dt,
                        block_write.saturating_sub(prev.block_write) as f64 / dt,
                    )
                } else {
                    (0.0, 0.0, 0.0, 0.0)
                }
            }
            None => (0.0, 0.0, 0.0, 0.0),
        };

        let cpu_total = frame.cpu_stats.as_ref().and_then(|c| c.cpu_usage.as_ref()).and_then(|u| u.total_usage).unwrap_or(0);
        let system_cpu = frame.cpu_stats.as_ref().and_then(|c| c.system_cpu_usage).unwrap_or(0);

        self.prev = Some(PrevTotals { at, net_rx, net_tx, block_read, block_write, cpu_total, system_cpu });

        StatsSample { at, cpu_percent, memory, memory_limit, net_rx_rate, net_tx_rate, block_read_rate, block_write_rate, pids }
    }
}

fn cpu_total(stats: Option<&ContainerCpuStats>) -> u64 {
    stats.and_then(|c| c.cpu_usage.as_ref()).and_then(|u| u.total_usage).unwrap_or(0)
}

fn compute_cpu_percent(frame: &ContainerStatsResponse, prev: Option<&PrevTotals>) -> f64 {
    let curr = frame.cpu_stats.as_ref();
    let curr_total = cpu_total(curr);

    // Windows containers report `num_procs` and 100ns intervals instead of `system_cpu_usage`.
    let is_windows = frame.os_type.as_deref() == Some("windows")
        || (curr.and_then(|c| c.system_cpu_usage).is_none() && frame.num_procs.unwrap_or(0) > 0);
    if is_windows {
        let pre_total = frame
            .precpu_stats
            .as_ref()
            .and_then(|c| c.cpu_usage.as_ref())
            .and_then(|u| u.total_usage)
            .or_else(|| prev.map(|p| p.cpu_total))
            .unwrap_or(0);
        let procs = f64::from(frame.num_procs.unwrap_or(1).max(1));
        let read = frame.read.as_deref().and_then(parse_timestamp);
        let preread = frame.preread.as_deref().and_then(parse_timestamp).or_else(|| prev.map(|p| p.at));
        if let (Some(read), Some(preread)) = (read, preread) {
            let dt_100ns = (read.duration_since(preread).as_nanos() as f64) / 100.0;
            let poss = dt_100ns * procs;
            let delta = curr_total.saturating_sub(pre_total) as f64;
            if poss > 0.0 && delta > 0.0 {
                return (delta / poss) * procs * 100.0;
            }
        }
        return 0.0;
    }

    // Linux (`docker stats` formula): (cpu_delta / system_delta) * online_cpus * 100.0
    let curr_sys = curr.and_then(|c| c.system_cpu_usage).unwrap_or(0);
    let pre = frame.precpu_stats.as_ref();
    let (pre_total, pre_sys) = match pre.and_then(|c| c.system_cpu_usage).filter(|&s| s > 0) {
        Some(sys) => (cpu_total(pre), sys),
        None => match prev {
            Some(p) if p.system_cpu > 0 => (p.cpu_total, p.system_cpu),
            _ => return 0.0,
        },
    };

    let cpu_delta = curr_total.saturating_sub(pre_total) as f64;
    let system_delta = curr_sys.saturating_sub(pre_sys) as f64;
    if cpu_delta <= 0.0 || system_delta <= 0.0 {
        return 0.0;
    }

    let online_cpus = curr
        .and_then(|c| c.online_cpus)
        .filter(|&n| n > 0)
        .map(f64::from)
        .or_else(|| {
            curr.and_then(|c| c.cpu_usage.as_ref()).and_then(|u| u.percpu_usage.as_ref()).map(|v| v.len() as f64).filter(|&n| n > 0.0)
        })
        .unwrap_or(1.0);

    (cpu_delta / system_delta) * online_cpus * 100.0
}

fn compute_memory(frame: &ContainerStatsResponse) -> (u64, u64) {
    let Some(mem) = frame.memory_stats.as_ref() else {
        return (0, 0);
    };
    let limit = mem.limit.unwrap_or(0);
    let usage = match mem.usage {
        Some(u) => u,
        None => return (mem.privateworkingset.unwrap_or(0), limit),
    };
    // Subtract inactive file cache: cgroup v1 (`total_inactive_file`) or cgroup v2 (`inactive_file`).
    let inactive = mem.stats.as_ref().and_then(|s| {
        s.get("total_inactive_file").copied().filter(|&v| v < usage).or_else(|| s.get("inactive_file").copied().filter(|&v| v < usage))
    });
    (usage.saturating_sub(inactive.unwrap_or(0)), limit)
}

fn sum_network_bytes(frame: &ContainerStatsResponse) -> (u64, u64) {
    let Some(nets) = frame.networks.as_ref() else {
        return (0, 0);
    };
    nets.values().fold((0u64, 0u64), |(rx, tx), n| (rx.saturating_add(n.rx_bytes.unwrap_or(0)), tx.saturating_add(n.tx_bytes.unwrap_or(0))))
}

fn sum_block_bytes(frame: &ContainerStatsResponse) -> (u64, u64) {
    let mut read = 0u64;
    let mut write = 0u64;
    if let Some(entries) = frame.blkio_stats.as_ref().and_then(|b| b.io_service_bytes_recursive.as_ref()) {
        for entry in entries {
            let val = entry.value.unwrap_or(0);
            match entry.op.as_deref().map(str::to_ascii_lowercase).as_deref() {
                Some("read") => read = read.saturating_add(val),
                Some("write") => write = write.saturating_add(val),
                _ => {}
            }
        }
    }
    if let Some(storage) = frame.storage_stats.as_ref() {
        read = read.saturating_add(storage.read_size_bytes.unwrap_or(0));
        write = write.saturating_add(storage.write_size_bytes.unwrap_or(0));
    }
    (read, write)
}

/// Manages one stats stream per running container and batches samples into one `Event::Stats` per second.
pub struct StatsManager {
    enabled: bool,
    latest: Arc<Mutex<HashMap<String, StatsSample>>>,
    tasks: HashMap<String, JoinHandle<()>>,
    flusher: Option<JoinHandle<()>>,
    running: HashSet<String>,
}

impl StatsManager {
    pub fn new() -> Self {
        Self { enabled: false, latest: Arc::new(Mutex::new(HashMap::new())), tasks: HashMap::new(), flusher: None, running: HashSet::new() }
    }

    pub fn set_enabled(&mut self, enabled: bool, docker: Option<&Docker>, events: &EventSink) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if enabled {
            if let Some(docker) = docker {
                self.start_all(docker, events);
            }
        } else {
            self.stop_all();
        }
    }

    pub fn sync_running(&mut self, running: HashSet<String>, docker: Option<&Docker>, events: &EventSink) {
        self.running = running;
        if !self.enabled {
            return;
        }
        let Some(docker) = docker else {
            return;
        };
        self.ensure_flusher(events);

        // Stop streams for containers that are no longer running.
        self.tasks.retain(|id, handle| {
            if self.running.contains(id) {
                true
            } else {
                handle.abort();
                false
            }
        });
        if let Ok(mut guard) = self.latest.lock() {
            guard.retain(|id, _| self.running.contains(id));
        }

        // Start streams for newly running containers (or restart ended tasks).
        let to_start: Vec<String> =
            self.running.iter().filter(|id| !self.tasks.get(*id).is_some_and(|h| !h.is_finished())).cloned().collect();
        for id in to_start {
            self.spawn_container(docker, id);
        }
    }

    pub fn on_connected(&mut self, docker: &Docker, events: &EventSink) {
        if self.enabled {
            self.start_all(docker, events);
        }
    }

    pub fn stop_all(&mut self) {
        for (_, handle) in self.tasks.drain() {
            handle.abort();
        }
        if let Some(flusher) = self.flusher.take() {
            flusher.abort();
        }
        if let Ok(mut guard) = self.latest.lock() {
            guard.clear();
        }
    }

    fn start_all(&mut self, docker: &Docker, events: &EventSink) {
        self.ensure_flusher(events);
        let ids: Vec<String> = self.running.iter().cloned().collect();
        for id in ids {
            if !self.tasks.get(&id).is_some_and(|h| !h.is_finished()) {
                self.spawn_container(docker, id);
            }
        }
    }

    fn ensure_flusher(&mut self, events: &EventSink) {
        if self.flusher.as_ref().is_some_and(|h| !h.is_finished()) {
            return;
        }
        let latest = Arc::clone(&self.latest);
        let events = Arc::clone(events);
        self.flusher = Some(tokio::spawn(async move {
            let mut ticker: Interval = interval(STATS_FLUSH_INTERVAL);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let batch: Vec<(String, StatsSample)> = match latest.lock() {
                    Ok(mut guard) => guard.drain().collect(),
                    Err(_) => Vec::new(),
                };
                if !batch.is_empty() {
                    events(Event::Stats(batch));
                }
            }
        }));
    }

    fn spawn_container(&mut self, docker: &Docker, id: String) {
        let docker = docker.clone();
        let latest = Arc::clone(&self.latest);
        let key = id.clone();
        let handle = tokio::spawn(async move {
            let opts = StatsOptionsBuilder::new().stream(true).one_shot(false).build();
            let mut stream = docker.stats(&id, Some(opts));
            let mut calc = StatsCalculator::new();
            while let Some(item) = stream.next().await {
                match item {
                    Ok(frame) => {
                        let sample = calc.push(&frame);
                        if let Ok(mut guard) = latest.lock() {
                            guard.insert(id.clone(), sample);
                        }
                    }
                    Err(err) => {
                        tracing::debug!(container = %id, %err, "stats stream ended");
                        break;
                    }
                }
            }
        });
        if let Some(old) = self.tasks.insert(key, handle) {
            old.abort();
        }
    }
}

impl Default for StatsManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for StatsManager {
    fn drop(&mut self) {
        self.stop_all();
    }
}

// ---------------------------------------------------------------------------
// Log streaming
// ---------------------------------------------------------------------------

/// Parses a single Docker log line (without trailing newline) into a [`LogLine`].
pub fn parse_log_line(raw: &str, stderr: bool) -> LogLine {
    if let Some((ts_str, rest)) = raw.split_once(' ')
        && let Ok(ts) = ts_str.parse::<Timestamp>()
    {
        return LogLine { at: Some(ts), resource: None, text: rest.to_owned(), stderr };
    }
    if let Ok(ts) = raw.parse::<Timestamp>() {
        return LogLine { at: Some(ts), resource: None, text: String::new(), stderr };
    }
    LogLine { at: None, resource: None, text: raw.to_owned(), stderr }
}

/// Reassembles arbitrary byte chunks from stdout/stderr/TTY streams into complete [`LogLine`]s.
///
/// Buffers raw bytes until `\n` so multi-byte UTF-8 sequences split across chunks decode intact,
/// while genuinely invalid UTF-8 bytes turn into U+FFFD without failing the stream.
#[derive(Debug, Default)]
pub struct LogSplitter {
    stdout_buf: Vec<u8>,
    stderr_buf: Vec<u8>,
}

impl LogSplitter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8], stderr: bool, out: &mut Vec<LogLine>) {
        let buf = if stderr { &mut self.stderr_buf } else { &mut self.stdout_buf };
        for &byte in bytes {
            if byte == b'\n' {
                emit_buffered_line(buf, stderr, out);
            } else {
                buf.push(byte);
                if buf.len() >= MAX_LINE_BYTES {
                    emit_buffered_line(buf, stderr, out);
                }
            }
        }
    }

    pub fn flush_eof(&mut self, out: &mut Vec<LogLine>) {
        if !self.stdout_buf.is_empty() {
            emit_buffered_line(&mut self.stdout_buf, false, out);
        }
        if !self.stderr_buf.is_empty() {
            emit_buffered_line(&mut self.stderr_buf, true, out);
        }
    }
}

fn emit_buffered_line(buf: &mut Vec<u8>, stderr: bool, out: &mut Vec<LogLine>) {
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    let decoded = String::from_utf8_lossy(buf);
    out.push(parse_log_line(&decoded, stderr));
    buf.clear();
}

/// Tracks the high-water log timestamp so resuming after a container restart never repeats lines,
/// while still allowing stdout and stderr lines within the same live stream to arrive slightly out
/// of timestamp order.
#[derive(Debug, Default)]
pub struct LogCursor {
    max_at: Option<Timestamp>,
    seen_at_max: Vec<(bool, String)>,
    replay_ceiling: Option<Timestamp>,
    seen_at_ceiling: Vec<(bool, String)>,
}

impl LogCursor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Snapshots the current high-water mark as the replay deduplication ceiling for the next
    /// stream session, and returns the floor-second `since` value for Docker's logs API.
    pub fn prepare_reconnect(&mut self) -> Option<i32> {
        self.replay_ceiling = self.max_at;
        self.seen_at_ceiling = self.seen_at_max.clone();
        let ts = self.max_at?;
        i32::try_from(ts.as_second().max(0)).ok()
    }

    /// Returns `true` if `line` is new (not a replay from before the last reconnect) and updates
    /// the high-water mark.
    pub fn accept(&mut self, line: &LogLine) -> bool {
        let Some(at) = line.at else {
            return true;
        };

        if let Some(ceiling) = self.replay_ceiling {
            if at < ceiling {
                return false;
            }
            if at == ceiling && self.seen_at_ceiling.iter().any(|(err, text)| *err == line.stderr && text == &line.text) {
                return false;
            }
        }

        match self.max_at {
            None => {
                self.max_at = Some(at);
                self.seen_at_max.push((line.stderr, line.text.clone()));
            }
            Some(prev) if at > prev => {
                self.max_at = Some(at);
                self.seen_at_max.clear();
                self.seen_at_max.push((line.stderr, line.text.clone()));
            }
            Some(prev) if at == prev => {
                if !self.seen_at_max.iter().any(|(err, text)| *err == line.stderr && text == &line.text) {
                    self.seen_at_max.push((line.stderr, line.text.clone()));
                }
            }
            Some(_) => {}
        }
        true
    }
}

struct WatchedLog {
    handle: Option<JoinHandle<()>>,
    restart_notify: Arc<Notify>,
}

/// Manages active container log watchers, batching to <= 10 events/sec and resuming across restarts.
pub struct LogManager {
    watchers: HashMap<String, WatchedLog>,
}

impl LogManager {
    pub fn new() -> Self {
        Self { watchers: HashMap::new() }
    }

    pub fn watch(&mut self, id: String, docker: Option<&Docker>, events: &EventSink) {
        if let Some(existing) = self.watchers.remove(&id)
            && let Some(handle) = existing.handle
        {
            handle.abort();
        }
        let notify = Arc::new(Notify::new());
        let handle = docker.map(|d| spawn_log_task(d.clone(), id.clone(), Arc::clone(&notify), Arc::clone(events)));
        self.watchers.insert(id, WatchedLog { handle, restart_notify: notify });
    }

    pub fn unwatch(&mut self, id: &str) {
        if let Some(existing) = self.watchers.remove(id)
            && let Some(handle) = existing.handle
        {
            handle.abort();
        }
    }

    pub fn notify_restarted(&self, id: &str) {
        if let Some(watcher) = self.watchers.get(id) {
            watcher.restart_notify.notify_one();
        }
    }

    pub fn on_connected(&mut self, docker: &Docker, events: &EventSink) {
        for (id, watcher) in &mut self.watchers {
            if let Some(old) = watcher.handle.take() {
                old.abort();
            }
            watcher.handle = Some(spawn_log_task(docker.clone(), id.clone(), Arc::clone(&watcher.restart_notify), Arc::clone(events)));
        }
    }

    pub fn stop_tasks(&mut self) {
        for watcher in self.watchers.values_mut() {
            if let Some(old) = watcher.handle.take() {
                old.abort();
            }
        }
    }
}

impl Default for LogManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for LogManager {
    fn drop(&mut self) {
        self.stop_tasks();
    }
}

fn spawn_log_task(docker: Docker, id: String, restart_notify: Arc<Notify>, events: EventSink) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut cursor = LogCursor::new();
        let mut needs_reset = true;
        let mut since_next: Option<i32> = None;

        loop {
            let mut opts_builder = LogsOptionsBuilder::new().follow(true).stdout(true).stderr(true).timestamps(true);

            if let Some(since) = since_next {
                opts_builder = opts_builder.since(since).tail("all");
            } else {
                opts_builder = opts_builder.tail(LOG_TAIL_LINES);
            }

            let mut stream = docker.logs(&id, Some(opts_builder.build()));
            let mut splitter = LogSplitter::new();
            let mut parsed = Vec::new();
            let mut pending: Vec<LogLine> = Vec::new();
            let mut flush_tick = interval(LOG_FLUSH_INTERVAL);
            flush_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
            flush_tick.tick().await;
            let mut last_flush = tokio::time::Instant::now();

            loop {
                tokio::select! {
                    item = stream.next() => {
                        match item {
                            Some(Ok(chunk)) => {
                                let (bytes, stderr) = match chunk {
                                    LogOutput::StdErr { message } => (message, true),
                                    LogOutput::StdOut { message } | LogOutput::Console { message } => (message, false),
                                    LogOutput::StdIn { .. } => continue,
                                };
                                parsed.clear();
                                splitter.push(&bytes, stderr, &mut parsed);
                                for line in parsed.drain(..) {
                                    if cursor.accept(&line) {
                                        pending.push(line);
                                    }
                                }
                                if !pending.is_empty() && last_flush.elapsed() >= LOG_FLUSH_INTERVAL {
                                    let lines = std::mem::take(&mut pending);
                                    let reset = std::mem::replace(&mut needs_reset, false);
                                    last_flush = tokio::time::Instant::now();
                                    events(Event::ConsoleLines {
                                        source: LogSource::Container(id.clone()),
                                        reset,
                                        lines,
                                    });
                                }
                            }
                            Some(Err(err)) => {
                                tracing::debug!(container = %id, %err, "container log stream ended with error");
                                break;
                            }
                            None => break,
                        }
                    }
                    _ = flush_tick.tick() => {
                        if !pending.is_empty() || needs_reset {
                            let lines = std::mem::take(&mut pending);
                            let reset = std::mem::replace(&mut needs_reset, false);
                            last_flush = tokio::time::Instant::now();
                            events(Event::ConsoleLines {
                                source: LogSource::Container(id.clone()),
                                reset,
                                lines,
                            });
                        }
                    }
                }
            }

            parsed.clear();
            splitter.flush_eof(&mut parsed);
            for line in parsed.drain(..) {
                if cursor.accept(&line) {
                    pending.push(line);
                }
            }
            if !pending.is_empty() || needs_reset {
                let reset = std::mem::replace(&mut needs_reset, false);
                events(Event::ConsoleLines { source: LogSource::Container(id.clone()), reset, lines: pending });
            }

            // Wait until the container starts or restarts before reopening the log stream.
            since_next = cursor.prepare_reconnect();
            restart_notify.notified().await;
        }
    })
}

#[cfg(test)]
mod tests {
    use bollard::models::{
        ContainerBlkioStatEntry, ContainerBlkioStats, ContainerCpuUsage, ContainerMemoryStats, ContainerNetworkStats, ContainerPidsStats,
    };

    use super::*;

    struct FrameInput<'a> {
        read: &'a str,
        cpu_total: u64,
        sys_cpu: u64,
        pre_cpu: u64,
        pre_sys: u64,
        online_cpus: u32,
        mem_usage: u64,
        inactive_file: u64,
        rx: u64,
        tx: u64,
        blk_r: u64,
        blk_w: u64,
    }

    fn stats_frame(f: FrameInput<'_>) -> ContainerStatsResponse {
        ContainerStatsResponse {
            os_type: Some("linux".into()),
            read: Some(f.read.into()),
            cpu_stats: Some(ContainerCpuStats {
                cpu_usage: Some(ContainerCpuUsage { total_usage: Some(f.cpu_total), ..Default::default() }),
                system_cpu_usage: Some(f.sys_cpu),
                online_cpus: Some(f.online_cpus),
                ..Default::default()
            }),
            precpu_stats: Some(ContainerCpuStats {
                cpu_usage: Some(ContainerCpuUsage { total_usage: Some(f.pre_cpu), ..Default::default() }),
                system_cpu_usage: Some(f.pre_sys),
                online_cpus: Some(f.online_cpus),
                ..Default::default()
            }),
            memory_stats: Some(ContainerMemoryStats {
                usage: Some(f.mem_usage),
                limit: Some(1_000_000_000),
                stats: Some(HashMap::from([("inactive_file".into(), f.inactive_file)])),
                ..Default::default()
            }),
            networks: Some(HashMap::from([(
                "eth0".into(),
                ContainerNetworkStats { rx_bytes: Some(f.rx), tx_bytes: Some(f.tx), ..Default::default() },
            )])),
            blkio_stats: Some(ContainerBlkioStats {
                io_service_bytes_recursive: Some(vec![
                    ContainerBlkioStatEntry { op: Some("read".into()), value: Some(f.blk_r), ..Default::default() },
                    ContainerBlkioStatEntry { op: Some("Write".into()), value: Some(f.blk_w), ..Default::default() },
                ]),
                ..Default::default()
            }),
            pids_stats: Some(ContainerPidsStats { current: Some(7), ..Default::default() }),
            ..Default::default()
        }
    }

    #[test]
    fn stats_math_computes_cpu_memory_without_cache_and_rates() {
        let mut calc = StatsCalculator::new();

        // 1st frame: 500M cpu delta / 2B sys delta * 4 CPUs * 100 = 100.0%
        let f1 = stats_frame(FrameInput {
            read: "2026-12-19T17:00:00Z",
            cpu_total: 1_500_000_000,
            sys_cpu: 12_000_000_000,
            pre_cpu: 1_000_000_000,
            pre_sys: 10_000_000_000,
            online_cpus: 4,
            mem_usage: 500_000_000,
            inactive_file: 120_000_000,
            rx: 1_000,
            tx: 2_000,
            blk_r: 10_000,
            blk_w: 20_000,
        });
        let s1 = calc.push(&f1);
        assert!((s1.cpu_percent - 100.0).abs() < 1e-6);
        assert_eq!(s1.memory, 380_000_000);
        assert_eq!(s1.memory_limit, 1_000_000_000);
        assert_eq!(s1.net_rx_rate, 0.0);
        assert_eq!(s1.pids, 7);

        // 2nd frame 2 seconds later: +4000 rx -> 2000/s, +1000 tx -> 500/s, +20000 read -> 10000/s, +6000 write -> 3000/s
        let f2 = stats_frame(FrameInput {
            read: "2026-12-19T17:00:02Z",
            cpu_total: 2_000_000_000,
            sys_cpu: 16_000_000_000,
            pre_cpu: 1_500_000_000,
            pre_sys: 12_000_000_000,
            online_cpus: 4,
            mem_usage: 500_000_000,
            inactive_file: 100_000_000,
            rx: 5_000,
            tx: 3_000,
            blk_r: 30_000,
            blk_w: 26_000,
        });
        let s2 = calc.push(&f2);
        assert!((s2.cpu_percent - 50.0).abs() < 1e-6);
        assert_eq!(s2.memory, 400_000_000);
        assert!((s2.net_rx_rate - 2_000.0).abs() < 1e-6);
        assert!((s2.net_tx_rate - 500.0).abs() < 1e-6);
        assert!((s2.block_read_rate - 10_000.0).abs() < 1e-6);
        assert!((s2.block_write_rate - 3_000.0).abs() < 1e-6);
    }

    #[test]
    fn memory_supports_cgroup_v1_total_inactive_file() {
        let frame = ContainerStatsResponse {
            memory_stats: Some(ContainerMemoryStats {
                usage: Some(250),
                limit: Some(1000),
                stats: Some(HashMap::from([("total_inactive_file".into(), 50)])),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(compute_memory(&frame), (200, 1000));
    }

    #[test]
    fn log_splitter_reassembles_chunks_utf8_crlf_and_invalid_bytes() {
        let mut splitter = LogSplitter::new();
        let mut out = Vec::new();

        // Split a 3-byte UTF-8 character '€' (0xE2 0x82 0xAC) across two chunks, plus CRLF
        let part1 = b"2026-12-19T17:00:00.100000000Z price \xe2\x82";
        let part2 = b"\xac10\r\n2026-12-19T17:00:00.200000000Z bad \xff byte\n2026-12-19T17:00:00.300000000Z tail";
        splitter.push(part1, false, &mut out);
        assert!(out.is_empty());

        splitter.push(part2, false, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].text, "price €10");
        assert!(out[0].at.is_some());
        assert!(!out[0].stderr);
        assert_eq!(out[1].text, "bad \u{FFFD} byte");

        // Interleaved stderr doesn't corrupt stdout partial line
        splitter.push(b"2026-12-19T17:00:00.250000000Z oops\n", true, &mut out);
        assert_eq!(out.len(), 3);
        assert!(out[2].stderr);
        assert_eq!(out[2].text, "oops");

        splitter.flush_eof(&mut out);
        assert_eq!(out.len(), 4);
        assert_eq!(out[3].text, "tail");
        assert!(!out[3].stderr);
    }

    #[test]
    fn log_cursor_deduplicates_across_restart_and_allows_interleaved_stdout_stderr() {
        let mut cursor = LogCursor::new();
        let l1 = parse_log_line("2026-12-19T17:00:05.100000000Z before-1", false);
        let l2 = parse_log_line("2026-12-19T17:00:05.450000000Z before-2", false);
        let l3 = parse_log_line("2026-12-19T17:00:05.450000000Z same-ns-other", true);
        // After restart, stderr arrives first with a slightly later timestamp than stdout:
        let l4_err = parse_log_line("2026-12-19T17:00:05.600001000Z after-err", true);
        let l4_out = parse_log_line("2026-12-19T17:00:05.600000200Z after-out", false);

        assert!(cursor.accept(&l1));
        assert!(cursor.accept(&l2));
        // Reconnect snapshots ceiling and uses floor second 17:00:05
        assert_eq!(cursor.prepare_reconnect(), Some(l2.at.expect("ts").as_second() as i32));
        // Docker replays l1 and l2 when reconnecting with since=floor(ts): both dropped
        assert!(!cursor.accept(&l1));
        assert!(!cursor.accept(&l2));
        // New line at same ns or later within the same second is accepted, even if stdout/stderr reorder
        assert!(cursor.accept(&l3));
        assert!(cursor.accept(&l4_err));
        assert!(cursor.accept(&l4_out));
    }
}
