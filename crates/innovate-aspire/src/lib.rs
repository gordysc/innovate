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

use innovate_core::aspire::ToolStatus;
use innovate_core::telemetry::InstrumentId;
use innovate_core::{AspireCommand, Event, EventSink, Notice, NoticeLevel, OpId};
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use tokio::task::JoinHandle;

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

        let resources_task =
            TaskGuard(runtime.spawn(resources::watch_resources(tools.clone(), path.clone(), events.clone(), dashboard_tx)));

        let console_task = TaskGuard(runtime.spawn(console::watch_console(tools, path.clone(), events.clone(), true)));

        let telemetry_task =
            TaskGuard(runtime.spawn(supervise_telemetry(runtime.clone(), path.clone(), dashboard_rx.clone(), events.clone())));

        let metrics_task = TaskGuard(runtime.spawn(metrics::watch_metrics(path.clone(), dashboard_rx, metric_rx, events, None)));

        Self { path, canonical, run, metric_tx, _tasks: vec![resources_task, console_task, telemetry_task, metrics_task] }
    }
}

async fn supervise_telemetry(runtime: Handle, path: String, mut dashboard_rx: watch::Receiver<Option<DashboardInfo>>, events: EventSink) {
    let mut current_info: Option<DashboardInfo> = None;
    let mut active_streams: Vec<TaskGuard> = Vec::new();

    loop {
        let info = dashboard_rx.borrow_and_update().clone();
        if let Some(info) = info {
            let changed = current_info.as_ref().is_none_or(|prev| {
                prev.base_url != info.base_url || prev.api_key != info.api_key || prev.resource_name != info.resource_name
            });
            if changed {
                active_streams.clear();
                current_info = Some(info.clone());
                let logs = TaskGuard(runtime.spawn(telemetry::watch_logs(path.clone(), info.clone(), events.clone(), true)));
                let spans = TaskGuard(runtime.spawn(telemetry::watch_spans(path.clone(), info, events.clone(), true)));
                active_streams = vec![logs, spans];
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
        }
    }

    async fn run(&mut self, mut commands: UnboundedReceiver<AspireCommand>) {
        let Some(mut internal_rx) = self.internal_rx.take() else {
            return;
        };

        self.begin_tool_detection();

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
            }
        }

        // Explicitly drop watchers and streams before exiting.
        self.session = None;
        self.ps_task = None;
    }

    fn begin_tool_detection(&mut self) {
        (self.events)(Event::Tools(ToolStatus::Checking));
        let tx = self.internal_tx.clone();
        self.runtime.spawn(async move {
            let res = tools::detect().await;
            let _ = tx.send(Internal::ToolsDetected(res));
        });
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
                self.runtime.spawn(async move {
                    let result = hosts::start_app_host(&tools, &path, op, &events).await;
                    let _ = tx.send(Internal::StartDone { op, path, result });
                });
            }
        }
    }

    fn start_ps_watcher(&mut self, tools: ToolEnv) {
        let (ps_tx, mut ps_rx) = unbounded_channel();
        let internal_tx = self.internal_tx.clone();
        self.runtime.spawn(async move {
            while let Some(update) = ps_rx.recv().await {
                if internal_tx.send(Internal::Ps(update)).is_err() {
                    break;
                }
            }
        });
        self.ps_task = Some(TaskGuard(self.runtime.spawn(hosts::watch_ps(tools, ps_tx))));
    }

    fn refresh_ps_once(&self) {
        let Some(tools) = self.tools.clone() else {
            return;
        };
        let tx = self.internal_tx.clone();
        self.runtime.spawn(async move {
            if let Ok(snapshot) = hosts::fetch_ps_snapshot(&tools).await {
                let _ = tx.send(Internal::Ps(PsUpdate::Snapshot(snapshot)));
            }
        });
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
                self.runtime.spawn(async move {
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
                });
            }
            AspireCommand::Start { op, path } => {
                let Some(tools) = self.require_tools(op.id) else {
                    return;
                };
                self.registry.set_override(&path, HostOverride::Starting);
                self.emit_hosts();
                let events = self.events.clone();
                let tx = self.internal_tx.clone();
                self.runtime.spawn(async move {
                    let result = hosts::start_app_host(&tools, &path, op.id, &events).await;
                    let _ = tx.send(Internal::StartDone { op: op.id, path, result });
                });
            }
            AspireCommand::Stop { op, path } => {
                let Some(tools) = self.require_tools(op.id) else {
                    return;
                };
                self.registry.set_override(&path, HostOverride::Stopping);
                self.emit_hosts();
                (self.events)(Event::OpProgress { op: op.id, fraction: None, message: "Stopping AppHost".into() });
                let tx = self.internal_tx.clone();
                self.runtime.spawn(async move {
                    let result = hosts::stop_app_host(&tools, &path).await;
                    let _ = tx.send(Internal::StopDone { op: op.id, path, result });
                });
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
                    self.runtime.spawn(async move {
                        // Proceed with start even if stop reports the AppHost already exited.
                        let _ = hosts::stop_app_host(&tools, &path).await;
                        let _ = tx.send(Internal::RestartStoppingDone { op: op.id, path });
                    });
                } else {
                    self.registry.set_override(&path, HostOverride::Starting);
                    self.emit_hosts();
                    let events = self.events.clone();
                    let tx = self.internal_tx.clone();
                    self.runtime.spawn(async move {
                        let result = hosts::start_app_host(&tools, &path, op.id, &events).await;
                        let _ = tx.send(Internal::StartDone { op: op.id, path, result });
                    });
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
                self.runtime.spawn(async move {
                    events(Event::OpProgress { op: op.id, fraction: None, message: format!("Running {command} on {resource}") });
                    let result = commands::run_resource_command(&tools, &path, &resource, &command).await.map_err(|e| e.to_string());
                    events(Event::OpFinished { op: op.id, result });
                });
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
                self.runtime.spawn(async move {
                    match commands::doctor(&tools).await {
                        Ok(checks) => events(Event::Doctor(checks)),
                        Err(err) => events(Event::Notice(Notice {
                            level: NoticeLevel::Error,
                            title: "Aspire doctor failed".into(),
                            detail: Some(err.to_string()),
                        })),
                    }
                });
            }
            AspireCommand::LoadIntegrations { path } => {
                let Some(tools) = self.tools.clone() else {
                    return;
                };
                let events = self.events.clone();
                self.runtime.spawn(async move {
                    match commands::load_integrations(&tools, &path).await {
                        Ok(list) => events(Event::Integrations(list)),
                        Err(err) => events(Event::Notice(Notice {
                            level: NoticeLevel::Error,
                            title: "Couldn't load integrations".into(),
                            detail: Some(err.to_string()),
                        })),
                    }
                });
            }
            AspireCommand::AddIntegration { op, path, package, version } => {
                let Some(tools) = self.require_tools(op.id) else {
                    return;
                };
                let events = self.events.clone();
                self.runtime.spawn(async move {
                    events(Event::OpProgress { op: op.id, fraction: None, message: format!("Adding {package}") });
                    let result = commands::add_integration(&tools, &path, &package, &version).await.map_err(|e| e.to_string());
                    events(Event::OpFinished { op: op.id, result });
                });
            }
            AspireCommand::NewProject { op, template, name, folder } => {
                let Some(tools) = self.require_tools(op.id) else {
                    return;
                };
                let events = self.events.clone();
                self.runtime.spawn(async move {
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
                });
            }
            AspireCommand::Export { op, path, output } => {
                let Some(tools) = self.require_tools(op.id) else {
                    return;
                };
                let events = self.events.clone();
                self.runtime.spawn(async move {
                    events(Event::OpProgress { op: op.id, fraction: None, message: "Exporting telemetry".into() });
                    let result = commands::export_telemetry(&tools, &path, &output).await.map_err(|e| e.to_string());
                    events(Event::OpFinished { op: op.id, result });
                });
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
