//! Everything the window shows, and how it changes.
//!
//! One rule keeps this simple: after anything changes, [`App::changed`] runs. It recomputes the
//! current page's derived rows and tells the backends what's worth streaming. Event handlers call
//! [`App::changed`] last; [`App::apply`], [`App::navigate`] and [`App::start`] do it themselves.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use innovate_core::aspire::{AppHost, AppHostState, Condition, DoctorCheck, Integration, Resource, ToolStatus};
use innovate_core::docker::{
    ComposeProject, Container, ContainerDetails, ContainerState, DiskUsage, EngineEvent, EngineStatus, Image, ImageDetails, Network,
    StatsSample, Volume,
};
use innovate_core::settings::{Appearance, Settings};
use innovate_core::telemetry::{Instrument, InstrumentId, LogEntry, MetricData, Severity, Span, Trace};
use innovate_core::{AspireCommand, Command, DockerCommand, Event, EventSink, LogSource, Notice, NoticeLevel, Op, OpId};
use jiff::Timestamp;
use rune::{ColorScheme, FileDialogOptions, Tx};
use rune_kit::shell::PaneState;

use crate::backend::Backend;
use crate::console::Console;
use crate::pages::{self, Pages};
use crate::store;
use crate::ui::chart::{Glide, Timeline};
use crate::ui::dialogs::Confirm;
use crate::ui::palette::Palette;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Route {
    #[default]
    Overview,
    Projects,
    Resources,
    Console,
    Logs,
    Traces,
    Metrics,
    Containers,
    Compose,
    Images,
    Volumes,
    Networks,
    Settings,
}

impl Route {
    pub const ALL: [Route; 13] = [
        Self::Overview,
        Self::Projects,
        Self::Resources,
        Self::Console,
        Self::Logs,
        Self::Traces,
        Self::Metrics,
        Self::Containers,
        Self::Compose,
        Self::Images,
        Self::Volumes,
        Self::Networks,
        Self::Settings,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Projects => "AppHosts",
            Self::Resources => "Resources",
            Self::Console => "Console",
            Self::Logs => "Structured logs",
            Self::Traces => "Traces",
            Self::Metrics => "Metrics",
            Self::Containers => "Containers",
            Self::Compose => "Compose",
            Self::Images => "Images",
            Self::Volumes => "Volumes",
            Self::Networks => "Networks",
            Self::Settings => "Settings",
        }
    }
}

/// What the Docker engine has told us.
#[derive(Default)]
pub struct Docker {
    pub engine: EngineStatus,
    /// False until the first container list arrives, so pages can tell loading from empty.
    pub loaded: bool,
    pub containers: Vec<Container>,
    /// Derived from `containers`.
    pub projects: Vec<ComposeProject>,
    pub images: Vec<Image>,
    pub volumes: Vec<Volume>,
    pub networks: Vec<Network>,
    pub disk: Option<DiskUsage>,
    /// Recent samples by container ID, oldest first. Running containers only.
    pub stats: HashMap<String, VecDeque<StatsSample>>,
    /// The time that charts of `stats` cover.
    pub timeline: Timeline,
    /// Newest first.
    pub events: VecDeque<EngineEvent>,
    /// The last container inspected.
    pub container_details: Option<Box<ContainerDetails>>,
    /// The last image inspected.
    pub image_details: Option<Box<ImageDetails>>,
}

impl Docker {
    /// Two minutes of one-second samples, and a few to glide out of view.
    pub const MAX_SAMPLES: usize = 130;
    const MAX_EVENTS: usize = 200;

    pub fn container(&self, id: &str) -> Option<&Container> {
        self.containers.iter().find(|c| c.id == id)
    }

    pub fn running(&self) -> usize {
        self.containers.iter().filter(|c| c.state == ContainerState::Running).count()
    }

    pub fn latest_stats(&self, id: &str) -> Option<&StatsSample> {
        self.stats.get(id)?.back()
    }

    pub fn details(&self, id: &str) -> Option<&ContainerDetails> {
        self.container_details.as_deref().filter(|d| d.id == id)
    }
}

