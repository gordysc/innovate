//! Loading and mapping Docker Engine objects, disk usage, inspects and engine events.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bollard::Docker;
use bollard::errors::Error as BollardError;
use bollard::models::{
    ContainerInspectResponse, ContainerStateStatusEnum, ContainerSummary, ContainerSummaryStateEnum, EventMessage, EventMessageTypeEnum,
    ImageHistoryResponseItem, ImageInspect, ImageSummary, MountPoint as BollardMountPoint, Network as BollardNetwork, NetworkInspect,
    PortSummary, RestartPolicyNameEnum, SystemDataUsageResponse, Volume as BollardVolume,
};
use bollard::query_parameters::{
    DataUsageOptionsBuilder, InspectContainerOptions, InspectImageOptions, InspectNetworkOptions, ListContainersOptionsBuilder,
    ListImagesOptionsBuilder, ListNetworksOptions, ListVolumesOptions,
};
use futures_util::stream::{self, StreamExt};
use innovate_core::docker::{
    Container, ContainerDetails, ContainerState, DiskUsage, Endpoint, EngineEvent, Health, Image, ImageDetails, ImageLayer, MountPoint,
    Network, NetworkMember, Owner, PortMapping, Subnet, Usage, Volume, short_id,
};
use jiff::Timestamp;

/// Which lists an engine event invalidates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefreshSet {
    pub containers: bool,
    pub images: bool,
    pub volumes: bool,
    pub networks: bool,
}

impl RefreshSet {
    pub const ALL: Self = Self { containers: true, images: true, volumes: true, networks: true };

    pub fn is_empty(self) -> bool {
        !(self.containers || self.images || self.volumes || self.networks)
    }

    pub fn merge(&mut self, other: Self) {
        self.containers |= other.containers;
        self.images |= other.images;
        self.volumes |= other.volumes;
        self.networks |= other.networks;
    }
}

/// Result of `/system/df?verbose=true`: aggregate usage plus per-volume sizes.
#[derive(Clone, Debug, Default)]
pub struct DiskReport {
    pub usage: DiskUsage,
    pub volume_sizes: HashMap<String, u64>,
}

pub async fn fetch_containers(docker: &Docker) -> Result<Vec<Container>, BollardError> {
    let opts = ListContainersOptionsBuilder::new().all(true).build();
    let raw = docker.list_containers(Some(opts)).await?;
    Ok(raw.into_iter().map(map_container).collect())
}

pub async fn fetch_images(docker: &Docker, containers: &[Container]) -> Result<Vec<Image>, BollardError> {
    let opts = ListImagesOptionsBuilder::new().all(false).build();
    let raw = docker.list_images(Some(opts)).await?;
    let mut images: Vec<Image> = raw.into_iter().map(map_image).collect();
    apply_image_container_counts(&mut images, containers);
    Ok(images)
}

pub async fn fetch_volumes(
    docker: &Docker,
    containers: &[Container],
    known_sizes: &HashMap<String, u64>,
) -> Result<Vec<Volume>, BollardError> {
    let resp = docker.list_volumes(None::<ListVolumesOptions>).await?;
    let mut volumes: Vec<Volume> = resp.volumes.unwrap_or_default().into_iter().map(map_volume).collect();
    apply_volume_sizes(&mut volumes, known_sizes);
    apply_volume_users(&mut volumes, containers);
    Ok(volumes)
}

pub async fn fetch_networks(docker: &Docker) -> Result<Vec<Network>, BollardError> {
    let raw = docker.list_networks(None::<ListNetworksOptions>).await?;
    // Docker's list endpoint omits attached containers on newer API versions, so inspect each one.
    let inspected: Vec<Network> = stream::iter(raw)
        .map(|summary| async move {
            let id = summary.id.clone().or_else(|| summary.name.clone()).unwrap_or_default();
            if id.is_empty() {
                return map_network_summary(summary);
            }
            match docker.inspect_network(&id, None::<InspectNetworkOptions>).await {
                Ok(detail) => map_network_inspect(detail),
                Err(err) => {
                    tracing::debug!(network = %id, %err, "inspect_network failed during list refresh");
                    map_network_summary(summary)
                }
            }
        })
        .buffered(8)
        .collect()
        .await;
    Ok(inspected)
}

