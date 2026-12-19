//! Aspire AppHosts and their resources, shaped after the Aspire CLI's JSON.
//!
//! These are plain data types. `innovate-aspire` fills them in by parsing what the Aspire CLI
//! prints, and the UI reads them to draw the Projects, Resources and Overview pages. Most derive
//! `Serialize` and `Deserialize` (from the `serde` crate) so they can also be written to and read
//! back from JSON, for example when exporting.

// `BTreeMap` is a map that keeps its keys sorted, so iterating it always gives the same order.
// (`HashMap` iteration order is random.) That keeps anything built from `Resource::properties` in a steady order.
use std::collections::BTreeMap;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// Whether the tools Aspire needs are installed. Innovate supports .NET 11 only.
// `Default` on an enum needs one variant marked `#[default]`; that is the starting value.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum ToolStatus {
    /// The backend hasn't finished looking yet: the state at startup and while a refresh runs.
    #[default]
    Checking,
    /// Both tools were found and the SDK is new enough.
    Ready {
        /// The version the Aspire CLI reports.
        cli_version: String,
        /// The version of the .NET SDK that will build AppHosts.
        sdk_version: String,
    },
    /// `missing` names what to install, and `help` says how.
    Missing {
        /// What isn't installed, such as the SDK or the CLI.
        missing: String,
        /// How to install it.
        help: String,
    },
}

impl ToolStatus {
    /// Whether AppHosts can be started: only [`Self::Ready`] counts, not [`Self::Checking`].
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }
}

/// The .NET major version every AppHost must target.
pub const REQUIRED_DOTNET_MAJOR: u32 = 11;

/// Where an AppHost is in its life, as the AppHost list shows it.
// `Copy` lets a value of this fieldless enum be passed around and compared without `.clone()`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppHostState {
    /// Not running, and the last start didn't fail.
    #[default]
    Stopped,
    /// Innovate asked for it to start and it isn't up yet.
    Starting,
    /// `aspire ps` lists it as running.
    Running,
    /// Innovate asked for it to stop and it hasn't gone yet.
    Stopping,
    /// The last start didn't work, and it isn't running. See [`AppHost::error`].
    Failed,
}

/// An AppHost project Innovate knows about, running or not. `path` identifies it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AppHost {
    /// Absolute path of the AppHost project file.
    pub path: String,
    /// What it is doing now.
    pub state: AppHostState,
    /// The .NET SDK version the running AppHost reported. `None` while it isn't running.
    pub sdk_version: Option<String>,
    /// The operating system's process ID of the running AppHost. `None` while it isn't running.
    pub pid: Option<u32>,
    /// The web dashboard's address, with its login token. Treat it as a secret in logs.
    pub dashboard_url: Option<String>,
    /// The file the running AppHost writes its own log to.
    pub log_file: Option<String>,
    /// Why the last start failed.
    pub error: Option<String>,
}

impl AppHost {
    /// A short name to show for it, such as `Shop` for `/src/Shop.AppHost/Shop.AppHost.csproj`.
    ///
    /// The file's name is used without its extension or an `.AppHost` suffix. A file that has
    /// nothing else in its name (`apphost.cs`, `AppHost.csproj`) falls back to its folder's name.
    /// The returned `&str` borrows from `self.path`, so it can't outlive this `AppHost`.
    pub fn name(&self) -> &str {
        // `rsplit` walks the pieces from the right, so `.next()` is the last path segment. Both
        // separators are handled because a path may come from a Windows machine.
        let file = self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path);
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        let name = stem.strip_suffix(".AppHost").or_else(|| stem.strip_suffix("AppHost")).unwrap_or(stem);
        if !name.is_empty() && !name.eq_ignore_ascii_case("apphost") {
            return name;
        }
        // A file-based `apphost.cs` or `AppHost.csproj`: the folder says more.
        self.path.rsplit(['/', '\\']).nth(1).filter(|dir| !dir.is_empty()).unwrap_or(stem)
    }
}

/// The result of a resource's health checks, as Aspire reports it. A resource with no health
/// checks has no `ResourceHealth` at all: see [`Resource::health`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ResourceHealth {
    /// Every check passes.
    Healthy,
    /// It works, but a check is warning.
    Degraded,
    /// A check fails.
    Unhealthy,
}

/// How a resource is doing, folded from its state, health and exit code.
///
/// The UI colours and counts resources by this, not by the raw `state` text. Deriving `PartialOrd`
/// and `Ord` on an enum orders the variants as they are declared, so this sorts worst first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Condition {
    /// It didn't start, crashed, exited with an error, or is unhealthy.
    Failed,
    /// It runs, but a health check is warning.
    Degraded,
    /// It is starting up, waiting for something, or in a state Innovate doesn't know.
    Pending,
    /// It is running, and no health check says otherwise.
    Healthy,
    /// It isn't meant to be doing anything: not started yet, or finished cleanly.
    Idle,
}

