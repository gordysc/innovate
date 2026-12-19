//! Aspire AppHosts and their resources, shaped after the Aspire CLI's JSON.

use std::collections::BTreeMap;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// Whether the tools Aspire needs are installed. Innovate supports .NET 11 only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum ToolStatus {
    #[default]
    Checking,
    Ready {
        cli_version: String,
        sdk_version: String,
    },
    /// `missing` names what to install, and `help` says how.
    Missing {
        missing: String,
        help: String,
    },
}

impl ToolStatus {
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }
}

/// The .NET major version every AppHost must target.
pub const REQUIRED_DOTNET_MAJOR: u32 = 11;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppHostState {
    #[default]
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed,
}

/// An AppHost project Innovate knows about, running or not. `path` identifies it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AppHost {
    /// Absolute path of the AppHost project file.
    pub path: String,
    pub state: AppHostState,
    pub sdk_version: Option<String>,
    pub pid: Option<u32>,
    /// The web dashboard's address, with its login token. Treat it as a secret in logs.
    pub dashboard_url: Option<String>,
    pub log_file: Option<String>,
    /// Why the last start failed.
    pub error: Option<String>,
}

impl AppHost {
    /// `Shop` for `/src/Shop.AppHost/Shop.AppHost.csproj`.
    pub fn name(&self) -> &str {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ResourceHealth {
    Healthy,
    Degraded,
    Unhealthy,
}

/// How a resource is doing, folded from its state, health and exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Condition {
    Failed,
    Degraded,
    Pending,
    Healthy,
    Idle,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Resource {
    /// Unique within the AppHost, such as `cache-ybrunmvh`.
    pub name: String,
    pub display_name: String,
    /// `Project`, `Container`, `Executable`, `Parameter`…
    pub kind: String,
    /// `Running`, `Waiting`, `Exited`, `FailedToStart`…
    pub state: String,
    pub health: Option<ResourceHealth>,
    pub exit_code: Option<i64>,
    pub created: Option<Timestamp>,
    pub started: Option<Timestamp>,
    pub stopped: Option<Timestamp>,
    /// The project file, image or executable behind it.
    pub source: String,
    pub urls: Vec<ResourceUrl>,
    /// `None` values are ones Aspire withheld because they're sensitive.
    pub environment: Vec<(String, Option<String>)>,
    pub properties: BTreeMap<String, serde_json::Value>,
    pub volumes: Vec<ResourceVolume>,
    pub health_reports: Vec<HealthReport>,
    pub relationships: Vec<Relationship>,
    /// In the order Aspire sorts them.
    pub commands: Vec<ResourceCommand>,
    pub dashboard_url: Option<String>,
    /// Plumbing such as rebuilders and the dashboard itself.
    pub hidden: bool,
}

impl Resource {
    /// The Docker container behind a `Container` resource.
    pub fn container_id(&self) -> Option<&str> {
        self.property("container.id")
    }

    pub fn property(&self, key: &str) -> Option<&str> {
        self.properties.get(key).and_then(serde_json::Value::as_str)
    }

    pub fn condition(&self) -> Condition {
        match self.state.as_str() {
            "FailedToStart" | "RuntimeUnhealthy" => Condition::Failed,
            "Exited" | "Finished" | "Stopped" => match self.exit_code {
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceUrl {
    pub name: String,
    pub display_name: Option<String>,
    pub url: String,
}

impl ResourceUrl {
    /// Whether a browser can open it.
    pub fn is_web(&self) -> bool {
        self.url.starts_with("http://") || self.url.starts_with("https://")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceVolume {
    pub source: String,
    pub target: String,
    pub mount_type: String,
    pub read_only: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthReport {
    pub name: String,
    pub status: Option<String>,
    pub description: Option<String>,
    pub exception: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relationship {
    /// `Reference`, `WaitFor` or `Parent`.
    pub kind: String,
    /// The other resource's [`Resource::name`].
    pub resource: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceCommand {
    /// What to pass back to run it, such as `restart`.
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub enabled: bool,
}

/// One line of `aspire doctor`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorCheck {
    pub category: String,
    pub name: String,
    pub status: CheckStatus,
    pub message: String,
    pub fix: Option<String>,
    pub link: Option<String>,
    pub details: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckStatus {
    Pass,
    #[default]
    Warning,
    Fail,
}

/// A hosting integration that can be added to an AppHost.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Integration {
    pub name: String,
    pub package: String,
    pub version: String,
}

/// A starter template for `aspire new`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Template {
    pub id: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
}

pub const TEMPLATES: &[Template] = &[
    Template { id: "aspire-starter", title: "Blazor starter", summary: "ASP.NET Core API with a Blazor front end" },
    Template { id: "aspire-ts-cs-starter", title: "React starter", summary: "ASP.NET Core API with a React front end" },
    Template { id: "aspire-empty", title: "Empty AppHost", summary: "Just the AppHost, ready for your services" },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_host_names_come_from_the_project_or_its_folder() {
        let name = |path: &str| AppHost { path: path.into(), ..AppHost::default() }.name().to_owned();
        assert_eq!(name("/src/Shop/Shop.AppHost/Shop.AppHost.csproj"), "Shop");
        assert_eq!(name(r"C:\src\Shop\Shop.AppHost\Shop.AppHost.csproj"), "Shop");
        assert_eq!(name("/src/billing/apphost.cs"), "billing");
        assert_eq!(name("/src/billing/AppHost.csproj"), "billing");
        assert_eq!(name("apphost.cs"), "apphost");
    }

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
