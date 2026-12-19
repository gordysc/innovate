//! Drives the Aspire CLI and reads its dashboard's telemetry.

mod cli;
mod commands;
mod console;
mod discovery;
mod hosts;
mod metrics;
mod new_project;
mod resources;
mod telemetry;
mod tools;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use innovate_core::aspire::ToolStatus;
use innovate_core::telemetry::InstrumentId;
use innovate_core::{AspireCommand, Event, EventSink, LogSource, Notice, NoticeLevel, OpId};
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

use crate::hosts::{HostOverride, HostRegistry, PsEntry, PsUpdate, canonical_key};
use crate::resources::DashboardInfo;
use crate::tools::ToolEnv;

/// Starts the backend on `runtime`. It runs until the returned sender is dropped.
pub fn spawn(runtime: &Handle, events: EventSink) -> UnboundedSender<AspireCommand> {
    let (tx, rx) = unbounded_channel();
    let handle = runtime.clone();
    runtime.spawn(async move {
        let mut backend = Backend::new(handle, events);
        backend.run(rx).await;
    });
    tx
}

/// Aborts a spawned task automatically when dropped so child processes never outlive their scope.
struct TaskGuard(JoinHandle<()>);

impl Drop for TaskGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Passes events on until it is closed or dropped. Aborting a task doesn't stop the poll it is in, so
/// without this a stream from the last run could still add its lines after the next run's reset.
struct Gate {
    open: Arc<Mutex<bool>>,
    sink: EventSink,
}

impl Gate {
    fn new(events: EventSink) -> Self {
        let open = Arc::new(Mutex::new(true));
        let gate = open.clone();
        let sink: EventSink = Arc::new(move |event| {
            // Held while sending, so nothing is on its way once `close` returns.
            let open = gate.lock().unwrap_or_else(PoisonError::into_inner);
            if *open {
                events(event);
            }
        });
        Self { open, sink }
    }

    fn close(&self) {
        *self.open.lock().unwrap_or_else(PoisonError::into_inner) = false;
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.close();
    }
}

/// Identity of one live AppHost run; changes when the AppHost restarts.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RunKey {
    pid: Option<u32>,
    dashboard_url: Option<String>,
}

/// Active background streams for the currently selected AppHost.
struct Session {
    path: String,
    canonical: String,
    run: RunKey,
    metric_tx: watch::Sender<Option<(InstrumentId, u32)>>,
    _gate: Gate,
    _tasks: Vec<TaskGuard>,
}

impl Session {
    fn start(
        runtime: &Handle,
        tools: ToolEnv,
        path: String,
        run: RunKey,
        watched_metric: Option<(InstrumentId, u32)>,
        events: EventSink,
    ) -> Self {
        let canonical = canonical_key(&path);
        let (dashboard_tx, dashboard_rx) = watch::channel::<Option<DashboardInfo>>(None);
        let (metric_tx, metric_rx) = watch::channel(watched_metric);

        let gate = Gate::new(events);
        let events = gate.sink.clone();

        // Clear old records right away so a silent new run doesn't leave stale data visible.
        emit_run_reset(&events, &path);

        let resources_task =
            TaskGuard(runtime.spawn(resources::watch_resources(tools.clone(), path.clone(), events.clone(), dashboard_tx)));

        let console_task = TaskGuard(runtime.spawn(console::watch_console(tools, path.clone(), events.clone(), false)));

        let telemetry_task =
            TaskGuard(runtime.spawn(supervise_telemetry(runtime.clone(), path.clone(), dashboard_rx.clone(), events.clone())));

        let metrics_task = TaskGuard(runtime.spawn(metrics::watch_metrics(path.clone(), dashboard_rx, metric_rx, events, None)));

        Self { path, canonical, run, metric_tx, _gate: gate, _tasks: vec![resources_task, console_task, telemetry_task, metrics_task] }
    }
}

fn emit_run_reset(events: &EventSink, path: &str) {
    events(Event::ConsoleLines { source: LogSource::AppHost(path.to_owned()), reset: true, lines: Vec::new() });
    events(Event::Logs { path: path.to_owned(), reset: true, entries: Vec::new() });
    events(Event::Spans { path: path.to_owned(), reset: true, spans: Vec::new() });
}

