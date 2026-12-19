//! What crosses between the UI and the backends.
//!
//! The UI sends a [`Command`] and forgets it. Backends answer with [`Event`]s, which always carry
//! whole, current data (a full container list, not a delta), so a missed or repeated event can't
//! corrupt the UI. Anything the user is waiting on carries an [`OpId`] and ends in exactly one
//! [`Event::OpFinished`].

use std::sync::Arc;

use jiff::Timestamp;

use crate::aspire::{AppHost, DoctorCheck, Integration, Resource, ToolStatus};
use crate::docker::{
    Container, ContainerDetails, DiskUsage, EngineEvent, EngineStatus, Image, ImageDetails, Network, RunSpec, StatsSample, Volume,
};
use crate::telemetry::{Instrument, InstrumentId, LogEntry, MetricData, Span};

/// Delivers backend events to whoever is listening. Called from any thread.
pub type EventSink = Arc<dyn Fn(Event) + Send + Sync>;

/// Identifies one user-started operation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OpId(pub u64);

/// An operation the user started: `key` says what it acts on, so the UI can show that row busy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Op {
    pub id: OpId,
    /// A container ID, volume name, AppHost path…
    pub key: String,
    /// What to tell the user while it runs, such as `Stopping cache`.
    pub title: String,
}

/// Where a stream of console lines comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LogSource {
    /// A Docker container, by ID.
    Container(String),
    /// Every resource of an AppHost, by path. Each line names its resource.
    AppHost(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LogLine {
    pub at: Option<Timestamp>,
    /// The resource that wrote it, for [`LogSource::AppHost`].
    pub resource: Option<String>,
    /// May hold ANSI colour codes. Never ends in a newline.
    pub text: String,
    pub stderr: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Success,
    Warning,
    Error,
}

/// Something to tell the user that no [`Op`] covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub level: NoticeLevel,
    pub title: String,
    pub detail: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Command {
    Docker(DockerCommand),
    Aspire(AspireCommand),
}

/// Requests to the Docker backend. Lists refresh on their own as the engine reports changes.
#[derive(Clone, Debug)]
pub enum DockerCommand {
    /// Reload every list now.
    Refresh,
    /// Measure disk use and volume sizes. Slow on big machines.
    MeasureDisk,

    Start {
        op: Op,
        id: String,
    },
    Stop {
        op: Op,
        id: String,
    },
    Restart {
        op: Op,
        id: String,
    },
    Pause {
        op: Op,
        id: String,
    },
    Unpause {
        op: Op,
        id: String,
    },
    Kill {
        op: Op,
        id: String,
    },
    Rename {
        op: Op,
        id: String,
        name: String,
    },
    RemoveContainer {
        op: Op,
        id: String,
        force: bool,
        volumes: bool,
    },
    PruneContainers {
        op: Op,
    },
    /// Creates and starts a container, pulling the image first when it's missing.
    Run {
        op: Op,
        spec: Box<RunSpec>,
    },

    InspectContainer {
        id: String,
    },
    /// Follow a container's logs, from its last 2,000 lines, until [`Self::UnwatchLogs`].
    WatchLogs {
        id: String,
    },
    UnwatchLogs {
        id: String,
    },
    /// Sample every running container's stats. The UI turns this off when nothing shows them.
    WatchStats(bool),
    /// Run a shell command inside a container, reporting [`Event::ExecOutput`].
    Exec {
        op: Op,
        id: String,
        command: String,
    },

    Pull {
        op: Op,
        reference: String,
    },
    InspectImage {
        id: String,
    },
    TagImage {
        op: Op,
        id: String,
        reference: String,
    },
    RemoveImage {
        op: Op,
        id: String,
        force: bool,
    },
    /// Removes dangling images, or every unused one when `all` is set.
    PruneImages {
        op: Op,
        all: bool,
    },

    CreateVolume {
        op: Op,
        name: String,
        driver: String,
        labels: Vec<(String, String)>,
    },
    RemoveVolume {
        op: Op,
        name: String,
        force: bool,
    },
    /// Removes unused anonymous volumes, or every unused one when `all` is set.
    PruneVolumes {
        op: Op,
        all: bool,
    },

    CreateNetwork {
        op: Op,
        name: String,
        driver: String,
        subnet: Option<String>,
        internal: bool,
        attachable: bool,
    },
    RemoveNetwork {
        op: Op,
        id: String,
    },
    Connect {
        op: Op,
        network: String,
        container: String,
    },
    Disconnect {
        op: Op,
        network: String,
        container: String,
    },
    PruneNetworks {
        op: Op,
    },

    PruneBuildCache {
        op: Op,
    },

    /// `docker compose up -d`, `stop`, `restart` or `down` for a project.
    Compose {
        op: Op,
        project: String,
        config_files: Vec<String>,
        working_dir: String,
        action: ComposeAction,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposeAction {
    Up,
    Stop,
    Restart,
    Down,
}

/// Requests to the Aspire backend. An AppHost is named by its project path throughout.
#[derive(Clone, Debug)]
pub enum AspireCommand {
    /// Look for the tools again and reload everything.
    Refresh,
    /// The AppHosts to list even when they aren't running.
    SetKnown(Vec<String>),
    /// Search a folder for AppHosts, reporting [`Event::Discovered`].
    Discover {
        op: Op,
        folder: String,
    },
    /// Restores, builds and starts an AppHost in the background.
    Start {
        op: Op,
        path: String,
    },
    Stop {
        op: Op,
        path: String,
    },
    Restart {
        op: Op,
        path: String,
    },
    /// Stream this AppHost's resources, console lines, logs, traces and metrics. Replaces the
    /// previous selection; `None` stops streaming.
    Select(Option<String>),
    /// Run one of a resource's commands, such as `restart`.
    Resource {
        op: Op,
        path: String,
        resource: String,
        command: String,
    },
    /// Load one instrument's points for the last `seconds`, and keep them current until another
    /// instrument is asked for. `None` stops.
    WatchMetric {
        id: Option<InstrumentId>,
        seconds: u32,
    },
    Doctor,
    LoadIntegrations {
        path: String,
    },
    AddIntegration {
        op: Op,
        path: String,
        package: String,
        version: String,
    },
    /// Creates a project from a template, targeting .NET 11.
    NewProject {
        op: Op,
        template: String,
        name: String,
        folder: String,
    },
    /// Writes resources and telemetry to a zip file.
    Export {
        op: Op,
        path: String,
        output: String,
    },
}

#[derive(Clone, Debug)]
pub enum Event {
    Engine(EngineStatus),
    Containers(Vec<Container>),
    Images(Vec<Image>),
    Volumes(Vec<Volume>),
    Networks(Vec<Network>),
    DiskUsage(DiskUsage),
    /// One sample for each running container, by ID.
    Stats(Vec<(String, StatsSample)>),
    ContainerDetails(Box<ContainerDetails>),
    ImageDetails(Box<ImageDetails>),
    EngineEvent(EngineEvent),
    /// Output of [`DockerCommand::Exec`], as it arrives.
    ExecOutput {
        op: OpId,
        text: String,
        stderr: bool,
    },

    Tools(ToolStatus),
    AppHosts(Vec<AppHost>),
    Discovered {
        folder: String,
        paths: Vec<String>,
    },
    Resources {
        path: String,
        resources: Vec<Resource>,
    },
    /// New records since the last event. `reset` means drop what came before: a new run began.
    Logs {
        path: String,
        reset: bool,
        entries: Vec<LogEntry>,
    },
    /// Spans arrive as they end, in any order. `reset` as for [`Self::Logs`].
    Spans {
        path: String,
        reset: bool,
        spans: Vec<Span>,
    },
    Instruments {
        path: String,
        instruments: Vec<Instrument>,
    },
    Metric {
        path: String,
        data: MetricData,
    },
    /// Why telemetry isn't available, when the AppHost's dashboard can't be read.
    TelemetryUnavailable {
        path: String,
        reason: String,
    },
    Doctor(Vec<DoctorCheck>),
    Integrations(Vec<Integration>),

    /// New console lines. `reset` means drop the source's earlier lines.
    ConsoleLines {
        source: LogSource,
        reset: bool,
        lines: Vec<LogLine>,
    },

    /// How far an operation has got: a fraction when it's known, and what it's doing.
    OpProgress {
        op: OpId,
        fraction: Option<f32>,
        message: String,
    },
    /// The operation is over. `Ok` may carry a line of detail, such as `Freed 1.2 GB`.
    OpFinished {
        op: OpId,
        result: Result<Option<String>, String>,
    },
    Notice(Notice),
}

impl From<DockerCommand> for Command {
    fn from(command: DockerCommand) -> Self {
        Self::Docker(command)
    }
}

impl From<AspireCommand> for Command {
    fn from(command: AspireCommand) -> Self {
        Self::Aspire(command)
    }
}
