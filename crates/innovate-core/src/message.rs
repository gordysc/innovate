//! What crosses between the UI and the backends.
//!
//! The UI sends a [`Command`] and forgets it. Backends answer with [`Event`]s. Lists and statuses
//! always carry whole, current data (a full container list, not a delta), so a missed or repeated
//! event can't corrupt the UI. Streams (logs, spans and console lines) carry only what is new, and
//! a `reset` flag tells the UI to drop what it had. Anything the user is waiting on carries an [`OpId`] and ends in exactly one
//! [`Event::OpFinished`].

use std::sync::Arc;

use jiff::Timestamp;

use crate::aspire::{AppHost, DoctorCheck, Integration, Resource, ToolStatus};
use crate::docker::{
    Container, ContainerDetails, DiskUsage, EngineEvent, EngineStatus, Image, ImageDetails, Network, RunSpec, StatsSample, Volume,
};
use crate::telemetry::{Instrument, InstrumentId, LogEntry, MetricData, Span};

/// Delivers backend events to whoever is listening. Called from any thread.
///
/// An `Arc` is a shared, reference-counted pointer: cloning it hands another backend task the same
/// function without copying it. `dyn Fn(Event)` is a function chosen at runtime (dynamic dispatch),
/// and `Send + Sync` promise it is safe to call from several threads at once.
pub type EventSink = Arc<dyn Fn(Event) + Send + Sync>;

/// Identifies one user-started operation.
///
/// A newtype: a tuple struct wrapping a `u64`, so an operation's ID can't be mixed up with any
/// other number. `.0` reads the number inside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OpId(pub u64);

/// An operation the user started: `key` says what it acts on, so the UI can show that row busy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Op {
    /// Matches [`Event::OpProgress`] and [`Event::OpFinished`] back to this operation.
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

/// One line of console output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LogLine {
    /// When it was written, when the source says.
    pub at: Option<Timestamp>,
    /// The resource that wrote it, for [`LogSource::AppHost`].
    pub resource: Option<String>,
    /// May hold ANSI colour codes. Never ends in a newline.
    pub text: String,
    /// Whether it came from standard error rather than standard output.
    pub stderr: bool,
}

/// How serious a [`Notice`] is, which decides how it is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeLevel {
    /// Something to know.
    Info,
    /// Something worked.
    Success,
    /// Something is off but nothing failed.
    Warning,
    /// Something failed.
    Error,
}

/// Something to tell the user that no [`Op`] covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// How serious it is.
    pub level: NoticeLevel,
    /// The headline.
    pub title: String,
    /// A longer explanation, such as what to do next.
    pub detail: Option<String>,
}

/// A request from the UI to a backend: the one type the UI sends.
#[derive(Clone, Debug)]
pub enum Command {
    /// For the Docker backend.
    Docker(DockerCommand),
    /// For the Aspire backend.
    Aspire(AspireCommand),
}

/// Requests to the Docker backend. Lists refresh on their own as the engine reports changes.
#[derive(Clone, Debug)]
pub enum DockerCommand {
    /// Reload every list now.
    Refresh,
    /// Measure disk use and volume sizes. Slow on big machines.
    MeasureDisk,

    /// Starts a stopped container.
    Start {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The container's ID.
        id: String,
    },
    /// Stops a container.
    Stop {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The container's ID.
        id: String,
    },
    /// Stops a container and starts it again.
    Restart {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The container's ID.
        id: String,
    },
    /// Freezes a running container's processes without stopping them.
    Pause {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The container's ID.
        id: String,
    },
    /// Resumes a paused container.
    Unpause {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The container's ID.
        id: String,
    },
    /// Stops a container at once, without letting it shut down cleanly.
    Kill {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The container's ID.
        id: String,
    },
    /// Gives a container a new name.
    Rename {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The container's ID.
        id: String,
        /// The new name.
        name: String,
    },
    /// Deletes a container.
    RemoveContainer {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The container's ID.
        id: String,
        /// Remove it even if it is running.
        force: bool,
        /// Also remove the anonymous volumes it created. Named volumes stay.
        volumes: bool,
    },
    /// Deletes every stopped container.
    PruneContainers {
        /// The operation to report progress and the outcome on.
        op: Op,
    },
    /// Creates and starts a container, pulling the image first when it's missing.
    Run {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// What to create. It is in a `Box` (a heap allocation) to keep this enum small.
        spec: Box<RunSpec>,
    },

    /// Load a container's full details, reported as [`Event::ContainerDetails`].
    InspectContainer {
        /// The container's ID.
        id: String,
    },
    /// Follow a container's logs, from its last 2,000 lines, until [`Self::UnwatchLogs`].
    WatchLogs {
        /// The container's ID.
        id: String,
    },
    /// Stop following a container's logs.
    UnwatchLogs {
        /// The container's ID.
        id: String,
    },
    /// Sample every running container's stats. The UI turns this off when nothing shows them.
    WatchStats(bool),
    /// Run a shell command inside a container, reporting [`Event::ExecOutput`].
    Exec {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The container's ID.
        id: String,
        /// The text to run in a shell.
        command: String,
    },