pub async fn fetch_disk_usage(docker: &Docker) -> Result<DiskReport, BollardError> {
    let opts = DataUsageOptionsBuilder::new().verbose(true).build();
    let resp = docker.df(Some(opts)).await?;
    Ok(map_disk_usage(&resp))
}

pub async fn fetch_container_details(docker: &Docker, id: &str) -> Result<ContainerDetails, BollardError> {
    let resp = docker.inspect_container(id, None::<InspectContainerOptions>).await?;
    Ok(map_container_details(resp, id))
}

pub async fn fetch_image_details(docker: &Docker, id: &str) -> Result<ImageDetails, BollardError> {
    let (inspect_res, history_res) = tokio::join!(docker.inspect_image(id, None::<InspectImageOptions>), docker.image_history(id));
    let inspect = inspect_res?;
    let history = history_res.unwrap_or_default();
    Ok(map_image_details(inspect, history, id))
}

/// Recomputes `Image.containers` from `containers`. Returns `true` if any count changed.
pub fn apply_image_container_counts(images: &mut [Image], containers: &[Container]) -> bool {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for c in containers {
        if !c.image_id.is_empty() {
            *counts.entry(c.image_id.as_str()).or_default() += 1;
        }
    }
    let mut changed = false;
    for img in images {
        let count = counts.get(img.id.as_str()).copied().unwrap_or(0);
        if img.containers != count {
            img.containers = count;
            changed = true;
        }
    }
    changed
}

/// Recomputes `Volume.used_by` (container names) from `containers`. Returns `true` if any changed.
pub fn apply_volume_users(volumes: &mut [Volume], containers: &[Container]) -> bool {
    let mut users: HashMap<&str, BTreeSet<&str>> = HashMap::new();
    for c in containers {
        for mount in &c.mounts {
            if mount.kind == "volume" && !mount.source.is_empty() {
                users.entry(mount.source.as_str()).or_default().insert(c.name.as_str());
            }
        }
    }
    let mut changed = false;
    for vol in volumes {
        let next: Vec<String> = users.get(vol.name.as_str()).map(|set| set.iter().map(|s| (*s).to_owned()).collect()).unwrap_or_default();
        if vol.used_by != next {
            vol.used_by = next;
            changed = true;
        }
    }
    changed
}

/// Merges measured volume sizes into `volumes`. Returns `true` if any size changed.
pub fn apply_volume_sizes(volumes: &mut [Volume], sizes: &HashMap<String, u64>) -> bool {
    let mut changed = false;
    for vol in volumes {
        if let Some(&bytes) = sizes.get(&vol.name)
            && vol.size != Some(bytes)
        {
            vol.size = Some(bytes);
            changed = true;
        }
    }
    changed
}

// Pure mappers

pub fn map_container(c: ContainerSummary) -> Container {
    let id = c.id.unwrap_or_default();
    let name = c
        .names
        .as_deref()
        .and_then(|names| names.first())
        .map(|n| n.trim_start_matches('/').to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| short_id(&id).to_owned());
    let status = c.status.unwrap_or_default();
    let health = parse_health_from_status(&status);
    let labels: BTreeMap<String, String> = c.labels.unwrap_or_default().into_iter().collect();
    let owner = Owner::from_labels(&labels);

    let mut networks: Vec<String> = c.network_settings.and_then(|ns| ns.networks).map(|map| map.into_keys().collect()).unwrap_or_default();
    networks.sort();

    let mut ports: Vec<PortMapping> = c.ports.unwrap_or_default().into_iter().map(map_port).collect();
    ports.sort_by(|a, b| {
        (a.container_port, a.host_port, &a.host_ip, &a.protocol).cmp(&(b.container_port, b.host_port, &b.host_ip, &b.protocol))
    });

    let mounts = c.mounts.unwrap_or_default().into_iter().map(map_mount).collect();

    Container {
        id,
        name,
        image: c.image.unwrap_or_default(),
        image_id: c.image_id.unwrap_or_default(),
        command: c.command.unwrap_or_default(),
        state: map_container_state(c.state),
        status,
        health,
        created: c.created.and_then(|s| Timestamp::from_second(s).ok()),
        ports,
        mounts,
        networks,
        labels,
        owner,
    }
}