/// What Aspire has told us. Resources and telemetry belong to the selected AppHost only.
#[derive(Default)]
pub struct Aspire {
    pub tools: ToolStatus,
    /// False until the first AppHost list arrives.
    pub loaded: bool,
    pub app_hosts: Vec<AppHost>,
    /// The path of the AppHost every Aspire page shows.
    pub selected: Option<String>,
    pub resources: Vec<Resource>,
    /// Structured logs, oldest first, with IDs that only grow. Entries come and go only through
    /// [`Event::Logs`] and [`Self::clear_logs`], which keep `error_ids` in step.
    pub logs: VecDeque<LogEntry>,
    /// Which of them are errors, so that asking doesn't mean going through them all.
    error_ids: VecDeque<u64>,
    /// Newest first.
    pub traces: Vec<Trace>,
    /// Grows whenever spans arrive, since a span can change without changing any count.
    pub traces_revision: u64,
    pub instruments: Vec<Instrument>,
    pub metric: Option<MetricData>,
    /// Why logs and traces can't be read.
    pub telemetry_error: Option<String>,
    /// Why metrics can't be read, when only they can't.
    pub metrics_error: Option<String>,
    pub doctor: Option<Vec<DoctorCheck>>,
    pub integrations: Vec<Integration>,
    /// Folders searched, and the AppHosts found in each.
    pub discovered: BTreeMap<String, Vec<String>>,
}

impl Aspire {
    /// As many as Aspire's own dashboard keeps.
    pub const MAX_LOGS: usize = 10_000;
    pub const MAX_TRACES: usize = 10_000;

    pub fn selected_host(&self) -> Option<&AppHost> {
        let path = self.selected.as_deref()?;
        self.app_hosts.iter().find(|h| h.path == path)
    }

    pub fn resource(&self, name: &str) -> Option<&Resource> {
        self.resources.iter().find(|r| r.name == name)
    }

    /// The resource whose container this is.
    pub fn resource_for_container(&self, id: &str) -> Option<&Resource> {
        self.resources.iter().find(|r| r.container_id() == Some(id))
    }

    pub fn failing(&self) -> usize {
        self.resources.iter().filter(|r| !r.hidden && r.condition() == Condition::Failed).count()
    }

    pub fn error_count(&self) -> usize {
        self.error_ids.len()
    }

    /// The logs that are errors, oldest first.
    pub fn errors(&self) -> impl DoubleEndedIterator<Item = &LogEntry> {
        self.error_ids.iter().filter_map(|id| self.logs.get(self.logs.binary_search_by_key(id, |l| l.id).ok()?))
    }

    pub fn clear_logs(&mut self) {
        self.logs.clear();
        self.error_ids.clear();
    }

    fn clear_session(&mut self) {
        self.resources.clear();
        self.clear_logs();
        self.traces.clear();
        self.instruments.clear();
        self.metric = None;
        self.telemetry_error = None;
        self.metrics_error = None;
        self.integrations.clear();
    }

    fn push_logs(&mut self, entries: Vec<LogEntry>) {
        // Batches overlap when a stream reconnects, and IDs only grow.
        for entry in entries {
            if self.logs.back().is_some_and(|last| entry.id <= last.id) {
                continue;
            }
            if entry.severity >= Severity::Error {
                self.error_ids.push_back(entry.id);
            }
            self.logs.push_back(entry);
        }
        let excess = self.logs.len().saturating_sub(Self::MAX_LOGS);
        self.logs.drain(..excess);
        if let Some(oldest) = self.logs.front().map(|l| l.id) {
            self.error_ids.drain(..self.error_ids.partition_point(|id| *id < oldest));
        }
    }

    /// Adds spans to their traces, rebuilding only the traces that grew.
    fn push_spans(&mut self, spans: Vec<Span>) {
        self.traces_revision += 1;
        let mut grown: HashMap<String, Vec<Span>> = HashMap::new();
        for span in spans {
            grown.entry(span.trace_id.clone()).or_default().push(span);
        }
        self.traces.retain_mut(|trace| {
            let Some(new) = grown.get_mut(&trace.id) else { return true };
            let old = std::mem::take(&mut trace.spans).into_iter().map(|(span, _)| span);
            let kept: Vec<_> = old.filter(|o| new.iter().all(|n| n.span_id != o.span_id)).collect();
            new.extend(kept);
            false
        });
        self.traces.extend(grown.into_values().filter_map(Trace::assemble));
        self.traces.sort_by(|a, b| (b.start, &b.id).cmp(&(a.start, &a.id)));
        self.traces.truncate(Self::MAX_TRACES);
    }
}

