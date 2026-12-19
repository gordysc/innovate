//! Live stats and log streams for Docker containers.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bollard::Docker;
use bollard::container::LogOutput;
use bollard::errors::Error as BollardError;
use bollard::models::{ContainerCpuStats, ContainerStatsResponse};
use bollard::query_parameters::{LogsOptionsBuilder, StatsOptionsBuilder};
use futures_util::{Stream, StreamExt};
use innovate_core::docker::StatsSample;
use innovate_core::{Event, EventSink, LogLine, LogSource};
use jiff::Timestamp;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::{Interval, MissedTickBehavior, interval, sleep};

use crate::lists::parse_timestamp;

const STATS_FLUSH_INTERVAL: Duration = Duration::from_secs(1);
const LOG_FLUSH_INTERVAL: Duration = Duration::from_millis(100);
const LOG_TAIL_LINES: &str = "2000";
const MAX_LINE_BYTES: usize = 256 * 1024;
const STREAM_RETRY_INITIAL: Duration = Duration::from_millis(500);
const STREAM_RETRY_MAX: Duration = Duration::from_secs(30);

/// Capped exponential backoff for retrying failed stats/log stream requests.
#[derive(Clone, Copy, Debug)]
struct StreamBackoff {
    initial: Duration,
    max: Duration,
    current: Duration,
}

impl StreamBackoff {
    fn new() -> Self {
        Self::with_bounds(STREAM_RETRY_INITIAL, STREAM_RETRY_MAX)
    }

    fn with_bounds(initial: Duration, max: Duration) -> Self {
        Self { initial, max, current: initial }
    }

    fn next_delay(&mut self) -> Duration {
        let delay = self.current;
        self.current = self.current.saturating_mul(2).min(self.max);
        delay
    }

    fn reset(&mut self) {
        self.current = self.initial;
    }
}

fn is_not_found(err: &BollardError) -> bool {
    matches!(err, BollardError::DockerResponseServerError { status_code: 404, .. })
}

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

    /// `None` for the first frame: CPU and rates are differences, so there's nothing to show yet.
    pub fn push(&mut self, frame: &ContainerStatsResponse) -> Option<StatsSample> {
        let at = frame.read.as_deref().and_then(parse_timestamp).unwrap_or_else(Timestamp::now);

        let cpu_percent = compute_cpu_percent(frame, self.prev.as_ref());
        let (memory, memory_limit) = compute_memory(frame);
        let (net_rx, net_tx) = sum_network_bytes(frame);
        let (block_read, block_write) = sum_block_bytes(frame);
        let pids = frame.pids_stats.as_ref().and_then(|p| p.current).unwrap_or(0);

        let cpu_total = frame.cpu_stats.as_ref().and_then(|c| c.cpu_usage.as_ref()).and_then(|u| u.total_usage).unwrap_or(0);
        let system_cpu = frame.cpu_stats.as_ref().and_then(|c| c.system_cpu_usage).unwrap_or(0);

        let prev = self.prev.replace(PrevTotals { at, net_rx, net_tx, block_read, block_write, cpu_total, system_cpu })?;
        let dt = at.duration_since(prev.at).as_secs_f64();
        let rate = |now: u64, before: u64| if dt > 0.0 { now.saturating_sub(before) as f64 / dt } else { 0.0 };
        Some(StatsSample {
            at,
            cpu_percent,
            memory,
            memory_limit,
            net_rx_rate: rate(net_rx, prev.net_rx),
            net_tx_rate: rate(net_tx, prev.net_tx),
            block_read_rate: rate(block_read, prev.block_read),
            block_write_rate: rate(block_write, prev.block_write),
            pids,
        })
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
            let id_for_open = id.clone();
            run_stats_loop(&id, latest, StreamBackoff::new(), move || {
                let opts = StatsOptionsBuilder::new().stream(true).one_shot(false).build();
                docker.stats(&id_for_open, Some(opts))
            })
            .await;
        });
        if let Some(old) = self.tasks.insert(key, handle) {
            old.abort();
        }
    }
}