fn map_container_state(state: Option<ContainerSummaryStateEnum>) -> ContainerState {
    match state {
        Some(ContainerSummaryStateEnum::RUNNING | ContainerSummaryStateEnum::STOPPING) => ContainerState::Running,
        Some(ContainerSummaryStateEnum::RESTARTING) => ContainerState::Restarting,
        Some(ContainerSummaryStateEnum::PAUSED) => ContainerState::Paused,
        Some(ContainerSummaryStateEnum::CREATED) => ContainerState::Created,
        Some(ContainerSummaryStateEnum::REMOVING) => ContainerState::Removing,
        Some(ContainerSummaryStateEnum::DEAD) => ContainerState::Dead,
        Some(ContainerSummaryStateEnum::EXITED | ContainerSummaryStateEnum::STOPPED | ContainerSummaryStateEnum::EMPTY) | None => {
            ContainerState::Exited
        }
    }
}

pub fn parse_health_from_status(status: &str) -> Option<Health> {
    if status.contains("(health: starting)") {
        Some(Health::Starting)
    } else if status.contains("(healthy)") {
        Some(Health::Healthy)
    } else if status.contains("(unhealthy)") {
        Some(Health::Unhealthy)
    } else {
        None
    }
}

fn map_port(p: PortSummary) -> PortMapping {
    let protocol = p.typ.map(|t| t.to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "tcp".to_owned());
    PortMapping { container_port: p.private_port, host_port: p.public_port, host_ip: p.ip.filter(|s| !s.is_empty()), protocol }
}

fn map_mount(m: BollardMountPoint) -> MountPoint {
    let kind = m.typ.map(|t| t.to_string()).unwrap_or_default();
    let source =
        if kind == "volume" { m.name.filter(|s| !s.is_empty()).or(m.source).unwrap_or_default() } else { m.source.unwrap_or_default() };
    MountPoint { kind, source, target: m.destination.unwrap_or_default(), read_only: !m.rw.unwrap_or(true) }
}

pub fn map_image(img: ImageSummary) -> Image {
    let tags = img.repo_tags.into_iter().filter(|t| !t.is_empty() && t != "<none>:<none>").collect();
    let digests = img.repo_digests.into_iter().filter(|d| !d.is_empty() && d != "<none>@<none>").collect();
    Image {
        id: img.id,
        tags,
        digests,
        size: img.size.max(0) as u64,
        created: Timestamp::from_second(img.created).ok(),
        containers: img.containers.max(0) as usize,
        labels: img.labels.into_iter().collect(),
    }
}

pub fn map_volume(v: BollardVolume) -> Volume {
    let size = v.usage_data.and_then(|u| (u.size >= 0).then_some(u.size as u64));
    Volume {
        name: v.name,
        driver: v.driver,
        mountpoint: v.mountpoint,
        scope: v.scope.map(|s| s.to_string()).unwrap_or_default(),
        created: v.created_at.as_deref().and_then(parse_timestamp),
        labels: v.labels.into_iter().collect(),
        options: v.options.into_iter().collect(),
        size,
        used_by: Vec::new(),
    }
}

pub fn map_network_inspect(n: NetworkInspect) -> Network {
    let subnets = n
        .ipam
        .and_then(|ipam| ipam.config)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|cfg| {
            let subnet = cfg.subnet.unwrap_or_default();
            let gateway = cfg.gateway.unwrap_or_default();
            if subnet.is_empty() && gateway.is_empty() { None } else { Some(Subnet { subnet, gateway }) }
        })
        .collect();

    let mut containers: Vec<NetworkMember> = n
        .containers
        .unwrap_or_default()
        .into_iter()
        .map(|(id, ep)| NetworkMember {
            id,
            name: ep.name.unwrap_or_default(),
            ipv4: ep.ipv4_address.unwrap_or_default(),
            ipv6: ep.ipv6_address.unwrap_or_default(),
            mac: ep.mac_address.unwrap_or_default(),
        })
        .collect();
    containers.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));

    Network {
        id: n.id.unwrap_or_default(),
        name: n.name.unwrap_or_default(),
        driver: n.driver.unwrap_or_default(),
        scope: n.scope.unwrap_or_default(),
        created: n.created.as_deref().and_then(parse_timestamp),
        internal: n.internal.unwrap_or(false),
        attachable: n.attachable.unwrap_or(false),
        ipv6: n.enable_ipv6.unwrap_or(false),
        subnets,
        labels: n.labels.unwrap_or_default().into_iter().collect(),
        containers,
    }
}