async fn supervise_telemetry(runtime: Handle, path: String, mut dashboard_rx: watch::Receiver<Option<DashboardInfo>>, events: EventSink) {
    let mut current_info: Option<DashboardInfo> = None;
    let mut active_streams: Option<(Gate, [TaskGuard; 2])> = None;

    loop {
        let info = dashboard_rx.borrow_and_update().clone();
        if let Some(info) = info {
            let changed = current_info.as_ref().is_none_or(|prev| {
                prev.base_url != info.base_url || prev.api_key != info.api_key || prev.resource_name != info.resource_name
            });
            if changed {
                let had_previous = current_info.is_some();
                drop(active_streams.take());
                current_info = Some(info.clone());
                if had_previous {
                    // Dashboard restarted within the session: clear stale logs and spans immediately.
                    events(Event::Logs { path: path.clone(), reset: true, entries: Vec::new() });
                    events(Event::Spans { path: path.clone(), reset: true, spans: Vec::new() });
                }
                let gate = Gate::new(events.clone());
                let logs = TaskGuard(runtime.spawn(telemetry::watch_logs(path.clone(), info.clone(), gate.sink.clone(), false)));
                let spans = TaskGuard(runtime.spawn(telemetry::watch_spans(path.clone(), info, gate.sink.clone(), false)));
                active_streams = Some((gate, [logs, spans]));
            }
        }
        if dashboard_rx.changed().await.is_err() {
            return;
        }
    }
}

enum Internal {
    ToolsDetected(Result<ToolEnv, ToolStatus>),
    Ps(PsUpdate),
    StartDone { op: OpId, path: String, result: Result<Option<PsEntry>, String> },
    StopDone { op: OpId, path: String, result: Result<(), String> },
    RestartStoppingDone { op: OpId, path: String },
}

struct Backend {
    runtime: Handle,
    events: EventSink,
    internal_tx: UnboundedSender<Internal>,
    internal_rx: Option<UnboundedReceiver<Internal>>,
    tools: Option<ToolEnv>,
    registry: HostRegistry,
    selected: Option<String>,
    watched_metric: Option<(InstrumentId, u32)>,
    ps_task: Option<TaskGuard>,
    session: Option<Session>,
    /// In-flight command tasks aborted on backend shutdown so no CLI work runs after exit.
    tasks: JoinSet<()>,
}

impl Backend {
    fn new(runtime: Handle, events: EventSink) -> Self {
        let (internal_tx, internal_rx) = unbounded_channel();
        Self {
            runtime,
            events,
            internal_tx,
            internal_rx: Some(internal_rx),
            tools: None,
            registry: HostRegistry::default(),
            selected: None,
            watched_metric: None,
            ps_task: None,
            session: None,
            tasks: JoinSet::new(),
        }
    }

    async fn run(&mut self, mut commands: UnboundedReceiver<AspireCommand>) {
        self.begin_tool_detection();
        self.run_loop(&mut commands).await;
    }

    async fn run_loop(&mut self, commands: &mut UnboundedReceiver<AspireCommand>) {
        let Some(mut internal_rx) = self.internal_rx.take() else {
            return;
        };

        loop {
            tokio::select! {
                cmd = commands.recv() => {
                    let Some(cmd) = cmd else {
                        break;
                    };
                    self.handle_command(cmd);
                }
                msg = internal_rx.recv() => {
                    let Some(msg) = msg else {
                        break;
                    };
                    self.handle_internal(msg);
                }
                Some(_) = self.tasks.join_next(), if !self.tasks.is_empty() => {}
            }
        }

        // Explicitly abort watchers, streams and in-flight CLI tasks before exiting.
        self.session = None;
        self.ps_task = None;
        self.tasks.abort_all();
    }