/// One thing an AppHost runs or models: a project, a container, an executable, a parameter…
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Resource {
    /// Unique within the AppHost, such as `cache-ybrunmvh`.
    pub name: String,
    /// The friendlier name the dashboard shows. Replicas of one resource share it.
    pub display_name: String,
    /// `Project`, `Container`, `Executable`, `Parameter`…
    pub kind: String,
    /// `Running`, `Waiting`, `Exited`, `FailedToStart`…
    ///
    /// Kept as the text Aspire sent, because it can add states at any time. Use
    /// [`Self::condition`] to act on it.
    pub state: String,
    /// `None` when the resource has no health checks.
    pub health: Option<ResourceHealth>,
    /// The process's exit code, once it has exited.
    pub exit_code: Option<i64>,
    /// When Aspire created the resource.
    pub created: Option<Timestamp>,
    /// When it last started running.
    pub started: Option<Timestamp>,
    /// When it last stopped.
    pub stopped: Option<Timestamp>,
    /// The project file, image or executable behind it.
    pub source: String,
    /// Addresses it listens on.
    pub urls: Vec<ResourceUrl>,
    /// Environment variables as `(name, value)`, in the order Aspire gave them.
    ///
    /// `None` values are ones Aspire withheld because they're sensitive.
    pub environment: Vec<(String, Option<String>)>,
    /// Everything else Aspire knows, by key, with values left as raw JSON because their types
    /// differ. Read text ones through [`Self::property`].
    pub properties: BTreeMap<String, serde_json::Value>,
    /// Volumes and bind mounts it uses.
    pub volumes: Vec<ResourceVolume>,
    /// The individual health checks behind [`Self::health`].
    pub health_reports: Vec<HealthReport>,
    /// Links to other resources: what it references, waits for, or belongs to.
    pub relationships: Vec<Relationship>,
    /// In the order Aspire sorts them.
    pub commands: Vec<ResourceCommand>,
    /// This resource's page on the AppHost's web dashboard, when it has one. The login token is
    /// removed, unlike [`AppHost::dashboard_url`].
    pub dashboard_url: Option<String>,
    /// Plumbing such as rebuilders and the dashboard itself.
    pub hidden: bool,
}

impl Resource {
    /// The Docker container behind a `Container` resource.
    pub fn container_id(&self) -> Option<&str> {
        self.property("container.id")
    }

    /// Whether this only holds a value, as parameters, secrets and connection strings do. They never
    /// run, so they have no console output either.
    pub fn is_parameter(&self) -> bool {
        matches!(self.kind.as_str(), "Parameter" | "ConnectionString")
    }

    /// The property called `key`, if it exists and holds JSON text. Numbers, lists and so on give
    /// `None`, just like a missing key.
    pub fn property(&self, key: &str) -> Option<&str> {
        // `get` returns an `Option<&Value>`; `and_then` runs `as_str` only when there is a value.
        self.properties.get(key).and_then(serde_json::Value::as_str)
    }

    /// Folds `state`, `health` and `exit_code` into one [`Condition`] to colour and count by.
    ///
    /// A resource that has stopped counts as failed only when it exited with a non-zero code.
    /// Health matters only while it runs, and a state this doesn't recognise is `Pending`.
    pub fn condition(&self) -> Condition {
        // Matching on `&str` patterns: `|` joins alternatives, and the final `_` catches the rest,
        // as `match` must cover every possible value.
        match self.state.as_str() {
            "FailedToStart" | "RuntimeUnhealthy" => Condition::Failed,
            "Exited" | "Finished" | "Stopped" => match self.exit_code {
                // A match guard (`if ...`) narrows an arm: any other exit code, or none, falls
                // through to the next arm.
                Some(code) if code != 0 => Condition::Failed,
                _ => Condition::Idle,
            },
            "NotStarted" | "Hidden" | "" => Condition::Idle,
            "Running" | "Active" | "Value" => match self.health {
                Some(ResourceHealth::Unhealthy) => Condition::Failed,
                Some(ResourceHealth::Degraded) => Condition::Degraded,
                Some(ResourceHealth::Healthy) | None => Condition::Healthy,
            },
            _ => Condition::Pending,
        }
    }
}

/// An address a resource listens on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceUrl {
    /// Aspire's name for the endpoint.
    pub name: String,
    /// The label to show instead of the address, when Aspire gives one.
    pub display_name: Option<String>,
    /// The full address. Not always a web address: see [`Self::is_web`].
    pub url: String,
}

impl ResourceUrl {
    /// Whether a browser can open it.
    pub fn is_web(&self) -> bool {
        self.url.starts_with("http://") || self.url.starts_with("https://")
    }
}

