//! Console log streaming (`aspire logs --format Json --follow -t`) with reconnect deduplication.

use std::collections::HashMap;
use std::process::Stdio;
use std::time::Duration;

use innovate_core::{Event, EventSink, LogLine, LogSource};
use jiff::Timestamp;
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::time::Instant;

use crate::tools::ToolEnv;

const BATCH_INTERVAL: Duration = Duration::from_millis(50);
const BATCH_MAX_LINES: usize = 200;
const MAX_DEDUP_KEYS: usize = 100_000;

#[derive(Deserialize)]
#[serde(untagged)]
enum LogsPayload {
    Envelope { logs: Vec<RawConsoleLine> },
    Single(RawConsoleLine),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawConsoleLine {
    #[serde(default)]
    resource_name: Option<String>,
    #[serde(default)]
    timestamp: Option<String>,
    #[serde(default)]
    content: String,
    #[serde(default)]
    is_error: bool,
}

/// Parses one NDJSON line (or a `{"logs": [...]}` envelope) from `aspire logs --format Json`.
pub fn parse_console_json(line: &str) -> Result<Vec<LogLine>, serde_json::Error> {
    let payload: LogsPayload = serde_json::from_str(line.trim())?;
    let raws = match payload {
        LogsPayload::Envelope { logs } => logs,
        LogsPayload::Single(one) => vec![one],
    };
    Ok(raws
        .into_iter()
        .map(|r| LogLine {
            at: r.timestamp.as_deref().and_then(|t| t.trim().parse::<Timestamp>().ok()),
            resource: r.resource_name.filter(|s| !s.is_empty()),
            text: r.content.trim_end_matches(['\r', '\n']).to_owned(),
            stderr: r.is_error,
        })
        .collect())
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct LineKey {
    at_nanos: Option<i128>,
    resource: Option<String>,
    text: String,
    stderr: bool,
}

impl From<&LogLine> for LineKey {
    fn from(line: &LogLine) -> Self {
        Self {
            at_nanos: line.at.map(Timestamp::as_nanosecond),
            resource: line.resource.clone(),
            text: line.text.clone(),
            stderr: line.stderr,
        }
    }
}

/// Suppresses replayed console lines across reconnects within the same run while preserving
/// genuinely repeated identical lines.
#[derive(Default)]
pub struct ConsoleDeduper {
    emitted: HashMap<LineKey, usize>,
    seen_this_conn: HashMap<LineKey, usize>,
}

impl ConsoleDeduper {
    /// Call whenever a fresh `aspire logs --follow` connection begins within the same AppHost run.
    pub fn on_reconnect(&mut self) {
        self.seen_this_conn.clear();
    }

    /// Returns `true` if `line` is new and should be emitted to the UI.
    pub fn accept(&mut self, line: &LogLine) -> bool {
        let key = LineKey::from(line);
        let seen = self.seen_this_conn.entry(key.clone()).or_insert(0);
        *seen += 1;
        let emitted = self.emitted.get(&key).copied().unwrap_or(0);
        if *seen <= emitted {
            return false;
        }
        if self.emitted.len() >= MAX_DEDUP_KEYS {
            self.emitted.clear();
        }
        self.emitted.insert(key, *seen);
        true
    }
}

/// Streams console lines for the selected AppHost until aborted.
pub async fn watch_console(tools: ToolEnv, path: String, events: EventSink, initial_reset: bool) {
    let source = LogSource::AppHost(path.clone());
    let mut deduper = ConsoleDeduper::default();
    let mut reset_pending = initial_reset;
    let mut backoff = Duration::from_millis(500);

    loop {
        deduper.on_reconnect();
        let mut cmd = tools.aspire_command(["logs", "--format", "Json", "--follow", "-t", "--apphost", &path]);
        cmd.stdout(Stdio::piped()).stderr(Stdio::null());

        match cmd.spawn() {
            Ok(mut child) => {
                backoff = Duration::from_millis(500);
                if let Some(stdout) = child.stdout.take() {
                    let mut lines = BufReader::new(stdout).lines();
                    let mut batch: Vec<LogLine> = Vec::new();
                    let flush = tokio::time::sleep(BATCH_INTERVAL);
                    tokio::pin!(flush);

                    loop {
                        tokio::select! {
                            biased;
                            line_res = lines.next_line() => {
                                match line_res {
                                    Ok(Some(raw)) => {
                                        let trimmed = raw.trim();
                                        if trimmed.is_empty() {
                                            continue;
                                        }
                                        if let Ok(parsed) = parse_console_json(trimmed) {
                                            for line in parsed {
                                                if deduper.accept(&line) {
                                                    if batch.is_empty() {
                                                        flush.as_mut().reset(Instant::now() + BATCH_INTERVAL);
                                                    }
                                                    batch.push(line);
                                                    if batch.len() >= BATCH_MAX_LINES {
                                                        let lines = std::mem::take(&mut batch);
                                                        let reset = std::mem::take(&mut reset_pending);
                                                        events(Event::ConsoleLines { source: source.clone(), reset, lines });
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    Ok(None) | Err(_) => {
                                        if !batch.is_empty() {
                                            let lines = std::mem::take(&mut batch);
                                            let reset = std::mem::take(&mut reset_pending);
                                            events(Event::ConsoleLines { source: source.clone(), reset, lines });
                                        }
                                        break;
                                    }
                                }
                            }
                            () = &mut flush, if !batch.is_empty() => {
                                let lines = std::mem::take(&mut batch);
                                let reset = std::mem::take(&mut reset_pending);
                                events(Event::ConsoleLines { source: source.clone(), reset, lines });
                            }
                        }
                    }
                }
                let _ = child.wait().await;
            }
            Err(error) => {
                tracing::warn!(%error, "failed to spawn aspire logs --follow");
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
    fn parses_single_ndjson_line_and_strips_trailing_newlines() {
        let line = r#"{"resourceName":"webfrontend","timestamp":"2026-12-19T16:49:46.035Z","content":"\u001b[32minfo\u001b[39m: ready\r\n","isError":false,"extra":1}"#;
        let parsed = parse_console_json(line).expect("parse");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].resource.as_deref(), Some("webfrontend"));
        assert!(parsed[0].at.is_some());
        assert_eq!(parsed[0].text, "\x1b[32minfo\x1b[39m: ready");
        assert!(!parsed[0].stderr);
    }

    #[test]
    fn deduper_drops_replayed_lines_on_reconnect_without_dropping_real_repeats() {
        let mk = |text: &str| LogLine { at: None, resource: Some("api".into()), text: text.into(), stderr: false };
        let mut dedup = ConsoleDeduper::default();
        assert!(dedup.accept(&mk("ping")));
        assert!(dedup.accept(&mk("ok")));
        assert!(dedup.accept(&mk("ping"))); // genuine 2nd occurrence

        // Reconnect replays the exact same 3 lines, then a new line and a 3rd "ping".
        dedup.on_reconnect();
        assert!(!dedup.accept(&mk("ping")));
        assert!(!dedup.accept(&mk("ok")));
        assert!(!dedup.accept(&mk("ping")));
        assert!(dedup.accept(&mk("done")));
        assert!(dedup.accept(&mk("ping")));
    }
}