    fn begin_tool_detection(&mut self) {
        (self.events)(Event::Tools(ToolStatus::Checking));
        let tx = self.internal_tx.clone();
        self.tasks.spawn_on(
            async move {
                let res = tools::detect().await;
                let _ = tx.send(Internal::ToolsDetected(res));
            },
            &self.runtime,
        );
    }

    fn emit_hosts(&self) {
        (self.events)(Event::AppHosts(self.registry.snapshot()));
    }

    fn handle_internal(&mut self, msg: Internal) {
        match msg {
            Internal::ToolsDetected(Ok(env)) => {
                (self.events)(Event::Tools(env.status()));
                self.tools = Some(env.clone());
                self.start_ps_watcher(env);
                self.reconcile_session();
            }
            Internal::ToolsDetected(Err(missing)) => {
                self.tools = None;
                self.ps_task = None;
                self.session = None;
                self.registry.clear_running();
                (self.events)(Event::Tools(missing));
                self.emit_hosts();
            }
            Internal::Ps(update) => {
                self.registry.apply_ps(update);
                self.emit_hosts();
                self.reconcile_session();
            }
            Internal::StartDone { op, path, result } => match result {
                Ok(entry) => {
                    self.registry.clear_override(&path);
                    if let Some(entry) = entry {
                        self.registry.apply_ps(PsUpdate::Single(entry));
                    }
                    self.emit_hosts();
                    self.reconcile_session();
                    (self.events)(Event::OpFinished { op, result: Ok(None) });
                }
                Err(err) => {
                    self.registry.set_override(&path, HostOverride::Failed(err.clone()));
                    self.emit_hosts();
                    (self.events)(Event::OpFinished { op, result: Err(err) });
                }
            },
            Internal::StopDone { op, path, result } => {
                self.registry.clear_override(&path);
                match result {
                    Ok(()) => {
                        self.registry.remove_running(&path);
                        self.emit_hosts();
                        self.reconcile_session();
                        (self.events)(Event::OpFinished { op, result: Ok(None) });
                        self.refresh_ps_once();
                    }
                    Err(err) => {
                        self.emit_hosts();
                        (self.events)(Event::OpFinished { op, result: Err(err) });
                    }
                }
            }
            Internal::RestartStoppingDone { op, path } => {
                self.registry.remove_running(&path);
                self.registry.set_override(&path, HostOverride::Starting);
                self.emit_hosts();
                self.reconcile_session();
                let Some(tools) = self.tools.clone() else {
                    self.registry.clear_override(&path);
                    (self.events)(Event::OpFinished { op, result: Err("Aspire tools aren't ready.".into()) });
                    return;
                };
                let events = self.events.clone();
                let tx = self.internal_tx.clone();
                self.tasks.spawn_on(
                    async move {
                        let result = hosts::start_app_host(&tools, &path, op, &events).await;
                        let _ = tx.send(Internal::StartDone { op, path, result });
                    },
                    &self.runtime,
                );
            }
        }
    }

    fn start_ps_watcher(&mut self, tools: ToolEnv) {
        let (ps_tx, mut ps_rx) = unbounded_channel();
        let internal_tx = self.internal_tx.clone();
        self.tasks.spawn_on(
            async move {
                while let Some(update) = ps_rx.recv().await {
                    if internal_tx.send(Internal::Ps(update)).is_err() {
                        break;
                    }
                }
            },
            &self.runtime,
        );
        self.ps_task = Some(TaskGuard(self.runtime.spawn(hosts::watch_ps(tools, ps_tx))));
    }

    fn refresh_ps_once(&mut self) {
        let Some(tools) = self.tools.clone() else {
            return;
        };
        let tx = self.internal_tx.clone();
        self.tasks.spawn_on(
            async move {
                if let Ok(snapshot) = hosts::fetch_ps_snapshot(&tools).await {
                    let _ = tx.send(Internal::Ps(PsUpdate::Snapshot(snapshot)));
                }
            },
            &self.runtime,
        );
    }