/// A volume or bind mount a resource uses.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceVolume {
    /// The volume's name, or the folder on the host for a bind mount.
    pub source: String,
    /// Where it appears inside the container.
    pub target: String,
    /// Aspire's own text for the kind of mount, such as `volume` or `bind`.
    pub mount_type: String,
    /// Whether the resource can only read it.
    pub read_only: bool,
}

/// The result of one health check on a resource.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthReport {
    /// The check's name.
    pub name: String,
    /// The check's result as Aspire's text, such as `Healthy`. Missing until it first runs.
    pub status: Option<String>,
    /// What the check says about itself.
    pub description: Option<String>,
    /// The error message when the check threw.
    pub exception: Option<String>,
}

/// A link from one resource to another.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relationship {
    /// `Reference`, `WaitFor` or `Parent`.
    pub kind: String,
    /// The other resource's [`Resource::name`].
    pub resource: String,
}

/// An action Aspire lets you run on a resource, such as restarting it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceCommand {
    /// What to pass back to run it, such as `restart`.
    pub name: String,
    /// The label to show on its button.
    pub display_name: String,
    /// What it does, in a sentence.
    pub description: String,
    /// Whether it can run now. A disabled command is shown greyed out.
    pub enabled: bool,
}

/// One line of `aspire doctor`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorCheck {
    /// The group the check belongs to.
    pub category: String,
    /// The check's name.
    pub name: String,
    /// How it came out.
    pub status: CheckStatus,
    /// A sentence saying what was found.
    pub message: String,
    /// What to do about it, when it didn't pass.
    pub fix: Option<String>,
    /// A web page with more help.
    pub link: Option<String>,
    /// Longer output, such as the full error.
    pub details: Option<String>,
}

/// How one `aspire doctor` check came out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckStatus {
    /// Nothing to do.
    Pass,
    /// Something is off but things still work. Also the fallback for a status Innovate doesn't
    /// know, so an odd result isn't shown as either good or broken.
    #[default]
    Warning,
    /// Something is broken.
    Fail,
}

/// A hosting integration that can be added to an AppHost.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Integration {
    /// The name to show for the integration.
    pub name: String,
    /// The NuGet package that provides it.
    pub package: String,
    /// The package version the Aspire CLI lists for it.
    pub version: String,
}

/// A starter template for `aspire new`.
///
/// Every field is `&'static str`: a string that lives for the whole program, because it's written
/// into the program itself (see [`TEMPLATES`]). That also makes this type `Copy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Template {
    /// The template name to pass to `aspire new`.
    pub id: &'static str,
    /// The name to show in the picker.
    pub title: &'static str,
    /// One line saying what you get.
    pub summary: &'static str,
}

/// The templates the New project dialog offers. A slice (`&[Template]`) in a `const` is built
/// at compile time and costs nothing at runtime.
pub const TEMPLATES: &[Template] = &[
    Template { id: "aspire-starter", title: "Blazor starter", summary: "ASP.NET Core API with a Blazor front end" },
    Template { id: "aspire-ts-cs-starter", title: "React starter", summary: "ASP.NET Core API with a React front end" },
    Template { id: "aspire-empty", title: "Empty AppHost", summary: "Just the AppHost, ready for your services" },
];

#[cfg(test)]
mod tests {
    // Brings everything from the parent module into scope, including private items.
    use super::*;

    /// Names come from the project file or, for generic file names, the folder, on either kind
    /// of path separator.
    #[test]
    fn app_host_names_come_from_the_project_or_its_folder() {
        let name = |path: &str| AppHost { path: path.into(), ..AppHost::default() }.name().to_owned();
        assert_eq!(name("/src/Shop/Shop.AppHost/Shop.AppHost.csproj"), "Shop");
        assert_eq!(name(r"C:\src\Shop\Shop.AppHost\Shop.AppHost.csproj"), "Shop");
        assert_eq!(name("/src/billing/apphost.cs"), "billing");
        assert_eq!(name("/src/billing/AppHost.csproj"), "billing");
        assert_eq!(name("apphost.cs"), "apphost");
    }

    /// Each state, health and exit code lands on the right [`Condition`].
    #[test]
    fn condition_folds_state_health_and_exit_code() {
        let r = |state: &str, health, exit_code| Resource { state: state.into(), health, exit_code, ..Resource::default() }.condition();
        assert_eq!(r("Running", Some(ResourceHealth::Healthy), None), Condition::Healthy);
        assert_eq!(r("Running", Some(ResourceHealth::Unhealthy), None), Condition::Failed);
        assert_eq!(r("Exited", None, Some(0)), Condition::Idle);
        assert_eq!(r("Exited", None, Some(134)), Condition::Failed);
        assert_eq!(r("Waiting", None, None), Condition::Pending);
        assert_eq!(r("FailedToStart", None, None), Condition::Failed);
    }
}