    /// Downloads an image.
    Pull {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// What to download, such as `redis:7`.
        reference: String,
    },
    /// Load an image's full details, reported as [`Event::ImageDetails`].
    InspectImage {
        /// The image's ID.
        id: String,
    },
    /// Adds another name to an image.
    TagImage {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The image's ID.
        id: String,
        /// The new name to add, such as `myapp:latest`.
        reference: String,
    },
    /// Deletes an image.
    RemoveImage {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The image's ID.
        id: String,
        /// Remove it even when it is tagged more than once or a stopped container uses it.
        force: bool,
    },
    /// Removes dangling images, or every unused one when `all` is set.
    PruneImages {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// Remove every unused image, not only dangling ones (untagged leftovers).
        all: bool,
    },

    /// Creates a volume.
    CreateVolume {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The volume's name.
        name: String,
        /// The volume driver, such as `local`.
        driver: String,
        /// Labels as `(key, value)` pairs.
        labels: Vec<(String, String)>,
    },
    /// Deletes a volume.
    RemoveVolume {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The volume's name.
        name: String,
        /// Force the removal, as Docker's `force` option does.
        force: bool,
    },
    /// Removes unused anonymous volumes, or every unused one when `all` is set.
    PruneVolumes {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// Remove every unused volume, not only anonymous ones.
        all: bool,
    },

    /// Creates a network.
    CreateNetwork {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The network's name.
        name: String,
        /// The network driver, such as `bridge`.
        driver: String,
        /// An address range such as `172.20.0.0/16`. `None` lets Docker choose.
        subnet: Option<String>,
        /// Whether to cut the network off from the outside world.
        internal: bool,
        /// Whether standalone containers may join it.
        attachable: bool,
    },
    /// Deletes a network.
    RemoveNetwork {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The network's ID.
        id: String,
    },
    /// Attaches a container to a network.
    Connect {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The network's ID or name.
        network: String,
        /// The container's ID or name.
        container: String,
    },
    /// Detaches a container from a network.
    Disconnect {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The network's ID or name.
        network: String,
        /// The container's ID or name.
        container: String,
    },
    /// Deletes every network no container uses.
    PruneNetworks {
        /// The operation to report progress and the outcome on.
        op: Op,
    },

    /// Deletes the cache left by image builds.
    PruneBuildCache {
        /// The operation to report progress and the outcome on.
        op: Op,
    },

    /// `docker compose up -d`, `stop`, `restart` or `down` for a project.
    Compose {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The Compose project's name.
        project: String,
        /// The project's Compose files, in the order Docker was told about them.
        config_files: Vec<String>,
        /// The folder the Compose command runs in.
        working_dir: String,
        /// What to do to the project.
        action: ComposeAction,
    },
}

/// What to do to a Compose project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposeAction {
    /// Create and start the project's containers (`up -d`).
    Up,
    /// Stop the containers but keep them.
    Stop,
    /// Restart the containers.
    Restart,
    /// Stop and remove the containers and the project's networks.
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
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The folder to search.
        folder: String,
    },
    /// Restores, builds and starts an AppHost in the background.
    Start {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The AppHost's project path.
        path: String,
    },
    /// Stops a running AppHost.
    Stop {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The AppHost's project path.
        path: String,
    },
    /// Stops an AppHost and starts it again.
    Restart {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The AppHost's project path.
        path: String,
    },
    /// Stream this AppHost's resources, console lines, logs, traces and metrics. Replaces the
    /// previous selection; `None` stops streaming.
    Select(Option<String>),
    /// Run one of a resource's commands, such as `restart`.
    Resource {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The AppHost's project path.
        path: String,
        /// The resource's [`Resource::name`].
        resource: String,
        /// The command's [`crate::aspire::ResourceCommand::name`].
        command: String,
    },
    /// Load one instrument's points for the last `seconds`, and keep them current until another
    /// instrument is asked for. `None` stops.
    WatchMetric {
        /// The instrument to watch.
        id: Option<InstrumentId>,
        /// How far back to load, in seconds.
        seconds: u32,
    },
    /// Run `aspire doctor`, reported as [`Event::Doctor`].
    Doctor,
    /// List the integrations an AppHost can add, reported as [`Event::Integrations`].
    LoadIntegrations {
        /// The AppHost's project path.
        path: String,
    },
    /// Adds a hosting integration package to an AppHost.
    AddIntegration {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The AppHost's project path.
        path: String,
        /// The NuGet package to add.
        package: String,
        /// The version to add. Empty means the latest.
        version: String,
    },
    /// Creates a project from a template, targeting .NET 11.
    NewProject {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The [`crate::aspire::Template::id`] to start from.
        template: String,
        /// The new project's name.
        name: String,
        /// The folder to create it in.
        folder: String,
    },
    /// Writes resources and telemetry to a zip file.
    Export {
        /// The operation to report progress and the outcome on.
        op: Op,
        /// The AppHost's project path.
        path: String,
        /// Where to write the zip file.
        output: String,
    },
}