/// An operation the backends are working on.
#[derive(Clone, Debug)]
pub struct RunningOp {
    pub op: Op,
    pub started: Instant,
    pub fraction: Option<f32>,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct ToastItem {
    pub id: u64,
    pub notice: Notice,
    pub expires: Instant,
}

/// What the backends should be streaming, given what's on screen.
///
/// Pages add to this in [`pages::watches`]; [`App::changed`] sends only the differences.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Watches {
    pub stats: bool,
    pub container_logs: Option<String>,
    /// Asked for again whenever it changes, or the container's state does.
    pub container_details: Option<(String, ContainerState)>,
    pub image_details: Option<String>,
    pub app_host: Option<String>,
    /// The instrument, and how many seconds of it.
    pub metric: Option<(InstrumentId, u32)>,
}

pub struct App {
    pub settings: Settings,
    /// Where settings are saved. `None` saves nothing, for the demo and tests.
    pub settings_path: Option<PathBuf>,
    pub backend: Backend,
    /// How background work reports back. `None` in snapshots and tests, which start none.
    pub events: Option<EventSink>,
    pub route: Route,
    pub sidebar: PaneState,
    pub inspector: PaneState,
    /// Advances each second, so ages and uptimes stay true.
    pub now: Timestamp,
    pub docker: Docker,
    pub aspire: Aspire,
    pub consoles: HashMap<LogSource, Console>,
    pub ops: BTreeMap<OpId, RunningOp>,
    pub toasts: Vec<ToastItem>,
    /// A question to answer before something destructive happens.
    pub confirm: Option<Confirm>,
    /// The running AppHost whose telemetry export dialog is open.
    pub export_host: Option<String>,
    pub palette: Palette,
    /// The sidebar's AppHost picker is open.
    pub host_menu: bool,
    pub pages: Pages,
    pub glide: Glide,
    watches: Watches,
    /// Latest normal (non-maximized, non-fullscreen) window size, written on close.
    window_size: Option<(f32, f32)>,
    next_id: u64,
}

impl App {
    pub fn new(settings: Settings, backend: Backend, now: Timestamp) -> Self {
        let mut app = Self {
            route: Route::default(),
            sidebar: PaneState::new(228.0).range(200.0, 340.0),
            inspector: PaneState::new(400.0).range(320.0, 720.0),
            now,
            docker: Docker::default(),
            aspire: Aspire { selected: settings.selected_app_host.clone(), ..Aspire::default() },
            consoles: HashMap::new(),
            ops: BTreeMap::new(),
            toasts: Vec::new(),
            confirm: None,
            export_host: None,
            palette: Palette::default(),
            host_menu: false,
            pages: Pages::default(),
            glide: Glide::default(),
            watches: Watches::default(),
            window_size: None,
            next_id: 1,
            settings,
            settings_path: None,
            events: None,
            backend,
        };
        app.backend.send(Command::Aspire(AspireCommand::SetKnown(app.settings.app_hosts.clone())));
        app.changed();
        app
    }

    /// Brings derived state and backend streams up to date. Call last in any handler that changed
    /// something; it's cheap when nothing did.
    pub fn changed(&mut self) {
        pages::sync(self);
        self.reconcile();
    }

    pub fn navigate(&mut self, route: Route) {
        self.route = route;
        self.palette.close();
        self.changed();
    }

    // Commands

    /// Starts an operation on `key`, building its command with the new [`Op`].
    pub fn start<C: Into<Command>>(&mut self, key: impl Into<String>, title: impl Into<String>, command: impl FnOnce(Op) -> C) -> OpId {
        let op = Op { id: OpId(self.id()), key: key.into(), title: title.into() };
        let id = op.id;
        self.ops.insert(id, RunningOp { op: op.clone(), started: Instant::now(), fraction: None, message: String::new() });
        self.backend.send(command(op).into());
        self.changed();
        id
    }

    pub fn send(&self, command: impl Into<Command>) {
        self.backend.send(command.into());
    }

    /// Asks first, unless the user turned confirmations off.
    pub fn ask(&mut self, confirm: Confirm) {
        if self.settings.confirm_destructive {
            self.confirm = Some(confirm);
        } else {
            (confirm.action)(self, confirm.option.is_some_and(|(_, on)| on));
        }
    }