    fn reconcile_session(&mut self) {
        let Some(path) = self.selected.clone() else {
            self.session = None;
            return;
        };
        let Some(tools) = self.tools.clone() else {
            self.session = None;
            return;
        };

        let canonical = canonical_key(&path);
        let Some(entry) = self.registry.running_entry(&path) else {
            if let Some(old) = self.session.take()
                && old.canonical == canonical
            {
                (self.events)(Event::Resources { path: old.path, resources: Vec::new() });
            }
            return;
        };

        let run = RunKey { pid: entry.app_host_pid, dashboard_url: entry.dashboard_url.clone() };
        let same_session = self.session.as_ref().is_some_and(|s| s.canonical == canonical && s.path == path && s.run == run);
        if same_session {
            return;
        }

        // Either the selection changed or the AppHost restarted: tear down the old session first.
        self.session = None;
        self.session = Some(Session::start(&self.runtime, tools, path, run, self.watched_metric.clone(), self.events.clone()));
    }

    fn handle_command(&mut self, cmd: AspireCommand) {
        match cmd {
            AspireCommand::Refresh => {
                self.session = None;
                self.ps_task = None;
                self.begin_tool_detection();
            }
            AspireCommand::SetKnown(paths) => {
                self.registry.set_known(paths);
                self.emit_hosts();
                self.reconcile_session();
            }
            AspireCommand::Discover { op, folder } => {
                let events = self.events.clone();
                self.tasks.spawn_on(
                    async move {
                        let search_dir = PathBuf::from(&folder);
                        let res = tokio::task::spawn_blocking(move || discovery::discover(&search_dir)).await;
                        match res {
                            Ok(Ok(paths)) => {
                                let count = paths.len();
                                events(Event::Discovered { folder, paths });
                                let detail = match count {
                                    0 => Some("No AppHosts found".into()),
                                    1 => Some("Found 1 AppHost".into()),
                                    n => Some(format!("Found {n} AppHosts")),
                                };
                                events(Event::OpFinished { op: op.id, result: Ok(detail) });
                            }
                            Ok(Err(err)) => {
                                events(Event::OpFinished { op: op.id, result: Err(err.to_string()) });
                            }
                            Err(err) => {
                                events(Event::OpFinished { op: op.id, result: Err(format!("Discovery failed: {err}")) });
                            }
                        }
                    },
                    &self.runtime,
                );
            }
            AspireCommand::Start { op, path } => {
                let Some(tools) = self.require_tools(op.id) else {
                    return;
                };
                self.registry.set_override(&path, HostOverride::Starting);
                self.emit_hosts();
                let events = self.events.clone();
                let tx = self.internal_tx.clone();
                self.tasks.spawn_on(
                    async move {
                        let result = hosts::start_app_host(&tools, &path, op.id, &events).await;
                        let _ = tx.send(Internal::StartDone { op: op.id, path, result });
                    },
                    &self.runtime,
                );
            }
            AspireCommand::Stop { op, path } => {
                let Some(tools) = self.require_tools(op.id) else {
                    return;
                };
                self.registry.set_override(&path, HostOverride::Stopping);
                self.emit_hosts();
                (self.events)(Event::OpProgress { op: op.id, fraction: None, message: "Stopping AppHost".into() });
                let tx = self.internal_tx.clone();
                self.tasks.spawn_on(
                    async move {
                        let result = hosts::stop_app_host(&tools, &path).await;
                        let _ = tx.send(Internal::StopDone { op: op.id, path, result });
                    },
                    &self.runtime,
                );
            }
            AspireCommand::Restart { op, path } => {
                let Some(tools) = self.require_tools(op.id) else {
                    return;
                };
                let is_running = self.registry.running_entry(&path).is_some();
                if is_running {
                    self.registry.set_override(&path, HostOverride::Stopping);
                    self.emit_hosts();
                    (self.events)(Event::OpProgress { op: op.id, fraction: Some(0.05), message: "Stopping AppHost".into() });
                    let tx = self.internal_tx.clone();
                    self.tasks.spawn_on(
                        async move {
                            // Proceed with start even if stop reports the AppHost already exited.
                            let _ = hosts::stop_app_host(&tools, &path).await;
                            let _ = tx.send(Internal::RestartStoppingDone { op: op.id, path });
                        },
                        &self.runtime,
                    );
                } else {
                    self.registry.set_override(&path, HostOverride::Starting);
                    self.emit_hosts();
                    let events = self.events.clone();
                    let tx = self.internal_tx.clone();
                    self.tasks.spawn_on(
                        async move {
                            let result = hosts::start_app_host(&tools, &path, op.id, &events).await;
                            let _ = tx.send(Internal::StartDone { op: op.id, path, result });
                        },
                        &self.runtime,
                    );
                }
            }
            AspireCommand::Select(path) => {
                if self.selected != path {
                    self.session = None;
                    self.selected = path;
                }
                self.reconcile_session();
            }
            AspireCommand::WatchMetric { id, seconds } => {
                self.watched_metric = id.map(|id| (id, seconds));
                if let Some(session) = &self.session {
                    let _ = session.metric_tx.send(self.watched_metric.clone());
                }
            }
            AspireCommand::Resource { op, path, resource, command } => {
                let Some(tools) = self.require_tools(op.id) else {
                    return;
                };
                let events = self.events.clone();
                self.tasks.spawn_on(
                    async move {
                        events(Event::OpProgress { op: op.id, fraction: None, message: format!("Running {command} on {resource}") });
                        let result = commands::run_resource_command(&tools, &path, &resource, &command).await.map_err(|e| e.to_string());
                        events(Event::OpFinished { op: op.id, result });
                    },
                    &self.runtime,
                );
            }
            AspireCommand::Doctor => {
                let Some(tools) = self.tools.clone() else {
                    (self.events)(Event::Notice(Notice {
                        level: NoticeLevel::Warning,
                        title: "Aspire CLI isn't available".into(),
                        detail: Some("Install the .NET 11 SDK and Aspire CLI to run diagnostics.".into()),
                    }));
                    return;
                };
                let events = self.events.clone();
                self.tasks.spawn_on(
                    async move {
                        match commands::doctor(&tools).await {
                            Ok(checks) => events(Event::Doctor(checks)),
                            Err(err) => events(Event::Notice(Notice {
                                level: NoticeLevel::Error,
                                title: "Aspire doctor failed".into(),
                                detail: Some(err.to_string()),
                            })),
                        }
                    },
                    &self.runtime,
                );
            }
            AspireCommand::LoadIntegrations { path } => {
                let Some(tools) = self.tools.clone() else {
                    return;
                };
                let events = self.events.clone();
                self.tasks.spawn_on(
                    async move {
                        match commands::load_integrations(&tools, &path).await {
                            Ok(list) => events(Event::Integrations(list)),
                            Err(err) => events(Event::Notice(Notice {
                                level: NoticeLevel::Error,
                                title: "Couldn't load integrations".into(),
                                detail: Some(err.to_string()),
                            })),
                        }
                    },
                    &self.runtime,
                );
            }
            AspireCommand::AddIntegration { op, path, package, version } => {
                let Some(tools) = self.require_tools(op.id) else {
                    return;
                };
                let events = self.events.clone();
                self.tasks.spawn_on(
                    async move {
                        events(Event::OpProgress { op: op.id, fraction: None, message: format!("Adding {package}") });
                        let result = commands::add_integration(&tools, &path, &package, &version).await.map_err(|e| e.to_string());
                        events(Event::OpFinished { op: op.id, result });
                    },
                    &self.runtime,
                );
            }
            AspireCommand::NewProject { op, template, name, folder } => {
                let Some(tools) = self.require_tools(op.id) else {
                    return;
                };
                let events = self.events.clone();
                self.tasks.spawn_on(
                    async move {
                        events(Event::OpProgress { op: op.id, fraction: Some(0.25), message: format!("Creating {name}") });
                        match new_project::create_project(&tools, &template, &name, &folder).await {
                            Ok(dest) => {
                                events(Event::OpProgress { op: op.id, fraction: Some(0.85), message: "Finding AppHost".into() });
                                let dest_for_scan = dest.clone();
                                let found = tokio::task::spawn_blocking(move || discovery::discover(&dest_for_scan))
                                    .await
                                    .ok()
                                    .and_then(Result::ok)
                                    .unwrap_or_default();
                                if !found.is_empty() {
                                    events(Event::Discovered { folder: dest.to_string_lossy().into_owned(), paths: found.clone() });
                                }
                                let detail = found.into_iter().next().unwrap_or_else(|| dest.to_string_lossy().into_owned());
                                events(Event::OpFinished { op: op.id, result: Ok(Some(format!("Created {detail}"))) });
                            }
                            Err(err) => {
                                events(Event::OpFinished { op: op.id, result: Err(err.to_string()) });
                            }
                        }
                    },
                    &self.runtime,
                );
            }
            AspireCommand::Export { op, path, output } => {
                let Some(tools) = self.require_tools(op.id) else {
                    return;
                };
                let events = self.events.clone();
                self.tasks.spawn_on(
                    async move {
                        events(Event::OpProgress { op: op.id, fraction: None, message: "Exporting telemetry".into() });
                        let result = commands::export_telemetry(&tools, &path, &output).await.map_err(|e| e.to_string());
                        events(Event::OpFinished { op: op.id, result });
                    },
                    &self.runtime,
                );
            }
        }
    }

