//! Running AppHost tracking (`aspire ps`), canonical path matching and start/stop lifecycle.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use innovate_core::aspire::{AppHost, AppHostState};
use innovate_core::{Event, EventSink, OpId};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;

use crate::cli::{CliError, extract_build_errors, redact_secrets, run_checked, run_output};
use crate::tools::ToolEnv;

/// One AppHost record from `aspire ps --format Json` or `aspire start --format Json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PsEntry {
    #[serde(default)]
    pub app_host_path: String,
    #[serde(default)]
    pub app_host_pid: Option<u32>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub sdk_version: Option<String>,
    #[serde(default)]
    pub dashboard_url: Option<String>,
    #[serde(default, alias = "logFile")]
    pub log_file_path: Option<String>,
}

impl PsEntry {
    pub fn is_stopped(&self) -> bool {
        self.status.as_deref().is_some_and(|s| {
            matches!(s.trim().to_ascii_lowercase().as_str(), "stopped" | "exited" | "terminated" | "notrunning" | "not_running" | "dead")
        })
    }
}

/// An update decoded from `aspire ps --format Json --follow`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PsUpdate {
    /// A JSON array representing the complete set of running AppHosts.
    Snapshot(Vec<PsEntry>),
    /// A single JSON object updating one AppHost.
    Single(PsEntry),
}

/// Normalizes a project path so `SetKnown` paths and `aspire ps` paths match reliably.
pub fn canonical_key(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let resolved = std::fs::canonicalize(trimmed).unwrap_or_else(|_| lexical_normalize(Path::new(trimmed)));
    let mut s = resolved.to_string_lossy().into_owned();
    // Strip Windows extended-length prefix produced by `fs::canonicalize`.
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        s = stripped.to_owned();
    }
    s = s.replace('\\', "/");
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    if cfg!(windows) {
        s.make_ascii_lowercase();
    }
    s
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp.as_os_str());
                }
            }
            _ => out.push(comp.as_os_str()),
        }
    }
    out
}

/// Parses a single JSON value from `aspire ps --format Json` (array or object).
pub fn parse_ps_value(value: serde_json::Value) -> Option<PsUpdate> {
    match value {
        serde_json::Value::Array(items) => {
            let entries = items
                .into_iter()
                .filter_map(|v| serde_json::from_value::<PsEntry>(v).ok())
                .filter(|e| !e.app_host_path.is_empty())
                .collect();
            Some(PsUpdate::Snapshot(entries))
        }
        serde_json::Value::Object(_) => {
            let entry = serde_json::from_value::<PsEntry>(value).ok()?;
            if entry.app_host_path.is_empty() {
                return None;
            }
            Some(PsUpdate::Single(entry))
        }
        _ => None,
    }
}

/// Incremental decoder that accepts both single-line NDJSON objects/arrays and multi-line JSON
/// arrays emitted by `aspire ps --format Json --follow`.
#[derive(Default)]
pub struct JsonStreamDecoder {
    buf: String,
}

impl JsonStreamDecoder {
    pub fn push_line(&mut self, line: &str) -> Vec<serde_json::Value> {
        let trimmed = line.trim();
        if self.buf.is_empty() {
            // Skip stray non-JSON preamble lines (for instance CLI notices on stdout).
            if !trimmed.starts_with('{') && !trimmed.starts_with('[') {
                return Vec::new();
            }
        }
        self.buf.push_str(line);
        self.buf.push('\n');
        self.drain_values()
    }