    /// The operation running on `key`, if any.
    pub fn busy(&self, key: &str) -> Option<&RunningOp> {
        self.ops.values().find(|o| o.op.key == key)
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn reconcile(&mut self) {
        let mut want = Watches { app_host: self.aspire.selected.clone(), ..Watches::default() };
        pages::watches(self, &mut want);
        if want == self.watches {
            return;
        }
        let have = std::mem::replace(&mut self.watches, want.clone());
        if want.stats != have.stats {
            self.send(DockerCommand::WatchStats(want.stats));
        }
        if want.container_logs != have.container_logs {
            if let Some(id) = have.container_logs {
                self.consoles.remove(&LogSource::Container(id.clone()));
                self.send(DockerCommand::UnwatchLogs { id });
            }
            if let Some(id) = want.container_logs {
                self.send(DockerCommand::WatchLogs { id });
            }
        }
        if want.container_details != have.container_details
            && let Some((id, _)) = want.container_details
        {
            self.send(DockerCommand::InspectContainer { id });
        }
        if want.image_details != have.image_details
            && let Some(id) = want.image_details
        {
            self.send(DockerCommand::InspectImage { id });
        }
        if want.app_host != have.app_host {
            self.send(AspireCommand::Select(want.app_host));
        }
        if want.metric != have.metric {
            let (id, seconds) = want.metric.map_or((None, 0), |(id, seconds)| (Some(id), seconds));
            self.send(AspireCommand::WatchMetric { id, seconds });
        }
    }

    // Settings

    pub fn update_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings);
        self.save_settings();
        self.changed();
    }

    /// Remembers the window's latest logical size in memory; written on close or the next settings save.
    pub fn note_window_size(&mut self, size: (f32, f32)) {
        self.window_size = Some(size);
    }

    /// Persists the latest recorded window size if it changed since the last save.
    pub fn save_window_size(&mut self) {
        if let Some(size) = self.window_size
            && self.settings.window != Some(size)
        {
            self.settings.window = Some(size);
            self.save_settings();
        }
    }

    fn save_settings(&mut self) {
        if let Some(size) = self.window_size {
            self.settings.window = Some(size);
        }
        if let Some(path) = &self.settings_path
            && let Err(error) = store::save(path, &self.settings)
        {
            tracing::error!(%error, "could not save settings");
            self.notify(NoticeLevel::Error, "Couldn't save settings", Some(error.to_string()));
        }
    }

    pub fn set_appearance(&mut self, appearance: Appearance, tx: &mut Tx) {
        tx.set_color_scheme(color_scheme(appearance));
        self.update_settings(|s| s.appearance = appearance);
    }

    /// Shows `path` on every Aspire page, and remembers it.
    pub fn select_app_host(&mut self, path: Option<String>) {
        if path != self.aspire.selected {
            self.aspire.clear_session();
            self.consoles.retain(|source, _| matches!(source, LogSource::Container(_)));
            self.aspire.selected.clone_from(&path);
        }
        self.host_menu = false;
        self.settings.selected_app_host = path;
        self.save_settings();
        self.changed();
    }

    /// Adds an AppHost to the list and selects it.
    pub fn open_app_host(&mut self, path: &str) {
        self.settings.remember(path);
        self.send(AspireCommand::SetKnown(self.settings.app_hosts.clone()));
        self.select_app_host(Some(path.to_owned()));
    }

    pub fn forget_app_host(&mut self, path: &str) {
        self.settings.forget(path);
        self.send(AspireCommand::SetKnown(self.settings.app_hosts.clone()));
        if self.aspire.selected.as_deref() == Some(path) {
            self.select_app_host(None);
        } else {
            self.save_settings();
            self.changed();
        }
    }

    pub fn start_app_host(&mut self, path: &str) {
        self.app_host_op(path, "Starting", |op, path| AspireCommand::Start { op, path });
    }

    pub fn stop_app_host(&mut self, path: &str) {
        self.app_host_op(path, "Stopping", |op, path| AspireCommand::Stop { op, path });
    }

    pub fn restart_app_host(&mut self, path: &str) {
        self.app_host_op(path, "Restarting", |op, path| AspireCommand::Restart { op, path });
    }

    /// Opens the export dialog so the user knows the zip contains logs and environment details.
    pub fn ask_export_app_host(&mut self, path: &str) {
        self.export_host = Some(path.to_owned());
        self.changed();
    }

    /// Asks where to save a running AppHost's telemetry archive, then starts exporting.
    pub fn export_app_host(&mut self, path: &str, tx: &mut Tx) {
        let name = app_host_name(path);
        let host_path = path.to_owned();
        let options =
            FileDialogOptions { title: format!("Export {name} telemetry"), file_name: Some(export_file_name(path)), ..Default::default() }
                .filter("Zip archives", &["zip"]);
        tx.save_file(options, move |s: &mut App, result, _| match result {
            Ok(Some(dest)) => {
                s.start_export_app_host(&host_path, dest.to_string_lossy().into_owned());
            }
            Ok(None) => {}
            Err(error) => s.notify(NoticeLevel::Error, "Couldn't open the save dialog", Some(error.to_string())),
        });
    }

    pub fn start_export_app_host(&mut self, path: &str, output: String) -> OpId {
        let name = app_host_name(path);
        let host_path = path.to_owned();
        self.start(export_op_key(path), format!("Exporting {name} telemetry"), |op| AspireCommand::Export { op, path: host_path, output })
    }

    fn app_host_op(&mut self, path: &str, verb: &str, command: fn(Op, String) -> AspireCommand) {
        let title = format!("{verb} {}", app_host_name(path));
        self.start(path, title, |op| command(op, path.to_owned()));
    }

    // Notices

    pub fn notify(&mut self, level: NoticeLevel, title: impl Into<String>, detail: Option<String>) {
        let seconds = if level == NoticeLevel::Error { 15 } else { 5 };
        let id = self.id();
        self.toasts.push(ToastItem {
            id,
            notice: Notice { level, title: title.into(), detail },
            expires: Instant::now() + Duration::from_secs(seconds),
        });
        let excess = self.toasts.len().saturating_sub(4);
        self.toasts.drain(..excess);
    }

    pub fn copy(&mut self, text: impl Into<String>, what: &str, tx: &mut Tx) {
        tx.copy(text);
        self.notify(NoticeLevel::Success, format!("Copied {what}"), None);
    }

    /// Asks where to save `text`, then writes it. `what` names it in messages, such as `container logs`.
    pub fn save_log(&mut self, text: String, what: &'static str, file_name: String, tx: &mut Tx) {
        let options = FileDialogOptions { title: format!("Save {what}"), file_name: Some(file_name), ..Default::default() }
            .filter("Log files", &["log", "txt"]);
        tx.save_file(options, move |s: &mut App, result, _| match result {
            Ok(Some(path)) => s.write_file(path, text, what),
            Ok(None) => {}
            Err(error) => s.notify(NoticeLevel::Error, "Couldn't open the save dialog", Some(error.to_string())),
        });
    }

    /// Writes on its own thread: the chosen folder may be a slow disk or a network share.
    fn write_file(&mut self, path: PathBuf, text: String, what: &'static str) {
        let Some(events) = self.events.clone() else { return };
        std::thread::spawn(move || {
            let (level, title, detail) = match fs::write(&path, text) {
                Ok(()) => (NoticeLevel::Success, format!("Saved {what}"), path.display().to_string()),
                Err(error) => (NoticeLevel::Error, format!("Couldn't save {what}"), format!("{}: {error}", path.display())),
            };
            events(Event::Notice(Notice { level, title, detail: Some(detail) }));
        });
    }

    /// Opens a web address in the browser. Anything else is refused: addresses come from containers.
    pub fn open_url(&mut self, url: &str, tx: &mut Tx) {
        let web = url.starts_with("http://") || url.starts_with("https://");
        let failed = if web { tx.open_url(url).err().map(|e| e.to_string()) } else { Some(format!("{url} isn't a web address")) };
        if let Some(reason) = failed {
            self.notify(NoticeLevel::Error, "Couldn't open the link", Some(reason));
        }
    }

    // Time and events

    /// Once a second: moves the clock and drops expired toasts.
    pub fn tick(&mut self, now: Timestamp) {
        self.now = now;
        let instant = Instant::now();
        self.toasts.retain(|t| t.expires > instant);
        self.changed();
    }

    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Engine(status) => {
                if !status.is_connected() {
                    self.docker = Docker::default();
                }
                self.docker.engine = status;
            }
            Event::Containers(containers) => {
                self.docker.projects = ComposeProject::from_containers(&containers);
                let running = |id: &str| containers.iter().any(|c| c.id == id && c.state == ContainerState::Running);
                self.docker.stats.retain(|id, _| running(id));
                self.docker.containers = containers;
                self.docker.loaded = true;
            }
            Event::Images(images) => self.docker.images = images,
            Event::Volumes(volumes) => self.docker.volumes = volumes,
            Event::Networks(networks) => self.docker.networks = networks,
            Event::DiskUsage(disk) => self.docker.disk = Some(disk),
            Event::Stats(samples) => {
                for (id, sample) in samples {
                    let history = self.docker.stats.entry(id).or_default();
                    if history.len() == Docker::MAX_SAMPLES {
                        history.pop_front();
                    }
                    history.push_back(sample);
                }
                self.docker.timeline = Timeline::covering(&self.docker.stats);
            }
            Event::ContainerDetails(details) => self.docker.container_details = Some(details),
            Event::ImageDetails(details) => self.docker.image_details = Some(details),
            Event::EngineEvent(event) => {
                self.docker.events.push_front(event);
                self.docker.events.truncate(Docker::MAX_EVENTS);
            }
            Event::ExecOutput { op, text, stderr } => pages::containers::exec_output(self, op, &text, stderr),

            Event::Tools(tools) => self.aspire.tools = tools,
            Event::AppHosts(hosts) => self.app_hosts(hosts),
            Event::Discovered { folder, paths } => pages::projects::discovered(self, folder, paths),
            Event::Doctor(checks) => self.aspire.doctor = Some(checks),
            Event::Integrations(integrations) => self.aspire.integrations = integrations,
            // Streams outlive a change of selection for a moment, so late events are dropped.
            Event::Resources { path, resources } if self.is_selected(&path) => self.aspire.resources = resources,
            Event::Logs { path, reset, entries } if self.is_selected(&path) => {
                if reset {
                    self.aspire.clear_logs();
                }
                self.aspire.telemetry_error = None;
                self.aspire.push_logs(entries);
            }
            Event::Spans { path, reset, spans } if self.is_selected(&path) => {
                if reset {
                    self.aspire.traces.clear();
                }
                self.aspire.telemetry_error = None;
                self.aspire.push_spans(spans);
            }
            Event::Instruments { path, instruments } if self.is_selected(&path) => {
                self.aspire.metrics_error = None;
                self.aspire.instruments = instruments;
            }
            Event::Metric { path, data } if self.is_selected(&path) => {
                self.aspire.metrics_error = None;
                self.aspire.metric = Some(data);
            }
            Event::MetricsUnavailable { path, reason } if self.is_selected(&path) => self.aspire.metrics_error = Some(reason),
            Event::TelemetryUnavailable { path, reason } if self.is_selected(&path) => self.aspire.telemetry_error = Some(reason),
            Event::Resources { .. }
            | Event::Logs { .. }
            | Event::Spans { .. }
            | Event::Instruments { .. }
            | Event::Metric { .. }
            | Event::MetricsUnavailable { .. }
            | Event::TelemetryUnavailable { .. } => return,

            Event::ConsoleLines { source, reset, lines } => {
                let wanted = match &source {
                    LogSource::Container(id) => self.watches.container_logs.as_ref() == Some(id),
                    LogSource::AppHost(path) => self.is_selected(path),
                };
                if !wanted {
                    return;
                }
                let console = self.consoles.entry(source).or_default();
                if reset {
                    console.clear();
                }
                console.push(lines);
            }

            Event::OpProgress { op, fraction, message } => {
                if let Some(running) = self.ops.get_mut(&op) {
                    running.fraction = fraction;
                    running.message = message;
                }
            }
            Event::OpFinished { op, result } => self.finished(op, result),
            Event::Notice(Notice { level, title, detail }) => self.notify(level, title, detail),
        }
        self.changed();
    }

    fn is_selected(&self, path: &str) -> bool {
        self.aspire.selected.as_deref() == Some(path)
    }

    fn app_hosts(&mut self, hosts: Vec<AppHost>) {
        self.aspire.app_hosts = hosts;
        self.aspire.loaded = true;
        // Nothing chosen yet, or the choice is gone: show whatever is running.
        if self.aspire.selected_host().is_none() {
            let running = self.aspire.app_hosts.iter().find(|h| h.state == AppHostState::Running);
            if let Some(path) = running.map(|h| h.path.clone()) {
                self.select_app_host(Some(path));
            }
        }
    }

    fn finished(&mut self, id: OpId, result: Result<Option<String>, String>) {
        let Some(RunningOp { op, started, .. }) = self.ops.remove(&id) else { return };
        if pages::finished(self, id, &result) {
            return;
        }
        match result {
            Err(error) => self.notify(NoticeLevel::Error, format!("{} failed", op.title), Some(error)),
            // The row itself shows a quick change, so only slow ones and those with news are announced.
            Ok(detail) if detail.is_some() || started.elapsed() > Duration::from_secs(3) => {
                self.notify(NoticeLevel::Success, format!("{}: done", op.title), detail);
            }
            Ok(_) => {}
        }
    }
}