async fn run_stats_loop<F, S>(id: &str, latest: Arc<Mutex<HashMap<String, StatsSample>>>, mut backoff: StreamBackoff, mut open_stream: F)
where
    F: FnMut() -> S,
    S: Stream<Item = Result<ContainerStatsResponse, BollardError>> + Unpin,
{
    loop {
        let mut stream = open_stream();
        let mut calc = StatsCalculator::new();
        let mut retry = false;

        while let Some(item) = stream.next().await {
            match item {
                Ok(frame) => {
                    backoff.reset();
                    if let Some(sample) = calc.push(&frame)
                        && let Ok(mut guard) = latest.lock()
                    {
                        guard.insert(id.to_owned(), sample);
                    }
                }
                Err(err) => {
                    if is_not_found(&err) {
                        tracing::debug!(container = %id, "stats stream container removed");
                        return;
                    }
                    tracing::debug!(container = %id, %err, "stats stream failed; retrying");
                    retry = true;
                    break;
                }
            }
        }

        // Clean EOF means the container stopped; sync_running will spawn a fresh task if it starts again.
        if !retry {
            return;
        }
        sleep(backoff.next_delay()).await;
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

/// A line that has started and not ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CutOff {
    /// When it was written, if that much of it arrived.
    pub at: Option<Timestamp>,
}

impl CutOff {
    fn of(buf: &[u8]) -> Option<Self> {
        let stamp = buf.split(|b| *b == b' ').next()?;
        (!buf.is_empty()).then(|| Self { at: std::str::from_utf8(stamp).ok().and_then(|s| s.parse().ok()) })
    }
}

/// The streams that hold the start of a line and not its end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unfinished {
    pub stdout: Option<CutOff>,
    pub stderr: Option<CutOff>,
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

    pub fn unfinished(&self) -> Unfinished {
        Unfinished { stdout: CutOff::of(&self.stdout_buf), stderr: CutOff::of(&self.stderr_buf) }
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

/// Remembers how far each of a container's two log streams got, so that reconnecting neither
/// repeats a line nor skips one. They're kept apart because they arrive out of step: a line on
/// stdout can be older than one already seen on stderr.
#[derive(Debug, Default)]
pub struct LogCursor {
    stdout: StreamCursor,
    stderr: StreamCursor,
    /// The oldest line seen on either, where a stream cut off before its first timestamp starts over.
    first_at: Option<Timestamp>,
}

#[derive(Debug, Default)]
struct StreamCursor {
    last_at: Option<Timestamp>,
    seen_at_last: Vec<String>,
    /// Where the last connection got to. Docker replays from the start of that second.
    replay_until: Option<Timestamp>,
    seen_at_replay_end: Vec<String>,
}

impl LogCursor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Gets ready for a replay, and returns the `since` to ask Docker for, in whole seconds. A stream
    /// cut off mid-line is replayed from its own last line, or from the cut-off one if that was its
    /// first; `None`, before any line, starts afresh.
    pub fn prepare_reconnect(&mut self, unfinished: Unfinished) -> Option<i32> {
        self.stdout.prepare_replay();
        self.stderr.prepare_replay();
        let from = |stream: &StreamCursor, cut: CutOff| stream.last_at.or(cut.at).or(self.first_at);
        let since = match (unfinished.stdout, unfinished.stderr) {
            (None, None) => self.stdout.last_at.max(self.stderr.last_at),
            (Some(cut), None) => from(&self.stdout, cut),
            (None, Some(cut)) => from(&self.stderr, cut),
            (Some(out), Some(err)) => from(&self.stdout, out).min(from(&self.stderr, err)),
        };
        i32::try_from(since?.as_second().max(0)).ok()
    }

    /// Whether `line` is new, rather than a replay from before the last reconnect.
    pub fn accept(&mut self, line: &LogLine) -> bool {
        let Some(at) = line.at else { return true };
        self.first_at = Some(self.first_at.map_or(at, |first| first.min(at)));
        let stream = if line.stderr { &mut self.stderr } else { &mut self.stdout };
        stream.accept(at, &line.text)
    }
}

impl StreamCursor {
    fn prepare_replay(&mut self) {
        self.replay_until = self.last_at;
        self.seen_at_replay_end.clone_from(&self.seen_at_last);
    }

    fn accept(&mut self, at: Timestamp, text: &str) -> bool {
        if let Some(end) = self.replay_until
            && (at < end || (at == end && self.seen_at_replay_end.iter().any(|seen| seen == text)))
        {
            return false;
        }
        if self.last_at.is_none_or(|last| at > last) {
            self.last_at = Some(at);
            self.seen_at_last.clear();
        }
        if self.last_at == Some(at) {
            self.seen_at_last.push(text.to_owned());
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
        let id_for_open = id.clone();
        run_log_loop(id, restart_notify, events, LOG_FLUSH_INTERVAL, StreamBackoff::new(), move |since| {
            let mut opts_builder = LogsOptionsBuilder::new().follow(true).stdout(true).stderr(true).timestamps(true);
            if let Some(since) = since {
                opts_builder = opts_builder.since(since).tail("all");
            } else {
                opts_builder = opts_builder.tail(LOG_TAIL_LINES);
            }
            docker.logs(&id_for_open, Some(opts_builder.build()))
        })
        .await;
    })
}

async fn run_log_loop<F, S>(
    id: String,
    restart_notify: Arc<Notify>,
    events: EventSink,
    flush_interval: Duration,
    mut backoff: StreamBackoff,
    mut open_stream: F,
) where
    F: FnMut(Option<i32>) -> S,
    S: Stream<Item = Result<LogOutput, BollardError>> + Unpin,
{
    let mut cursor = LogCursor::new();
    let mut needs_reset = true;
    let mut since_next: Option<i32> = None;

    loop {
        let mut stream = open_stream(since_next);
        let mut splitter = LogSplitter::new();
        let mut parsed = Vec::new();
        let mut pending: Vec<LogLine> = Vec::new();
        let mut flush_tick = interval(flush_interval);
        flush_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        flush_tick.tick().await;
        let mut last_flush = tokio::time::Instant::now();
        let mut ended_with_error: Option<BollardError> = None;

        loop {
            tokio::select! {
                item = stream.next() => {
                    match item {
                        Some(Ok(chunk)) => {
                            backoff.reset();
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
                            if !pending.is_empty() && last_flush.elapsed() >= flush_interval {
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
                            ended_with_error = Some(err);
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

        // Only flush partial trailing bytes on clean EOF so an error mid-chunk cannot emit a fragment.
        if ended_with_error.is_none() {
            parsed.clear();
            splitter.flush_eof(&mut parsed);
            for line in parsed.drain(..) {
                if cursor.accept(&line) {
                    pending.push(line);
                }
            }
        }
        if !pending.is_empty() || (ended_with_error.is_none() && needs_reset) {
            let reset = std::mem::replace(&mut needs_reset, false);
            events(Event::ConsoleLines { source: LogSource::Container(id.clone()), reset, lines: pending });
        }

        // Snapshot cursor before waiting so neither retries nor restarts repeat already-sent lines.
        since_next = cursor.prepare_reconnect(splitter.unfinished());

        match ended_with_error {
            None => {
                // Container stopped normally; wait for a start/restart event before reconnecting.
                backoff.reset();
                restart_notify.notified().await;
            }
            Some(err) if is_not_found(&err) => return,
            Some(_) => {
                // Transient error while watch is active: back off, or wake early on container restart.
                let delay = backoff.next_delay();
                tokio::select! {
                    () = sleep(delay) => {}
                    () = restart_notify.notified() => backoff.reset(),
                }
            }
        }
    }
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

        // The 1st frame is only a baseline.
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
        assert_eq!(calc.push(&f1), None);

        // 2nd frame 2 seconds later: 500M cpu delta / 4B sys delta * 4 CPUs = 50%, +4000 rx -> 2000/s, +1000 tx -> 500/s, +20000 read -> 10000/s, +6000 write -> 3000/s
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
        let s2 = calc.push(&f2).expect("a sample");
        assert!((s2.cpu_percent - 50.0).abs() < 1e-6);
        assert_eq!(s2.memory, 400_000_000);
        assert_eq!(s2.memory_limit, 1_000_000_000);
        assert_eq!(s2.pids, 7);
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
        assert_eq!(cursor.prepare_reconnect(Unfinished::default()), Some(l2.at.expect("ts").as_second() as i32));
        // Docker replays l1 and l2 when reconnecting with since=floor(ts): both dropped
        assert!(!cursor.accept(&l1));
        assert!(!cursor.accept(&l2));
        // New line at same ns or later within the same second is accepted, even if stdout/stderr reorder
        assert!(cursor.accept(&l3));
        assert!(cursor.accept(&l4_err));
        assert!(cursor.accept(&l4_out));
    }

    #[test]
    fn log_cursor_replays_a_line_that_was_cut_off() {
        let mut cursor = LogCursor::new();
        let first = parse_log_line("2026-12-19T17:00:01Z first", false);
        let newer_err = parse_log_line("2026-12-19T17:00:09Z newer", true);
        let cut_off = parse_log_line("2026-12-19T17:00:05Z cut off", false);
        assert!(cursor.accept(&first) && cursor.accept(&newer_err));

        let since = cursor.prepare_reconnect(Unfinished { stdout: Some(CutOff { at: cut_off.at }), stderr: None });
        assert_eq!(since, first.at.and_then(|at| i32::try_from(at.as_second()).ok()));
        assert!(!cursor.accept(&first));
        assert!(cursor.accept(&cut_off), "older than stderr, but never delivered");
        assert!(!cursor.accept(&newer_err));
    }

    #[test]
    fn log_cursor_replays_a_stream_cut_off_in_its_first_line() {
        let mut cursor = LogCursor::new();
        let unstamped = Unfinished { stdout: Some(CutOff { at: None }), stderr: None };
        assert_eq!(cursor.prepare_reconnect(unstamped), None);
        let oldest = parse_log_line("2026-12-19T17:00:01Z oldest", true);
        let newest = parse_log_line("2026-12-19T17:00:09Z newest", true);
        assert!(cursor.accept(&oldest) && cursor.accept(&newest));

        // Not the usual tail, which newer lines on stderr could have pushed the cut-off line out of.
        let since = cursor.prepare_reconnect(unstamped);
        assert_eq!(since, oldest.at.and_then(|at| i32::try_from(at.as_second()).ok()));
        assert!(cursor.accept(&parse_log_line("2026-12-19T17:00:05Z cut off", false)));
        assert!(!cursor.accept(&oldest) && !cursor.accept(&newest));
    }

    #[test]
    fn a_first_line_cut_off_before_all_others_is_replayed_from_its_own_time() {
        let mut cursor = LogCursor::new();
        let mut splitter = LogSplitter::new();
        let mut lines = Vec::new();
        splitter.push(b"2026-12-19T17:00:05Z from stderr\n", true, &mut lines);
        splitter.push(b"2026-12-19T17:00:01Z the start of a li", false, &mut lines);
        assert!(lines.iter().all(|line| cursor.accept(line)));

        let cut_off = parse_log_line("2026-12-19T17:00:01Z the start of a line", false);
        let since = cursor.prepare_reconnect(splitter.unfinished());
        assert_eq!(since, cut_off.at.and_then(|at| i32::try_from(at.as_second()).ok()));
        assert!(cursor.accept(&cut_off));
        assert!(!cursor.accept(&lines[0]));
    }

    #[test]
    fn stream_backoff_doubles_caps_and_resets() {
        let mut b = StreamBackoff::with_bounds(Duration::from_millis(500), Duration::from_secs(3));
        assert_eq!(b.next_delay(), Duration::from_millis(500));
        assert_eq!(b.next_delay(), Duration::from_secs(1));
        assert_eq!(b.next_delay(), Duration::from_secs(2));
        assert_eq!(b.next_delay(), Duration::from_secs(3));
        assert_eq!(b.next_delay(), Duration::from_secs(3));
        b.reset();
        assert_eq!(b.next_delay(), Duration::from_millis(500));
    }

    #[tokio::test]
    async fn log_stream_retries_transient_error_without_repeating_lines() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use bytes::Bytes;
        use futures_util::stream;

        let attempts = Arc::new(AtomicUsize::new(0));
        let seen_since = Arc::new(Mutex::new(Vec::<Option<i32>>::new()));
        let emitted = Arc::new(Mutex::new(Vec::<LogLine>::new()));
        let notify = Arc::new(Notify::new());

        let emitted_sink = Arc::clone(&emitted);
        let sink: EventSink = Arc::new(move |ev| {
            if let Event::ConsoleLines { lines, .. } = ev {
                emitted_sink.lock().expect("lock").extend(lines);
            }
        });

        let attempts_f = Arc::clone(&attempts);
        let since_f = Arc::clone(&seen_since);
        let handle = tokio::spawn(run_log_loop(
            "c1".into(),
            Arc::clone(&notify),
            sink,
            Duration::from_millis(5),
            StreamBackoff::with_bounds(Duration::from_millis(10), Duration::from_millis(40)),
            move |since| {
                since_f.lock().expect("lock").push(since);
                let n = attempts_f.fetch_add(1, Ordering::SeqCst);
                let items: Vec<Result<LogOutput, BollardError>> = match n {
                    0 => vec![
                        Ok(LogOutput::StdOut { message: Bytes::from_static(b"2026-12-19T17:00:05.100000000Z line-1\n") }),
                        Err(BollardError::RequestTimeoutError),
                    ],
                    1 => vec![Err(BollardError::RequestTimeoutError)],
                    // Docker replays line-1 for since=floor(ts), then delivers line-2 and stops cleanly
                    2 => vec![
                        Ok(LogOutput::StdOut { message: Bytes::from_static(b"2026-12-19T17:00:05.100000000Z line-1\n") }),
                        Ok(LogOutput::StdOut { message: Bytes::from_static(b"2026-12-19T17:00:05.200000000Z line-2\n") }),
                    ],
                    _ => Vec::new(),
                };
                stream::iter(items)
            },
        ));

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            if emitted.lock().expect("lock").len() >= 2 {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "timed out waiting for retried log lines");
            sleep(Duration::from_millis(10)).await;
        }
        // Normal EOF after attempt 2 must pause waiting for restart, not keep retrying
        sleep(Duration::from_millis(50)).await;
        assert_eq!(attempts.load(Ordering::SeqCst), 3);

        // Sending a restart notification wakes it for attempt 3
        notify.notify_one();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while attempts.load(Ordering::SeqCst) < 4 {
            assert!(tokio::time::Instant::now() < deadline, "timed out waiting for restart reconnect");
            sleep(Duration::from_millis(10)).await;
        }

        handle.abort();
        let _ = handle.await;

        let texts: Vec<String> = emitted.lock().expect("lock").iter().map(|l| l.text.clone()).collect();
        assert_eq!(texts, vec!["line-1", "line-2"]);
        let sinces = seen_since.lock().expect("lock");
        assert_eq!(sinces[0], None);
        assert!(sinces[1].is_some());
        assert_eq!(sinces[1], sinces[2]);
    }

    #[tokio::test]
    async fn cancelling_log_watch_ends_retry_sleep_immediately() {
        use futures_util::stream;

        let notify = Arc::new(Notify::new());
        let sink: EventSink = Arc::new(|_| {});
        let handle = tokio::spawn(run_log_loop(
            "c-cancel".into(),
            notify,
            sink,
            Duration::from_millis(10),
            StreamBackoff::with_bounds(Duration::from_secs(30), Duration::from_secs(30)),
            |_| stream::iter(vec![Err(BollardError::RequestTimeoutError)]),
        ));

        // Let the task hit the error and enter the 30s retry sleep
        sleep(Duration::from_millis(20)).await;
        let started = tokio::time::Instant::now();
        handle.abort();
        let _ = handle.await;
        assert!(started.elapsed() < Duration::from_millis(200), "abort must cancel retry sleep immediately");
    }

    #[tokio::test]
    async fn stats_stream_retries_transient_error_and_recovers() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use futures_util::stream;

        let attempts = Arc::new(AtomicUsize::new(0));
        let latest = Arc::new(Mutex::new(HashMap::new()));
        let attempts_f = Arc::clone(&attempts);
        let latest_f = Arc::clone(&latest);

        let handle = tokio::spawn(async move {
            run_stats_loop(
                "c-stats",
                latest_f,
                StreamBackoff::with_bounds(Duration::from_millis(10), Duration::from_millis(40)),
                move || {
                    let n = attempts_f.fetch_add(1, Ordering::SeqCst);
                    let items: Vec<Result<ContainerStatsResponse, BollardError>> = match n {
                        0 => vec![Err(BollardError::RequestTimeoutError)],
                        // The first frame is only a baseline, so a sample takes two.
                        _ => [8, 9]
                            .map(|pids| {
                                Ok(ContainerStatsResponse {
                                    pids_stats: Some(ContainerPidsStats { current: Some(pids), ..Default::default() }),
                                    ..Default::default()
                                })
                            })
                            .into(),
                    };
                    stream::iter(items)
                },
            )
            .await;
        });

        tokio::time::timeout(Duration::from_secs(2), handle).await.expect("stats task finishes on EOF").expect("join");
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(latest.lock().expect("lock").get("c-stats").map(|s| s.pids), Some(9));
    }
}
