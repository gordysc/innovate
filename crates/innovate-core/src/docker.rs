//! Docker engine objects, reduced to what Innovate shows.

use std::collections::BTreeMap;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// Whether the Docker engine answers, and what it says about itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum EngineStatus {
    #[default]
    Connecting,
    Connected(Box<EngineInfo>),
    /// The engine can't be reached. `hint` tells the user how to fix it.
    Unavailable {
        error: String,
        hint: String,
    },
}

impl EngineStatus {
    pub fn info(&self) -> Option<&EngineInfo> {
        match self {
            Self::Connected(info) => Some(info),
            _ => None,
        }
    }

    pub fn is_connected(&self) -> bool {
        matches!(self, Self::Connected(_))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineInfo {
    pub name: String,
    pub version: String,
    pub api_version: String,
    pub os: String,
    pub arch: String,
    pub kernel: String,
    pub cpus: u32,
    pub memory: u64,
    pub storage_driver: String,
    pub root_dir: String,
    /// The endpoint Innovate connected to, such as `unix:///var/run/docker.sock`.
    pub endpoint: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ContainerState {
    Running,
    Restarting,
    Paused,
    Created,
    #[default]
    Exited,
    Removing,
    Dead,
}

impl ContainerState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Restarting => "Restarting",
            Self::Paused => "Paused",
            Self::Created => "Created",
            Self::Exited => "Exited",
            Self::Removing => "Removing",
            Self::Dead => "Dead",
        }
    }

    /// Whether the container has live processes, so it can be stopped, paused or exec'd into.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::Restarting | Self::Paused)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Health {
    Starting,
    Healthy,
    Unhealthy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortMapping {
    pub container_port: u16,
    pub host_port: Option<u16>,
    pub host_ip: Option<String>,
    /// `tcp`, `udp` or `sctp`.
    pub protocol: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountPoint {
    /// `bind`, `volume` or `tmpfs`.
    pub kind: String,
    /// The volume's name, or the host path of a bind mount.
    pub source: String,
    pub target: String,
    pub read_only: bool,
}

/// What created and owns a container, read from its labels.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Owner {
    #[default]
    None,
    Compose {
        project: String,
        service: String,
    },
    /// Created by an Aspire AppHost; `resource` is the AppHost's resource instance name.
    Aspire {
        resource: String,
    },
}

impl Owner {
    /// Label the Aspire orchestrator puts on every container it creates.
    pub const ASPIRE_NAME_LABEL: &'static str = "com.microsoft.developer.usvc-dev.name";
    pub const COMPOSE_PROJECT_LABEL: &'static str = "com.docker.compose.project";
    pub const COMPOSE_SERVICE_LABEL: &'static str = "com.docker.compose.service";

    pub fn from_labels(labels: &BTreeMap<String, String>) -> Self {
        if let Some(resource) = labels.get(Self::ASPIRE_NAME_LABEL) {
            return Self::Aspire { resource: resource.clone() };
        }
        match labels.get(Self::COMPOSE_PROJECT_LABEL) {
            Some(project) => {
                Self::Compose { project: project.clone(), service: labels.get(Self::COMPOSE_SERVICE_LABEL).cloned().unwrap_or_default() }
            }
            None => Self::None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    pub image_id: String,
    pub command: String,
    pub state: ContainerState,
    /// Docker's own phrase, such as `Up 3 minutes (healthy)`.
    pub status: String,
    pub health: Option<Health>,
    pub created: Option<Timestamp>,
    pub ports: Vec<PortMapping>,
    pub mounts: Vec<MountPoint>,
    pub networks: Vec<String>,
    pub labels: BTreeMap<String, String>,
    pub owner: Owner,
}

impl Container {
    pub fn short_id(&self) -> &str {
        short_id(&self.id)
    }
}

/// The twelve characters Docker prints for an ID, without any `sha256:` prefix.
pub fn short_id(id: &str) -> &str {
    let hex = id.strip_prefix("sha256:").unwrap_or(id);
    hex.get(..12).unwrap_or(hex)
}

/// Everything `docker inspect` adds that the list endpoint leaves out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ContainerDetails {
    pub id: String,
    pub started: Option<Timestamp>,
    pub finished: Option<Timestamp>,
    pub exit_code: Option<i64>,
    pub error: String,
    pub pid: Option<i64>,
    pub restart_count: i64,
    pub restart_policy: String,
    pub working_dir: String,
    pub user: String,
    pub hostname: String,
    pub entrypoint: Vec<String>,
    pub cmd: Vec<String>,
    pub env: Vec<(String, String)>,
    pub networks: Vec<Endpoint>,
    /// The engine's whole answer, pretty-printed.
    pub raw_json: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub network: String,
    pub ip: String,
    pub gateway: String,
    pub mac: String,
    pub aliases: Vec<String>,
}

/// One sample of a container's resource use. Rates are already per second.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StatsSample {
    pub at: Timestamp,
    /// Percent of one core, so 250.0 is two and a half cores.
    pub cpu_percent: f64,
    pub memory: u64,
    pub memory_limit: u64,
    pub net_rx_rate: f64,
    pub net_tx_rate: f64,
    pub block_read_rate: f64,
    pub block_write_rate: f64,
    pub pids: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Image {
    pub id: String,
    /// `repository:tag` names. Empty for a dangling image.
    pub tags: Vec<String>,
    pub digests: Vec<String>,
    pub size: u64,
    pub created: Option<Timestamp>,
    /// How many containers, running or not, use the image.
    pub containers: usize,
    pub labels: BTreeMap<String, String>,
}

impl Image {
    pub fn is_dangling(&self) -> bool {
        self.tags.is_empty()
    }