    fn require_tools(&self, op: OpId) -> Option<ToolEnv> {
        if let Some(tools) = &self.tools {
            return Some(tools.clone());
        }
        (self.events)(Event::OpFinished { op, result: Err("Install the .NET 11 SDK and Aspire CLI before running this action.".into()) });
        None
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::time::Duration;

    use innovate_core::Op;

    use super::*;

    fn stub_tools(dir: &std::path::Path) -> ToolEnv {
        ToolEnv {
            aspire_bin: dir.join("missing-aspire"),
            dotnet_bin: dir.join("missing-dotnet"),
            dotnet_root: dir.to_path_buf(),
            path_env: OsString::from(dir.as_os_str()),
            cli_version: "13.6.0".into(),
            sdk_version: "11.0.101".into(),
        }
    }

    #[test]
    fn a_dropped_gate_lets_nothing_more_through() {
        let seen = Arc::new(Mutex::new(0));
        let count = seen.clone();
        let gate = Gate::new(Arc::new(move |_| *count.lock().expect("lock") += 1));
        let late = gate.sink.clone();
        late(Event::AppHosts(Vec::new()));
        drop(gate);
        late(Event::AppHosts(Vec::new()));
        assert_eq!(*seen.lock().expect("lock"), 1);
    }

    #[tokio::test]
    async fn new_run_emits_empty_resets_immediately_and_same_run_update_does_not() {
        let dir = tempfile::tempdir().expect("tempdir");
        let events_log: Arc<Mutex<Vec<Event>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_ref = events_log.clone();
        let sink: EventSink = Arc::new(move |ev| {
            sink_ref.lock().expect("lock").push(ev);
        });

        let mut backend = Backend::new(Handle::current(), sink);
        backend.tools = Some(stub_tools(dir.path()));
        let path = "/src/Shop/Shop.AppHost/Shop.AppHost.csproj".to_owned();
        backend.handle_command(AspireCommand::Select(Some(path.clone())));

        let count_resets = || {
            let guard = events_log.lock().expect("lock");
            let console = guard
                .iter()
                .filter(|e| matches!(e, Event::ConsoleLines { source: LogSource::AppHost(p), reset: true, lines } if p == &path && lines.is_empty()))
                .count();
            let logs = guard
                .iter()
                .filter(|e| matches!(e, Event::Logs { path: p, reset: true, entries } if p == &path && entries.is_empty()))
                .count();
            let spans = guard
                .iter()
                .filter(|e| matches!(e, Event::Spans { path: p, reset: true, spans } if p == &path && spans.is_empty()))
                .count();
            (console, logs, spans)
        };

        // Run 1 starts: empty reset batches arrive immediately even though streams are silent.
        backend.handle_internal(Internal::Ps(PsUpdate::Single(PsEntry {
            app_host_path: path.clone(),
            app_host_pid: Some(1001),
            status: Some("running".into()),
            dashboard_url: Some("https://localhost:17143".into()),
            ..PsEntry::default()
        })));
        assert_eq!(count_resets(), (1, 1, 1));

        // Same run update (reconnect / ps refresh): must NOT clear anything.
        backend.handle_internal(Internal::Ps(PsUpdate::Single(PsEntry {
            app_host_path: path.clone(),
            app_host_pid: Some(1001),
            status: Some("running".into()),
            sdk_version: Some("17.0.2".into()),
            dashboard_url: Some("https://localhost:17143".into()),
            ..PsEntry::default()
        })));
        assert_eq!(count_resets(), (1, 1, 1));

        // Run 2 starts (restart with a new PID): fresh empty reset batches clear old records.
        backend.handle_internal(Internal::Ps(PsUpdate::Single(PsEntry {
            app_host_path: path.clone(),
            app_host_pid: Some(2002),
            status: Some("running".into()),
            dashboard_url: Some("https://localhost:17144".into()),
            ..PsEntry::default()
        })));
        assert_eq!(count_resets(), (2, 2, 2));

        backend.session = None;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shutdown_cancels_inflight_start_and_kills_child_cli_process() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let project = dir.path().join("Shop.AppHost.csproj");
        std::fs::write(&project, "<Project />").expect("write project");
        let pid_file = dir.path().join("dotnet.pid");
        let finished_marker = dir.path().join("restore_finished");
        let aspire_marker = dir.path().join("aspire_invoked");

        let fake_dotnet = dir.path().join("dotnet");
        std::fs::write(
            &fake_dotnet,
            format!("#!/bin/sh\necho $$ > \"{}\"\nsleep 30\ntouch \"{}\"\n", pid_file.display(), finished_marker.display()),
        )
        .expect("write fake dotnet");
        std::fs::set_permissions(&fake_dotnet, std::fs::Permissions::from_mode(0o755)).expect("chmod dotnet");

        let fake_aspire = dir.path().join("aspire");
        std::fs::write(&fake_aspire, format!("#!/bin/sh\ntouch \"{}\"\n", aspire_marker.display())).expect("write fake aspire");
        std::fs::set_permissions(&fake_aspire, std::fs::Permissions::from_mode(0o755)).expect("chmod aspire");

        let sink: EventSink = Arc::new(|_| {});
        let mut backend = Backend::new(Handle::current(), sink);
        backend.tools = Some(ToolEnv {
            aspire_bin: fake_aspire,
            dotnet_bin: fake_dotnet,
            dotnet_root: dir.path().to_path_buf(),
            path_env: std::env::var_os("PATH").unwrap_or_default(),
            cli_version: "13.6.0".into(),
            sdk_version: "11.0.101".into(),
        });

        let (tx, mut rx) = unbounded_channel();
        let backend_task = tokio::spawn(async move {
            backend.run_loop(&mut rx).await;
        });

        tx.send(AspireCommand::Start {
            op: Op { id: OpId(1), key: "shop".into(), title: "Starting Shop".into() },
            path: project.to_string_lossy().into_owned(),
        })
        .expect("send start");

        // Wait until the child `dotnet restore` script has started and written its PID.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let child_pid: String = loop {
            if let Ok(text) = std::fs::read_to_string(&pid_file)
                && !text.trim().is_empty()
            {
                break text.trim().to_owned();
            }
            assert!(tokio::time::Instant::now() < deadline, "timed out waiting for child dotnet process");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };

        // Shut down the backend by dropping the sender while restore is still running.
        drop(tx);
        tokio::time::timeout(Duration::from_secs(3), backend_task).await.expect("backend exits").expect("join");

        // Confirm the child process was killed promptly and never launched `aspire start`.
        let kill_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let alive = std::process::Command::new("kill")
                .args(["-0", &child_pid])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if !alive {
                break;
            }
            assert!(tokio::time::Instant::now() < kill_deadline, "child CLI process {child_pid} survived shutdown");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(!finished_marker.exists(), "restore should have been cancelled");
        assert!(!aspire_marker.exists(), "aspire start must not run after backend shutdown");
    }
}