/// What a backend reports to the UI.
///
/// Lists and statuses are whole replacements, not changes, while logs, spans and console lines
/// carry only what is new. Operations report through [`Event::OpProgress`] and
/// [`Event::OpFinished`]. The UI applies each event in `App::apply`.
#[derive(Clone, Debug)]
pub enum Event {
    /// Whether the Docker engine can be reached, and what it says about itself.
    Engine(EngineStatus),
    /// Every container, running or not.
    Containers(Vec<Container>),
    /// Every image.
    Images(Vec<Image>),
    /// Every volume.
    Volumes(Vec<Volume>),
    /// Every network.
    Networks(Vec<Network>),
    /// How much disk Docker uses, after [`DockerCommand::MeasureDisk`].
    DiskUsage(DiskUsage),
    /// One sample for each running container, by ID.
    Stats(Vec<(String, StatsSample)>),
    /// The answer to [`DockerCommand::InspectContainer`]. It is in a `Box` to keep this enum small.
    ContainerDetails(Box<ContainerDetails>),
    /// The answer to [`DockerCommand::InspectImage`]. It is in a `Box` to keep this enum small.
    ImageDetails(Box<ImageDetails>),
    /// Something that just happened in the engine, such as a container starting.
    EngineEvent(EngineEvent),
    /// Output of [`DockerCommand::Exec`], as it arrives.
    ExecOutput {
        /// The [`DockerCommand::Exec`] operation that produced it.
        op: OpId,
        /// A piece of output.
        text: String,
        /// Whether it came from standard error.
        stderr: bool,
    },

    /// Whether the .NET SDK and Aspire CLI are installed.
    Tools(ToolStatus),
    /// Every AppHost Innovate knows about, running or not.
    AppHosts(Vec<AppHost>),
    /// The answer to [`AspireCommand::Discover`].
    Discovered {
        /// The folder that was searched.
        folder: String,
        /// The AppHost project paths found in it.
        paths: Vec<String>,
    },
    /// All of one AppHost's resources.
    Resources {
        /// The AppHost's project path.
        path: String,
        /// Every resource, including hidden ones: see [`Resource::hidden`].
        resources: Vec<Resource>,
    },
    /// New records since the last event. `reset` means drop what came before: a new run began.
    Logs {
        /// The AppHost's project path.
        path: String,
        /// Whether to drop earlier records first.
        reset: bool,
        /// The new records.
        entries: Vec<LogEntry>,
    },
    /// Spans arrive as they end, in any order. `reset` as for [`Self::Logs`].
    Spans {
        /// The AppHost's project path.
        path: String,
        /// Whether to drop earlier spans first.
        reset: bool,
        /// The newly ended spans.
        spans: Vec<Span>,
    },
    /// The metrics an AppHost has reported.
    Instruments {
        /// The AppHost's project path.
        path: String,
        /// Every instrument, with its kind and unit.
        instruments: Vec<Instrument>,
    },
    /// Points for the instrument chosen with [`AspireCommand::WatchMetric`].
    Metric {
        /// The AppHost's project path.
        path: String,
        /// The instrument's points.
        data: MetricData,
    },
    /// Why logs and traces aren't available, when the AppHost's dashboard can't be read.
    TelemetryUnavailable {
        /// The AppHost's project path.
        path: String,
        /// What to tell the user.
        reason: String,
    },
    /// Why metrics aren't available. They come from the dashboard's database, so they can fail while
    /// logs and traces still arrive.
    MetricsUnavailable {
        /// The AppHost's project path.
        path: String,
        /// What to tell the user.
        reason: String,
    },
    /// The answer to [`AspireCommand::Doctor`].
    Doctor(Vec<DoctorCheck>),
    /// The answer to [`AspireCommand::LoadIntegrations`].
    Integrations(Vec<Integration>),

    /// New console lines. `reset` means drop the source's earlier lines.
    ConsoleLines {
        /// Which source the lines belong to.
        source: LogSource,
        /// Whether to drop the source's earlier lines first.
        reset: bool,
        /// The new lines, oldest first.
        lines: Vec<LogLine>,
    },

    /// How far an operation has got: a fraction when it's known, and what it's doing.
    OpProgress {
        /// The operation reporting progress.
        op: OpId,
        /// How far along it is, from 0 to 1, or `None` when it can't tell.
        fraction: Option<f32>,
        /// What it is doing right now.
        message: String,
    },
    /// The operation is over. `Ok` may carry a line of detail, such as `Freed 1.2 GB`.
    OpFinished {
        /// The operation that ended.
        op: OpId,
        /// `Ok` with an optional line of detail, or `Err` with a message for the user.
        result: Result<Option<String>, String>,
    },
    /// A message for the user outside any operation.
    Notice(Notice),
}

// `impl From<A> for B` lets `A` turn into `B` with `.into()`, so callers can pass a
// `DockerCommand` where a `Command` is expected without wrapping it by hand.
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