    /// The first tag, or the short ID of an untagged image.
    pub fn display_name(&self) -> &str {
        self.tags.first().map_or_else(|| short_id(&self.id), String::as_str)
    }

    /// Splits `registry:5000/name:tag` into name and tag, or `name@sha256:…` into name and digest.
    pub fn split_tag(reference: &str) -> (&str, &str) {
        if let Some(split) = reference.split_once('@') {
            return split;
        }
        match reference.rsplit_once(':') {
            Some((name, tag)) if !tag.contains('/') => (name, tag),
            _ => (reference, "latest"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ImageLayer {
    pub created: Option<Timestamp>,
    pub created_by: String,
    pub size: u64,
    pub comment: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ImageDetails {
    pub id: String,
    pub os: String,
    pub arch: String,
    pub author: String,
    pub entrypoint: Vec<String>,
    pub cmd: Vec<String>,
    pub env: Vec<(String, String)>,
    pub exposed_ports: Vec<String>,
    pub working_dir: String,
    pub user: String,
    /// Newest layer first, as `docker history` lists them.
    pub layers: Vec<ImageLayer>,
    pub raw_json: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Volume {
    pub name: String,
    pub driver: String,
    pub mountpoint: String,
    pub scope: String,
    pub created: Option<Timestamp>,
    pub labels: BTreeMap<String, String>,
    pub options: BTreeMap<String, String>,
    /// Bytes on disk. `None` until the engine has measured it, which can take a while.
    pub size: Option<u64>,
    /// Names of the containers that mount it.
    pub used_by: Vec<String>,
}

impl Volume {
    /// A volume Docker named itself: 64 hexadecimal characters.
    pub fn is_anonymous(&self) -> bool {
        self.name.len() == 64 && self.name.bytes().all(|b| b.is_ascii_hexdigit())
    }

    pub fn display_name(&self) -> &str {
        if self.is_anonymous() { short_id(&self.name) } else { &self.name }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Network {
    pub id: String,
    pub name: String,
    pub driver: String,
    pub scope: String,
    pub created: Option<Timestamp>,
    pub internal: bool,
    pub attachable: bool,
    pub ipv6: bool,
    pub subnets: Vec<Subnet>,
    pub labels: BTreeMap<String, String>,
    pub containers: Vec<NetworkMember>,
}

impl Network {
    /// Networks the engine creates and refuses to delete.
    pub fn is_builtin(&self) -> bool {
        matches!(self.name.as_str(), "bridge" | "host" | "none")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subnet {
    pub subnet: String,
    pub gateway: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkMember {
    pub id: String,
    pub name: String,
    pub ipv4: String,
    pub ipv6: String,
    pub mac: String,
}

/// A Compose project, assembled from its containers' labels.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeProject {
    pub name: String,
    /// From `com.docker.compose.project.config_files`.
    pub config_files: Vec<String>,
    pub working_dir: String,
    /// Container IDs, sorted by service name.
    pub containers: Vec<String>,
    pub running: usize,
}

impl ComposeProject {
    /// Groups `containers` by Compose project, in name order.
    pub fn from_containers(containers: &[Container]) -> Vec<ComposeProject> {
        let mut groups: BTreeMap<&str, Vec<(&str, &Container)>> = BTreeMap::new();
        for c in containers {
            if let Owner::Compose { project, service } = &c.owner {
                groups.entry(project).or_default().push((service, c));
            }
        }
        groups
            .into_iter()
            .map(|(name, mut members)| {
                members.sort_by(|a, b| (a.0, &a.1.name).cmp(&(b.0, &b.1.name)));
                let label = |key: &str| members.iter().find_map(|(_, c)| c.labels.get(key)).cloned().unwrap_or_default();
                ComposeProject {
                    name: name.to_owned(),
                    config_files: label("com.docker.compose.project.config_files")
                        .split(',')
                        .filter(|f| !f.is_empty())
                        .map(str::to_owned)
                        .collect(),
                    working_dir: label("com.docker.compose.project.working_dir"),
                    running: members.iter().filter(|(_, c)| c.state == ContainerState::Running).count(),
                    containers: members.into_iter().map(|(_, c)| c.id.clone()).collect(),
                }
            })
            .collect()
    }
}

/// Space the engine uses, and how much of it a prune would free.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskUsage {
    pub images: Usage,
    pub containers: Usage,
    pub volumes: Usage,
    pub build_cache: Usage,
}

impl DiskUsage {
    pub fn total(&self) -> u64 {
        self.parts().iter().map(|u| u.size).sum()
    }

    pub fn reclaimable(&self) -> u64 {
        self.parts().iter().map(|u| u.reclaimable).sum()
    }

    fn parts(&self) -> [Usage; 4] {
        [self.images, self.containers, self.volumes, self.build_cache]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub count: usize,
    pub active: usize,
    pub size: u64,
    pub reclaimable: u64,
}

/// An entry in the engine's event stream.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineEvent {
    pub at: Timestamp,
    /// `container`, `image`, `volume`, `network`…
    pub kind: String,
    /// `start`, `die`, `pull`…
    pub action: String,
    pub actor: String,
    pub actor_name: String,
}

/// What to create when the user runs an image.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSpec {
    pub image: String,
    /// Empty lets Docker pick one.
    pub name: String,
    /// Split by shell rules already; empty uses the image's command.
    pub command: Vec<String>,
    pub env: Vec<(String, String)>,
    pub ports: Vec<PortMapping>,
    pub mounts: Vec<MountPoint>,
    pub network: Option<String>,
    /// `no`, `always`, `unless-stopped` or `on-failure`.
    pub restart_policy: String,
    pub auto_remove: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    #[test]
    fn owner_prefers_aspire_over_compose() {
        let both = labels(&[(Owner::ASPIRE_NAME_LABEL, "cache-abc"), (Owner::COMPOSE_PROJECT_LABEL, "web")]);
        assert_eq!(Owner::from_labels(&both), Owner::Aspire { resource: "cache-abc".into() });
        assert_eq!(Owner::from_labels(&BTreeMap::new()), Owner::None);
    }

    #[test]
    fn compose_projects_group_sort_and_count() {
        let make = |id: &str, project: &str, service: &str, state| Container {
            id: id.into(),
            name: format!("{project}-{service}-1"),
            state,
            owner: Owner::Compose { project: project.into(), service: service.into() },
            labels: labels(&[("com.docker.compose.project.config_files", "/a/compose.yml,/a/dev.yml")]),
            ..Container::default()
        };
        let projects = ComposeProject::from_containers(&[
            make("2", "shop", "web", ContainerState::Running),
            make("1", "shop", "db", ContainerState::Exited),
            make("3", "blog", "app", ContainerState::Running),
            Container::default(),
        ]);
        assert_eq!(projects.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["blog", "shop"]);
        assert_eq!(projects[1].containers, ["1", "2"], "db sorts before web");
        assert_eq!(projects[1].running, 1);
        assert_eq!(projects[1].config_files.len(), 2);
    }

    #[test]
    fn image_tags_split_at_the_tag_not_the_registry_port() {
        assert_eq!(Image::split_tag("localhost:5000/app"), ("localhost:5000/app", "latest"));
        assert_eq!(Image::split_tag("localhost:5000/app:v2"), ("localhost:5000/app", "v2"));
        assert_eq!(Image::split_tag("redis"), ("redis", "latest"));
        assert_eq!(Image::split_tag("ghcr.io/org/app@sha256:1eef"), ("ghcr.io/org/app", "sha256:1eef"));
    }

    #[test]
    fn short_ids_never_panic() {
        assert_eq!(short_id("sha256:0123456789abcdef"), "0123456789ab");
        assert_eq!(short_id("abc"), "abc");
    }
}