fn map_network_summary(n: BollardNetwork) -> Network {
    let subnets = n
        .ipam
        .and_then(|ipam| ipam.config)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|cfg| {
            let subnet = cfg.subnet.unwrap_or_default();
            let gateway = cfg.gateway.unwrap_or_default();
            if subnet.is_empty() && gateway.is_empty() { None } else { Some(Subnet { subnet, gateway }) }
        })
        .collect();

    Network {
        id: n.id.unwrap_or_default(),
        name: n.name.unwrap_or_default(),
        driver: n.driver.unwrap_or_default(),
        scope: n.scope.unwrap_or_default(),
        created: n.created.as_deref().and_then(parse_timestamp),
        internal: n.internal.unwrap_or(false),
        attachable: n.attachable.unwrap_or(false),
        ipv6: n.enable_ipv6.unwrap_or(false),
        subnets,
        labels: n.labels.unwrap_or_default().into_iter().collect(),
        containers: Vec::new(),
    }
}

pub fn map_disk_usage(resp: &SystemDataUsageResponse) -> DiskReport {
    let to_usage = |active: Option<i64>, total: Option<i64>, size: Option<i64>, reclaimable: Option<i64>| Usage {
        count: total.unwrap_or(0).max(0) as usize,
        active: active.unwrap_or(0).max(0) as usize,
        size: size.unwrap_or(0).max(0) as u64,
        reclaimable: reclaimable.unwrap_or(0).max(0) as u64,
    };

    let images =
        resp.image_usage.as_ref().map(|u| to_usage(u.active_count, u.total_count, u.total_size, u.reclaimable)).unwrap_or_default();
    let containers =
        resp.container_usage.as_ref().map(|u| to_usage(u.active_count, u.total_count, u.total_size, u.reclaimable)).unwrap_or_default();
    let volumes =
        resp.volume_usage.as_ref().map(|u| to_usage(u.active_count, u.total_count, u.total_size, u.reclaimable)).unwrap_or_default();
    let build_cache =
        resp.build_cache_usage.as_ref().map(|u| to_usage(u.active_count, u.total_count, u.total_size, u.reclaimable)).unwrap_or_default();

    let mut volume_sizes = HashMap::new();
    if let Some(items) = resp.volume_usage.as_ref().and_then(|v| v.items.as_ref()) {
        for item in items {
            if let Some(name) = item.get("Name").and_then(|v| v.as_str())
                && let Some(size) = item.get("UsageData").and_then(|u| u.get("Size")).and_then(|s| s.as_i64())
                && size >= 0
            {
                volume_sizes.insert(name.to_owned(), size as u64);
            }
        }
    }

    DiskReport { usage: DiskUsage { images, containers, volumes, build_cache }, volume_sizes }
}