    fn drain_values(&mut self) -> Vec<serde_json::Value> {
        let mut values = Vec::new();
        loop {
            let trimmed_start = self.buf.len() - self.buf.trim_start().len();
            if trimmed_start > 0 {
                self.buf.drain(..trimmed_start);
            }
            if self.buf.is_empty() {
                break;
            }
            let mut stream = serde_json::Deserializer::from_str(&self.buf).into_iter::<serde_json::Value>();
            match stream.next() {
                Some(Ok(val)) => {
                    let consumed = stream.byte_offset();
                    self.buf.drain(..consumed);
                    values.push(val);
                }
                Some(Err(err)) if err.is_eof() => {
                    // Wait for more lines to complete a multi-line object or array.
                    break;
                }
                Some(Err(_)) => {
                    // Discard the malformed leading line so the stream can recover on the next one.
                    if let Some(nl) = self.buf.find('\n') {
                        self.buf.drain(..=nl);
                    } else {
                        self.buf.clear();
                    }
                }
                None => break,
            }
        }
        values
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostOverride {
    Starting,
    Stopping,
    Failed(String),
}

/// Combines known AppHost paths from settings, live `aspire ps` entries, and in-flight
/// start/stop/failure states into the canonical `Vec<AppHost>` emitted to the UI.
#[derive(Default)]
pub struct HostRegistry {
    known: Vec<String>,
    running: BTreeMap<String, PsEntry>,
    overrides: HashMap<String, HostOverride>,
}

impl HostRegistry {
    pub fn set_known(&mut self, paths: Vec<String>) {
        let mut deduped = Vec::with_capacity(paths.len());
        let mut seen = HashSet::new();
        for p in paths {
            let key = canonical_key(&p);
            if !key.is_empty() && seen.insert(key) {
                deduped.push(p);
            }
        }
        self.known = deduped;
    }

    pub fn apply_ps(&mut self, update: PsUpdate) {
        match update {
            PsUpdate::Snapshot(entries) => {
                self.running.clear();
                for entry in entries {
                    if entry.is_stopped() {
                        continue;
                    }
                    let key = canonical_key(&entry.app_host_path);
                    if !key.is_empty() {
                        if matches!(self.overrides.get(&key), Some(HostOverride::Starting | HostOverride::Failed(_))) {
                            self.overrides.remove(&key);
                        }
                        self.running.insert(key, entry);
                    }
                }
                // Clear `Stopping` once the host is no longer reported running.
                self.overrides.retain(|k, v| !matches!(v, HostOverride::Stopping) || self.running.contains_key(k));
            }
            PsUpdate::Single(entry) => {
                let key = canonical_key(&entry.app_host_path);
                if key.is_empty() {
                    return;
                }
                if entry.is_stopped() {
                    self.running.remove(&key);
                    if matches!(self.overrides.get(&key), Some(HostOverride::Stopping)) {
                        self.overrides.remove(&key);
                    }
                } else {
                    if matches!(self.overrides.get(&key), Some(HostOverride::Starting | HostOverride::Failed(_))) {
                        self.overrides.remove(&key);
                    }
                    self.running.insert(key, entry);
                }
            }
        }
    }

    pub fn set_override(&mut self, path: &str, ov: HostOverride) {
        let key = canonical_key(path);
        if !key.is_empty() {
            self.overrides.insert(key, ov);
        }
    }

    pub fn clear_override(&mut self, path: &str) {
        let key = canonical_key(path);
        self.overrides.remove(&key);
    }

    pub fn remove_running(&mut self, path: &str) {
        let key = canonical_key(path);
        self.running.remove(&key);
    }

    pub fn running_entry(&self, path: &str) -> Option<&PsEntry> {
        self.running.get(&canonical_key(path))
    }

    pub fn clear_running(&mut self) {
        self.running.clear();
    }

    pub fn snapshot(&self) -> Vec<AppHost> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();

        for path in &self.known {
            let key = canonical_key(path);
            if !seen.insert(key.clone()) {
                continue;
            }
            out.push(self.build_host(path.clone(), &key));
        }

        let mut extra: Vec<(&String, &PsEntry)> = self.running.iter().filter(|(k, _)| !seen.contains(*k)).collect();
        extra.sort_by(|a, b| a.1.app_host_path.cmp(&b.1.app_host_path));
        for (key, entry) in extra {
            out.push(self.build_host(entry.app_host_path.clone(), key));
        }

        out
    }

    fn build_host(&self, display_path: String, key: &str) -> AppHost {
        let running = self.running.get(key);
        let ov = self.overrides.get(key);

        let (state, error) = match (ov, running) {
            (Some(HostOverride::Starting), _) => (AppHostState::Starting, None),
            (Some(HostOverride::Stopping), _) => (AppHostState::Stopping, None),
            (_, Some(_)) => (AppHostState::Running, None),
            (Some(HostOverride::Failed(msg)), None) => (AppHostState::Failed, Some(msg.clone())),
            (None, None) => (AppHostState::Stopped, None),
        };

        AppHost {
            path: display_path,
            state,
            sdk_version: running.and_then(|r| r.sdk_version.clone()),
            pid: running.and_then(|r| r.app_host_pid),
            dashboard_url: running.and_then(|r| r.dashboard_url.clone()),
            log_file: running.and_then(|r| r.log_file_path.clone()),
            error,
        }
    }
}

/// Runs a one-shot `aspire ps --format Json` to fetch an authoritative snapshot.
pub async fn fetch_ps_snapshot(tools: &ToolEnv) -> Result<Vec<PsEntry>, CliError> {
    let cmd = tools.aspire_command(["ps", "--format", "Json"]);
    let stdout = run_checked(cmd, "aspire ps").await?;
    let mut decoder = JsonStreamDecoder::default();
    let mut entries = Vec::new();
    for line in stdout.lines() {
        for val in decoder.push_line(line) {
            match parse_ps_value(val) {
                Some(PsUpdate::Snapshot(list)) => entries = list,
                Some(PsUpdate::Single(one)) => entries.push(one),
                None => {}
            }
        }
    }
    Ok(entries)
}

/// Long-running watcher task running `aspire ps --format Json --follow` and sending updates to the
/// backend actor. Reconnects with backoff if the CLI exits unexpectedly.
pub async fn watch_ps(tools: ToolEnv, tx: mpsc::UnboundedSender<PsUpdate>) {
    let mut backoff = Duration::from_millis(500);
    loop {
        if let Ok(snapshot) = fetch_ps_snapshot(&tools).await
            && tx.send(PsUpdate::Snapshot(snapshot)).is_err()
        {
            return;
        }

        let mut cmd = tools.aspire_command(["ps", "--format", "Json", "--follow"]);
        cmd.stdout(Stdio::piped()).stderr(Stdio::null());

        match cmd.spawn() {
            Ok(mut child) => {
                backoff = Duration::from_millis(500);
                if let Some(stdout) = child.stdout.take() {
                    let mut lines = BufReader::new(stdout).lines();
                    let mut decoder = JsonStreamDecoder::default();
                    while let Ok(Some(line)) = lines.next_line().await {
                        for val in decoder.push_line(&line) {
                            if let Some(update) = parse_ps_value(val)
                                && tx.send(update).is_err()
                            {
                                return;
                            }
                        }
                    }
                }
                let _ = child.wait().await;
            }
            Err(error) => {
                tracing::warn!(%error, "failed to spawn aspire ps --follow");
            }
        }

        if tx.is_closed() {
            return;
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(5));
    }
}

/// Restores, builds and starts an AppHost in the background, reporting operation progress.
pub async fn start_app_host(tools: &ToolEnv, path: &str, op: OpId, events: &EventSink) -> Result<Option<PsEntry>, String> {
    if !Path::new(path).exists() {
        return Err(format!("AppHost file not found: {path}"));
    }

    events(Event::OpProgress { op, fraction: Some(0.1), message: "Restoring packages".into() });
    let restore =
        run_output(tools.dotnet_command(["restore", path]), "dotnet restore").await.map_err(|e| redact_secrets(&e.to_string()))?;
    if !restore.success {
        let detail = extract_build_errors(&restore.stdout, &restore.stderr);
        return Err(if detail.is_empty() { "Restore failed.".into() } else { detail });
    }

    events(Event::OpProgress { op, fraction: Some(0.45), message: "Building project".into() });
    let build = run_output(tools.dotnet_command(["build", "--no-restore", path]), "dotnet build")
        .await
        .map_err(|e| redact_secrets(&e.to_string()))?;
    if !build.success {
        let detail = extract_build_errors(&build.stdout, &build.stderr);
        return Err(if detail.is_empty() { "Build failed.".into() } else { detail });
    }

    events(Event::OpProgress { op, fraction: Some(0.75), message: "Starting AppHost".into() });
    // `aspire start` detaches the AppHost into its own background process, so killing the CLI
    // process on cancellation aborts an in-flight launch without stopping already-started hosts.
    let start = run_output(tools.aspire_command(["start", "--apphost", path, "--no-build", "--format", "Json"]), "aspire start")
        .await
        .map_err(|e| redact_secrets(&e.to_string()))?;
    if !start.success {
        let detail = extract_build_errors(&start.stdout, &start.stderr);
        return Err(if detail.is_empty() { "Failed to start AppHost.".into() } else { detail });
    }

    Ok(parse_start_output(&start.stdout))
}

/// Stops a running AppHost.
pub async fn stop_app_host(tools: &ToolEnv, path: &str) -> Result<(), String> {
    let cmd = tools.aspire_command(["stop", "--apphost", path]);
    run_checked(cmd, "aspire stop").await.map(|_| ()).map_err(|e| redact_secrets(&e.to_string()))
}

/// Parses the JSON object returned by `aspire start --format Json`.
pub fn parse_start_output(stdout: &str) -> Option<PsEntry> {
    let mut decoder = JsonStreamDecoder::default();
    for line in stdout.lines() {
        for val in decoder.push_line(line) {
            if let Some(PsUpdate::Single(entry)) = parse_ps_value(val) {
                return Some(entry);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ps_array_and_single_object_and_multiline_json() {
        let mut dec = JsonStreamDecoder::default();
        let multi = "[\n  {\"appHostPath\": \"/src/Shop/Shop.AppHost/Shop.AppHost.csproj\", \"appHostPid\": 1001, \"status\": \"running\", \"sdkVersion\": \"17.0.2\", \"extra\": 1}\n]\n\
{\"appHostPath\": \"/src/Shop/Shop.AppHost/Shop.AppHost.csproj\", \"appHostPid\": 1001, \"status\": \"stopped\"}\n";
        let mut updates = Vec::new();
        for line in multi.lines() {
            for val in dec.push_line(line) {
                if let Some(u) = parse_ps_value(val) {
                    updates.push(u);
                }
            }
        }
        assert_eq!(updates.len(), 2);
        assert!(matches!(&updates[0], PsUpdate::Snapshot(v) if v.len() == 1 && v[0].app_host_pid == Some(1001)));
        assert!(matches!(&updates[1], PsUpdate::Single(e) if e.is_stopped()));
    }

    #[test]
    fn merges_known_and_running_by_canonical_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let host_file = dir.path().join("Shop.AppHost.csproj");
        std::fs::write(&host_file, "<Project />").expect("write");

        let unnormalized = format!("{}/./Shop.AppHost.csproj", dir.path().display());
        let canonical = std::fs::canonicalize(&host_file).expect("canonical").to_string_lossy().into_owned();

        let mut reg = HostRegistry::default();
        reg.set_known(vec![unnormalized.clone(), "/nonexistent/Other.AppHost.csproj".into()]);
        reg.apply_ps(PsUpdate::Single(PsEntry {
            app_host_path: canonical,
            app_host_pid: Some(4242),
            status: Some("running".into()),
            sdk_version: Some("17.0.2".into()),
            dashboard_url: Some("https://localhost:17143".into()),
            log_file_path: None,
        }));

        let list = reg.snapshot();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].path, unnormalized);
        assert_eq!(list[0].state, AppHostState::Running);
        assert_eq!(list[0].pid, Some(4242));
        assert_eq!(list[1].state, AppHostState::Stopped);
    }

    #[test]
    fn failed_override_persists_until_host_runs() {
        let mut reg = HostRegistry::default();
        let path = "/src/Lab/apphost.cs";
        reg.set_known(vec![path.into()]);
        reg.set_override(path, HostOverride::Failed("CS0103: missing symbol".into()));
        let list = reg.snapshot();
        assert_eq!(list[0].state, AppHostState::Failed);
        assert_eq!(list[0].error.as_deref(), Some("CS0103: missing symbol"));

        reg.apply_ps(PsUpdate::Single(PsEntry {
            app_host_path: path.into(),
            app_host_pid: Some(77),
            status: Some("running".into()),
            ..PsEntry::default()
        }));
        let list = reg.snapshot();
        assert_eq!(list[0].state, AppHostState::Running);
        assert_eq!(list[0].error, None);
    }

    #[test]
    fn parses_start_json_with_log_file_alias() {
        let json = r#"{
          "appHostPath": "/src/Shop/Shop.AppHost/Shop.AppHost.csproj",
          "appHostPid": 555,
          "cliPid": 550,
          "dashboardUrl": "https://localhost:17143/login?t=example",
          "logFile": "/var/log/apphost.log"
        }"#;
        let entry = parse_start_output(json).expect("entry");
        assert_eq!(entry.app_host_pid, Some(555));
        assert_eq!(entry.log_file_path.as_deref(), Some("/var/log/apphost.log"));
    }
}