pub fn color_scheme(appearance: Appearance) -> ColorScheme {
    match appearance {
        Appearance::System => ColorScheme::System,
        Appearance::Light => ColorScheme::Light,
        Appearance::Dark => ColorScheme::Dark,
    }
}

/// `Shop` for `/src/Shop/Shop.AppHost/Shop.AppHost.csproj`.
pub fn app_host_name(path: &str) -> String {
    AppHost { path: path.to_owned(), ..AppHost::default() }.name().to_owned()
}

pub fn export_op_key(path: &str) -> String {
    format!("export:{path}")
}

/// Suggested zip name for an AppHost export, such as `Shop-telemetry.zip`.
pub fn export_file_name(path: &str) -> String {
    let raw = app_host_name(path);
    let clean: String = raw.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' }).collect();
    let stem = clean.trim_matches(['-', '.']);
    if stem.is_empty() { "apphost-telemetry.zip".to_owned() } else { format!("{stem}-telemetry.zip") }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};

    use innovate_core::docker::Owner;
    use innovate_core::{LogLine, aspire};

    use super::*;

    fn app() -> (App, Receiver<Command>) {
        let (tx, rx) = channel();
        let app = App::new(Settings::default(), Backend::Channel(tx), Timestamp::UNIX_EPOCH);
        while rx.try_recv().is_ok() {}
        (app, rx)
    }

    fn container(id: &str, state: ContainerState) -> Container {
        Container { id: id.into(), name: id.into(), state, owner: Owner::None, ..Container::default() }
    }

    fn span(trace: &str, id: &str, parent: Option<&str>, start: i64) -> Span {
        Span {
            trace_id: trace.into(),
            span_id: id.into(),
            parent_id: parent.map(Into::into),
            start: Timestamp::from_second(start).expect("in range"),
            end: Timestamp::from_second(start + 1).expect("in range"),
            ..Span::default()
        }
    }

    #[test]
    fn an_operation_marks_its_row_busy_until_it_finishes() {
        let (mut app, rx) = app();
        let id = app.start("abc", "Stopping abc", |op| DockerCommand::Stop { op, id: "abc".into() });
        assert!(app.busy("abc").is_some());
        assert!(matches!(rx.try_recv(), Ok(Command::Docker(DockerCommand::Stop { .. }))));

        app.apply(Event::OpFinished { op: id, result: Err("no such container".into()) });
        assert!(app.busy("abc").is_none());
        assert_eq!(app.toasts[0].notice.title, "Stopping abc failed");
    }

    #[test]
    fn stats_are_sampled_only_where_they_show() {
        let (mut app, rx) = app();
        app.navigate(Route::Settings);
        while rx.try_recv().is_ok() {}
        app.navigate(Route::Containers);
        assert!(matches!(rx.try_recv(), Ok(Command::Docker(DockerCommand::WatchStats(true)))));
        app.changed();
        assert!(rx.try_recv().is_err(), "nothing changed, so nothing is sent");
        app.navigate(Route::Settings);
        assert!(matches!(rx.try_recv(), Ok(Command::Docker(DockerCommand::WatchStats(false)))));
    }

    #[test]
    fn stats_go_when_a_container_stops() {
        let (mut app, _rx) = app();
        app.apply(Event::Containers(vec![container("a", ContainerState::Running)]));
        app.apply(Event::Stats(vec![("a".into(), StatsSample::default())]));
        assert!(app.docker.latest_stats("a").is_some());
        app.apply(Event::Containers(vec![container("a", ContainerState::Exited)]));
        assert!(app.docker.latest_stats("a").is_none());
    }

    #[test]
    fn events_for_another_app_host_are_dropped() {
        let (mut app, _rx) = app();
        app.select_app_host(Some("/a".into()));
        let lines = || vec![LogLine { text: "hi".into(), ..LogLine::default() }];
        app.apply(Event::Resources { path: "/b".into(), resources: vec![aspire::Resource::default()] });
        app.apply(Event::ConsoleLines { source: LogSource::AppHost("/b".into()), reset: false, lines: lines() });
        assert!(app.aspire.resources.is_empty() && app.consoles.is_empty());
        app.apply(Event::ConsoleLines { source: LogSource::AppHost("/a".into()), reset: false, lines: lines() });
        assert_eq!(app.consoles.len(), 1);
    }

    #[test]
    fn a_running_app_host_is_selected_when_nothing_else_is() {
        let (mut app, rx) = app();
        let host = |path: &str, state| AppHost { path: path.into(), state, ..AppHost::default() };
        app.apply(Event::AppHosts(vec![host("/idle", AppHostState::Stopped), host("/live", AppHostState::Running)]));
        assert_eq!(app.aspire.selected.as_deref(), Some("/live"));
        assert!(rx.try_iter().any(|c| matches!(c, Command::Aspire(AspireCommand::Select(Some(p))) if p == "/live")));
    }

    #[test]
    fn late_spans_join_their_trace_and_repeats_do_not_double_it() {
        let mut aspire = Aspire::default();
        aspire.push_spans(vec![span("t1", "child", Some("root"), 2), span("t2", "only", None, 9)]);
        aspire.push_spans(vec![span("t1", "root", None, 1), span("t1", "child", Some("root"), 2)]);
        assert_eq!(aspire.traces.iter().map(|t| (t.id.as_str(), t.spans.len())).collect::<Vec<_>>(), [("t2", 1), ("t1", 2)]);
    }

    #[test]
    fn overlapping_log_batches_do_not_repeat() {
        let mut aspire = Aspire::default();
        let log = |id| LogEntry { id, ..LogEntry::default() };
        aspire.push_logs(vec![log(1), log(2)]);
        aspire.push_logs(vec![log(2), log(3)]);
        assert_eq!(aspire.logs.iter().map(|l| l.id).collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn errors_leave_with_the_logs_they_are_in() {
        let mut aspire = Aspire::default();
        let log = |id| LogEntry { id, severity: if id % 4 == 0 { Severity::Error } else { Severity::Information }, ..LogEntry::default() };
        let most = Aspire::MAX_LOGS as u64;
        aspire.push_logs((1..=most).map(log).collect());
        aspire.push_logs((most - 2..=most + 6).map(log).collect());
        assert_eq!(aspire.errors().next().map(|l| l.id), Some(8));
        assert_eq!(aspire.errors().next_back().map(|l| l.id), Some(most + 4));
        assert_eq!(aspire.error_count(), aspire.logs.iter().filter(|l| l.severity >= Severity::Error).count());
        aspire.clear_logs();
        assert_eq!((aspire.error_count(), aspire.errors().count()), (0, 0));
    }

    #[test]
    fn losing_the_engine_clears_what_it_told_us() {
        let (mut app, _rx) = app();
        app.apply(Event::Containers(vec![container("a", ContainerState::Running)]));
        app.apply(Event::Engine(EngineStatus::Unavailable { error: "refused".into(), hint: "start it".into() }));
        assert!(app.docker.containers.is_empty() && !app.docker.loaded);
    }

    #[test]
    fn window_size_is_not_written_on_resize_and_saves_once_on_close() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");

        let (mut app, _rx) = app();
        app.settings_path = Some(path.clone());

        app.note_window_size((1400.0, 900.0));
        app.note_window_size((1440.0, 920.0));
        assert!(!path.exists(), "resizing must not write settings.json");

        app.save_window_size();
        assert_eq!(store::load(&path).window, Some((1440.0, 920.0)));

        // Calling save_window_size again with no change does not rewrite the file.
        std::fs::remove_file(&path).expect("remove");
        app.save_window_size();
        assert!(!path.exists(), "unchanged size must not rewrite settings.json");

        // Demo/snapshot apps have no settings_path and never write.
        let (mut demo_app, _rx) = app_without_path();
        demo_app.note_window_size((1500.0, 950.0));
        demo_app.save_window_size();
        assert_eq!(demo_app.settings.window, Some((1500.0, 950.0)));
    }

    fn app_without_path() -> (App, Receiver<Command>) {
        let (app, rx) = app();
        assert!(app.settings_path.is_none());
        (app, rx)
    }

    #[test]
    fn export_app_host_suggests_zip_name_and_sends_command() {
        assert_eq!(export_file_name("/src/Shop/Shop.AppHost/Shop.AppHost.csproj"), "Shop-telemetry.zip");
        assert_eq!(export_file_name("/src/My App/My App.AppHost.csproj"), "My-App-telemetry.zip");

        let (mut app, rx) = app();
        let host = "/src/Shop/Shop.AppHost/Shop.AppHost.csproj";
        let op = app.start_export_app_host(host, "/tmp/Shop-telemetry.zip".into());
        assert!(app.busy(&export_op_key(host)).is_some());
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Aspire(AspireCommand::Export { path, output, .. }))
                if path == host && output == "/tmp/Shop-telemetry.zip"
        ));

        app.apply(Event::OpFinished { op, result: Ok(Some("Exported to /tmp/Shop-telemetry.zip".into())) });
        assert!(app.busy(&export_op_key(host)).is_none());
        assert_eq!(app.toasts.last().map(|t| t.notice.title.as_str()), Some("Exporting Shop telemetry: done"));
    }
}