pub fn map_container_details(resp: ContainerInspectResponse, fallback_id: &str) -> ContainerDetails {
    let raw_json = serde_json::to_string_pretty(&resp).unwrap_or_default();
    let state = resp.state.as_ref();
    let started = state.and_then(|s| s.started_at.as_deref()).and_then(parse_timestamp);
    let finished = state.and_then(|s| s.finished_at.as_deref()).and_then(parse_timestamp);
    let has_exited = finished.is_some()
        || matches!(state.and_then(|s| s.status), Some(ContainerStateStatusEnum::EXITED | ContainerStateStatusEnum::DEAD));
    let exit_code = if has_exited { state.and_then(|s| s.exit_code) } else { None };
    let restart_policy = resp
        .host_config
        .as_ref()
        .and_then(|h| h.restart_policy.as_ref())
        .map(|rp| {
            let name = match rp.name {
                Some(RestartPolicyNameEnum::ALWAYS) => "always",
                Some(RestartPolicyNameEnum::UNLESS_STOPPED) => "unless-stopped",
                Some(RestartPolicyNameEnum::ON_FAILURE) => "on-failure",
                Some(RestartPolicyNameEnum::NO) | Some(RestartPolicyNameEnum::EMPTY) | None => "no",
            };
            match (name, rp.maximum_retry_count) {
                ("on-failure", Some(max)) if max > 0 => format!("on-failure:{max}"),
                _ => name.to_owned(),
            }
        })
        .unwrap_or_else(|| "no".to_owned());

    let config = resp.config.as_ref();
    let env = config.and_then(|c| c.env.as_ref()).map(|vars| vars.iter().map(|s| split_env(s)).collect()).unwrap_or_default();

    let mut networks: Vec<Endpoint> = resp
        .network_settings
        .as_ref()
        .and_then(|ns| ns.networks.as_ref())
        .map(|map| {
            map.iter()
                .map(|(name, ep)| Endpoint {
                    network: name.clone(),
                    ip: ep.ip_address.clone().unwrap_or_default(),
                    gateway: ep.gateway.clone().unwrap_or_default(),
                    mac: ep.mac_address.clone().unwrap_or_default(),
                    aliases: ep.aliases.clone().unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    networks.sort_by(|a, b| a.network.cmp(&b.network));

    ContainerDetails {
        id: resp.id.unwrap_or_else(|| fallback_id.to_owned()),
        started,
        finished,
        exit_code,
        error: state.and_then(|s| s.error.clone()).unwrap_or_default(),
        pid: state.and_then(|s| s.pid).filter(|&p| p > 0),
        restart_count: resp.restart_count.unwrap_or(0),
        restart_policy,
        working_dir: config.and_then(|c| c.working_dir.clone()).unwrap_or_default(),
        user: config.and_then(|c| c.user.clone()).unwrap_or_default(),
        hostname: config.and_then(|c| c.hostname.clone()).unwrap_or_default(),
        entrypoint: config.and_then(|c| c.entrypoint.clone()).unwrap_or_default(),
        cmd: config.and_then(|c| c.cmd.clone()).unwrap_or_default(),
        env,
        networks,
        raw_json,
    }
}

pub fn map_image_details(inspect: ImageInspect, history: Vec<ImageHistoryResponseItem>, fallback_id: &str) -> ImageDetails {
    let raw_json = serde_json::to_string_pretty(&inspect).unwrap_or_default();
    let config = inspect.config.as_ref();
    let env = config.and_then(|c| c.env.as_ref()).map(|vars| vars.iter().map(|s| split_env(s)).collect()).unwrap_or_default();
    let mut exposed_ports = config.and_then(|c| c.exposed_ports.clone()).unwrap_or_default();
    exposed_ports.sort();

    let layers = history
        .into_iter()
        .map(|item| ImageLayer {
            created: Timestamp::from_second(item.created).ok(),
            created_by: item.created_by,
            size: item.size.max(0) as u64,
            comment: item.comment,
        })
        .collect();

    ImageDetails {
        id: inspect.id.unwrap_or_else(|| fallback_id.to_owned()),
        os: inspect.os.unwrap_or_default(),
        arch: inspect.architecture.unwrap_or_default(),
        author: inspect.author.unwrap_or_default(),
        entrypoint: config.and_then(|c| c.entrypoint.clone()).unwrap_or_default(),
        cmd: config.and_then(|c| c.cmd.clone()).unwrap_or_default(),
        env,
        exposed_ports,
        working_dir: config.and_then(|c| c.working_dir.clone()).unwrap_or_default(),
        user: config.and_then(|c| c.user.clone()).unwrap_or_default(),
        layers,
        raw_json,
    }
}

/// Filters and maps a raw Docker event into an [`EngineEvent`].
///
/// Drops `exec_*` and `health_status: healthy` noise.
pub fn map_engine_event(msg: &EventMessage) -> Option<EngineEvent> {
    let action = msg.action.as_deref()?.trim();
    if action.is_empty() || action.starts_with("exec_") || action == "health_status: healthy" {
        return None;
    }
    let kind = msg.typ.map(|t| t.to_string()).unwrap_or_default();
    if kind.is_empty() {
        return None;
    }

    let at = msg
        .time_nano
        .and_then(|ns| Timestamp::from_nanosecond(i128::from(ns)).ok())
        .or_else(|| msg.time.and_then(|s| Timestamp::from_second(s).ok()))
        .unwrap_or_else(Timestamp::now);

    let actor = msg.actor.as_ref().and_then(|a| a.id.clone()).unwrap_or_default();
    let attrs = msg.actor.as_ref().and_then(|a| a.attributes.as_ref());
    let actor_name = attrs
        .and_then(|a| a.get("name"))
        .filter(|s| !s.is_empty())
        .cloned()
        .or_else(|| if kind == "image" && !actor.is_empty() { Some(actor.clone()) } else { None })
        .unwrap_or_else(|| short_id(&actor).to_owned());

    Some(EngineEvent { at, kind, action: action.to_owned(), actor, actor_name })
}

/// Determines which cached lists need refreshing after an engine event.
pub fn affected_lists(msg: &EventMessage) -> RefreshSet {
    let action = msg.action.as_deref().unwrap_or("");
    let base_action = action.split(':').next().unwrap_or(action).trim();

    match msg.typ {
        Some(EventMessageTypeEnum::CONTAINER) => match base_action {
            "create" | "destroy" => RefreshSet::ALL,
            "start" | "stop" | "die" | "kill" | "oom" | "restart" => {
                RefreshSet { containers: true, networks: true, ..RefreshSet::default() }
            }
            "rename" => RefreshSet { containers: true, volumes: true, networks: true, images: false },
            "pause" | "unpause" | "update" | "health_status" => RefreshSet { containers: true, ..RefreshSet::default() },
            // Noise events (exec_*, attach, top, resize, copy, etc.) don't change any list.
            _ => RefreshSet::default(),
        },
        Some(EventMessageTypeEnum::IMAGE) => match base_action {
            "pull" | "delete" | "tag" | "untag" | "import" | "load" | "prune" => RefreshSet { images: true, ..RefreshSet::default() },
            _ => RefreshSet::default(),
        },
        Some(EventMessageTypeEnum::VOLUME) => match base_action {
            "create" | "destroy" | "mount" | "unmount" | "prune" => RefreshSet { volumes: true, ..RefreshSet::default() },
            _ => RefreshSet::default(),
        },
        Some(EventMessageTypeEnum::NETWORK) => match base_action {
            "connect" | "disconnect" => RefreshSet { containers: true, networks: true, ..RefreshSet::default() },
            "create" | "destroy" | "prune" => RefreshSet { networks: true, ..RefreshSet::default() },
            _ => RefreshSet::default(),
        },
        _ => RefreshSet::default(),
    }
}

/// Returns the container ID if this event indicates a container just started or restarted.
pub fn restarted_container_id(msg: &EventMessage) -> Option<&str> {
    if msg.typ != Some(EventMessageTypeEnum::CONTAINER) {
        return None;
    }
    match msg.action.as_deref() {
        Some("start" | "restart") => msg.actor.as_ref()?.id.as_deref(),
        _ => None,
    }
}

/// Parses an RFC 3339 timestamp string, treating Docker's zero sentinel (`0001-01-01T00:00:00Z`) as `None`.
pub fn parse_timestamp(raw: &str) -> Option<Timestamp> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("0001-01-01") {
        return None;
    }
    trimmed.parse::<Timestamp>().ok()
}

fn split_env(entry: &str) -> (String, String) {
    match entry.split_once('=') {
        Some((k, v)) => (k.to_owned(), v.to_owned()),
        None => (entry.to_owned(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use bollard::models::{
        BuildCacheDiskUsage, ContainersDiskUsage, EndpointResource, EventActor, ImagesDiskUsage, Ipam, IpamConfig, PortSummaryTypeEnum,
        VolumesDiskUsage,
    };

    use super::*;

    #[test]
    fn maps_container_summary_with_owner_health_ports_and_volume_name() {
        let mut labels = HashMap::new();
        labels.insert(Owner::COMPOSE_PROJECT_LABEL.into(), "blog".into());
        labels.insert(Owner::COMPOSE_SERVICE_LABEL.into(), "web".into());

        let summary = ContainerSummary {
            id: Some("0123456789abcdef0123456789abcdef".into()),
            names: Some(vec!["/blog-web-1".into()]),
            image: Some("ghost:6-alpine".into()),
            image_id: Some("sha256:aaa".into()),
            command: Some("node index.js".into()),
            created: Some(1_780_000_000),
            state: Some(ContainerSummaryStateEnum::RUNNING),
            status: Some("Up 2 hours (healthy)".into()),
            ports: Some(vec![PortSummary {
                ip: Some("127.0.0.1".into()),
                private_port: 2368,
                public_port: Some(8080),
                typ: Some(PortSummaryTypeEnum::TCP),
            }]),
            mounts: Some(vec![
                BollardMountPoint {
                    typ: Some("volume".into()),
                    name: Some("blog_content".into()),
                    source: Some("/var/lib/docker/volumes/blog_content/_data".into()),
                    destination: Some("/var/lib/ghost/content".into()),
                    rw: Some(true),
                    ..Default::default()
                },
                BollardMountPoint {
                    typ: Some("bind".into()),
                    name: None,
                    source: Some("/host/cfg".into()),
                    destination: Some("/etc/cfg".into()),
                    rw: Some(false),
                    ..Default::default()
                },
            ]),
            labels: Some(labels),
            ..Default::default()
        };

        let c = map_container(summary);
        assert_eq!(c.name, "blog-web-1");
        assert_eq!(c.state, ContainerState::Running);
        assert_eq!(c.health, Some(Health::Healthy));
        assert_eq!(c.owner, Owner::Compose { project: "blog".into(), service: "web".into() });
        assert_eq!(c.ports[0].host_port, Some(8080));
        assert_eq!(c.mounts[0].kind, "volume");
        assert_eq!(c.mounts[0].source, "blog_content");
        assert!(!c.mounts[0].read_only);
        assert_eq!(c.mounts[1].source, "/host/cfg");
        assert!(c.mounts[1].read_only);
    }

    #[test]
    fn computes_image_container_counts_and_volume_users() {
        let c1 = Container {
            id: "c1".into(),
            name: "db".into(),
            image_id: "sha256:pg".into(),
            mounts: vec![MountPoint { kind: "volume".into(), source: "pgdata".into(), target: "/data".into(), read_only: false }],
            ..Container::default()
        };
        let c2 = Container {
            id: "c2".into(),
            name: "backup".into(),
            image_id: "sha256:pg".into(),
            mounts: vec![MountPoint { kind: "volume".into(), source: "pgdata".into(), target: "/backup".into(), read_only: true }],
            ..Container::default()
        };

        let mut images =
            vec![Image { id: "sha256:pg".into(), ..Image::default() }, Image { id: "sha256:unused".into(), ..Image::default() }];
        assert!(apply_image_container_counts(&mut images, &[c1.clone(), c2.clone()]));
        assert_eq!(images[0].containers, 2);
        assert_eq!(images[1].containers, 0);

        let mut volumes = vec![Volume { name: "pgdata".into(), ..Volume::default() }];
        assert!(apply_volume_users(&mut volumes, &[c1, c2]));
        assert_eq!(volumes[0].used_by, vec!["backup", "db"]);
    }

    #[test]
    fn maps_network_inspect_members_and_subnets() {
        let mut members = HashMap::new();
        members.insert(
            "cid1".into(),
            EndpointResource {
                name: Some("web".into()),
                ipv4_address: Some("172.20.0.2/16".into()),
                mac_address: Some("02:42:ac:14:00:02".into()),
                ..Default::default()
            },
        );
        let net = map_network_inspect(NetworkInspect {
            id: Some("nid".into()),
            name: Some("app_net".into()),
            driver: Some("bridge".into()),
            scope: Some("local".into()),
            attachable: Some(true),
            ipam: Some(Ipam {
                config: Some(vec![IpamConfig {
                    subnet: Some("172.20.0.0/16".into()),
                    gateway: Some("172.20.0.1".into()),
                    ..Default::default()
                }]),
                ..Default::default()
            }),
            containers: Some(members),
            ..Default::default()
        });
        assert_eq!(net.subnets, vec![Subnet { subnet: "172.20.0.0/16".into(), gateway: "172.20.0.1".into() }]);
        assert_eq!(net.containers.len(), 1);
        assert_eq!(net.containers[0].name, "web");
        assert_eq!(net.containers[0].ipv4, "172.20.0.2/16");
    }

    #[test]
    fn maps_disk_usage_and_extracts_volume_sizes() {
        let resp = SystemDataUsageResponse {
            image_usage: Some(ImagesDiskUsage {
                active_count: Some(2),
                total_count: Some(5),
                total_size: Some(1_000),
                reclaimable: Some(600),
                items: None,
            }),
            container_usage: Some(ContainersDiskUsage {
                active_count: Some(1),
                total_count: Some(3),
                total_size: Some(300),
                reclaimable: Some(100),
                items: None,
            }),
            volume_usage: Some(VolumesDiskUsage {
                active_count: Some(1),
                total_count: Some(2),
                total_size: Some(500),
                reclaimable: Some(200),
                items: Some(vec![serde_json::json!({
                    "Name": "pgdata",
                    "UsageData": { "RefCount": 1, "Size": 300 }
                })]),
            }),
            build_cache_usage: Some(BuildCacheDiskUsage {
                active_count: Some(0),
                total_count: Some(4),
                total_size: Some(400),
                reclaimable: Some(400),
                items: None,
            }),
        };
        let report = map_disk_usage(&resp);
        assert_eq!(report.usage.images.count, 5);
        assert_eq!(report.usage.reclaimable(), 1_300);
        assert_eq!(report.volume_sizes.get("pgdata"), Some(&300));
    }

    #[test]
    fn filters_noisy_engine_events_and_scopes_refreshes() {
        let make = |typ, action: &str| EventMessage {
            typ: Some(typ),
            action: Some(action.into()),
            actor: Some(EventActor {
                id: Some("abcdef0123456789".into()),
                attributes: Some(HashMap::from([("name".into(), "cache".into())])),
            }),
            time: Some(1_780_000_000),
            ..Default::default()
        };

        assert!(map_engine_event(&make(EventMessageTypeEnum::CONTAINER, "exec_create: /bin/sh")).is_none());
        assert!(map_engine_event(&make(EventMessageTypeEnum::CONTAINER, "exec_start: /bin/sh")).is_none());
        assert!(map_engine_event(&make(EventMessageTypeEnum::CONTAINER, "health_status: healthy")).is_none());

        let unhealthy = map_engine_event(&make(EventMessageTypeEnum::CONTAINER, "health_status: unhealthy")).expect("unhealthy kept");
        assert_eq!(unhealthy.actor_name, "cache");
        assert_eq!(unhealthy.action, "health_status: unhealthy");

        assert_eq!(affected_lists(&make(EventMessageTypeEnum::CONTAINER, "exec_start")), RefreshSet::default());
        assert_eq!(affected_lists(&make(EventMessageTypeEnum::IMAGE, "pull")), RefreshSet { images: true, ..RefreshSet::default() });
        assert_eq!(affected_lists(&make(EventMessageTypeEnum::VOLUME, "create")), RefreshSet { volumes: true, ..RefreshSet::default() });
        assert_eq!(
            affected_lists(&make(EventMessageTypeEnum::NETWORK, "connect")),
            RefreshSet { containers: true, networks: true, ..RefreshSet::default() }
        );
    }

    #[test]
    fn parse_timestamp_rejects_docker_zero_time() {
        assert_eq!(parse_timestamp("0001-01-01T00:00:00Z"), None);
        assert!(parse_timestamp("2026-12-19T17:10:00.123456789Z").is_some());
    }
}
