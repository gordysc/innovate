//! User-started Docker operations, pull progress tracking and guaranteed `OpFinished` delivery.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use bollard::Docker;
use bollard::container::LogOutput;
use bollard::errors::Error as BollardError;
use bollard::exec::{CreateExecOptions, StartExecOptions, StartExecResults};
use bollard::models::{
    ContainerCreateBody, CreateImageInfo, HostConfig, Ipam, IpamConfig, Mount, MountType, NetworkConnectRequest, NetworkCreateRequest,
    NetworkDisconnectRequest, PortBinding, RestartPolicy, RestartPolicyNameEnum, VolumeCreateRequest,
};
use bollard::query_parameters::{
    CreateContainerOptionsBuilder, CreateImageOptionsBuilder, InspectImageOptions, KillContainerOptions, PruneBuildOptions,
    PruneContainersOptions, PruneImagesOptionsBuilder, PruneNetworksOptions, PruneVolumesOptionsBuilder, RemoveContainerOptionsBuilder,
    RemoveImageOptionsBuilder, RemoveVolumeOptionsBuilder, RenameContainerOptionsBuilder, RestartContainerOptions, StartContainerOptions,
    StopContainerOptions, TagImageOptionsBuilder,
};
use futures_util::StreamExt;
use innovate_core::docker::{Image, RunSpec, short_id};
use innovate_core::{Event, EventSink, Op, OpId, format};

use crate::connection::friendly_error;
use crate::credentials;

const PROGRESS_THROTTLE: Duration = Duration::from_millis(100);

/// Ensures every user operation emits **exactly one** [`Event::OpFinished`], even if aborted or panicked.
pub struct OpGuard {
    op: OpId,
    events: EventSink,
    finished: bool,
}

impl OpGuard {
    pub fn new(op: OpId, events: EventSink) -> Self {
        Self { op, events, finished: false }
    }

    pub fn progress(&self, fraction: Option<f32>, message: impl Into<String>) {
        (self.events)(Event::OpProgress { op: self.op, fraction, message: message.into() });
    }

    pub fn emit(&self, event: Event) {
        (self.events)(event);
    }

    pub fn finish(mut self, result: Result<Option<String>, String>) {
        self.finished = true;
        (self.events)(Event::OpFinished { op: self.op, result });
    }
}

impl Drop for OpGuard {
    fn drop(&mut self) {
        if !self.finished {
            (self.events)(Event::OpFinished { op: self.op, result: Err("The operation was interrupted.".to_owned()) });
        }
    }
}

/// Immediately fails an operation when no engine connection is available.
pub fn fail_disconnected(op: &Op, events: &EventSink) {
    events(Event::OpFinished { op: op.id, result: Err("Not connected to the Docker Engine.".to_owned()) });
}

// ---------------------------------------------------------------------------
// Pull progress maths (pure)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
struct LayerProgress {
    current: u64,
    total: u64,
    complete: bool,
}

/// Aggregates per-layer download and extract progress from Docker's `create_image` stream.
#[derive(Debug, Default)]
pub struct PullProgress {
    downloads: HashMap<String, LayerProgress>,
    extracts: HashMap<String, LayerProgress>,
    last_status: String,
}

impl PullProgress {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one `CreateImageInfo` frame. Returns `Err` if the engine reported an error detail.
    pub fn update(&mut self, info: &CreateImageInfo) -> Result<(Option<f32>, String), String> {
        if let Some(err) = info.error_detail.as_ref().and_then(|e| e.message.as_deref()) {
            let trimmed = err.trim();
            if !trimmed.is_empty() {
                return Err(crate::connection::rewrite_daemon_message(500, trimmed));
            }
        }

        let status = info.status.as_deref().unwrap_or("").trim();
        let id = info.id.as_deref().unwrap_or("");
        let current = info.progress_detail.as_ref().and_then(|d| d.current).filter(|&v| v >= 0).map(|v| v as u64);
        let total = info.progress_detail.as_ref().and_then(|d| d.total).filter(|&v| v >= 0).map(|v| v as u64);

        if !id.is_empty() {
            match status {
                "Downloading" => {
                    let entry = self.downloads.entry(id.to_owned()).or_default();
                    if let Some(t) = total {
                        entry.total = entry.total.max(t);
                    }
                    if let Some(c) = current {
                        entry.current = c.min(entry.total.max(c));
                    }
                }
                "Download complete" => {
                    let entry = self.downloads.entry(id.to_owned()).or_default();
                    entry.complete = true;
                    if entry.total > 0 {
                        entry.current = entry.total;
                    }
                }
                "Extracting" => {
                    if let Some(dl) = self.downloads.get_mut(id) {
                        dl.complete = true;
                        if dl.total > 0 {
                            dl.current = dl.total;
                        }
                    }
                    let entry = self.extracts.entry(id.to_owned()).or_default();
                    if let Some(t) = total {
                        entry.total = entry.total.max(t);
                    }
                    if let Some(c) = current {
                        entry.current = c.min(entry.total.max(c));
                    }
                }
                "Pull complete" | "Already exists" => {
                    if let Some(dl) = self.downloads.get_mut(id) {
                        dl.complete = true;
                        if dl.total > 0 {
                            dl.current = dl.total;
                        }
                    }
                    if let Some(ex) = self.extracts.get_mut(id) {
                        ex.complete = true;
                        if ex.total > 0 {
                            ex.current = ex.total;
                        }
                    }
                }
                _ => {}
            }
        }

        if !status.is_empty() {
            self.last_status = status.to_owned();
        }

        Ok(self.snapshot())
    }

    pub fn snapshot(&self) -> (Option<f32>, String) {
        let dl_total: u64 = self.downloads.values().map(|l| l.total).sum();
        let dl_curr: u64 = self.downloads.values().map(|l| l.current).sum();
        let ex_total: u64 = self.extracts.values().map(|l| l.total).sum();
        let ex_curr: u64 = self.extracts.values().map(|l| l.current).sum();

        let all_downloaded = !self.downloads.is_empty() && self.downloads.values().all(|l| l.complete);

        if dl_total > 0 && (!all_downloaded || ex_total == 0) {
            let frac = (dl_curr as f64 / dl_total as f64).clamp(0.0, 1.0) as f32;
            let msg = format!("{} of {}", format::bytes(dl_curr), format::bytes(dl_total));
            (Some(frac), msg)
        } else if ex_total > 0 {
            let frac = (ex_curr as f64 / ex_total as f64).clamp(0.0, 1.0) as f32;
            let msg = format!("Extracting {} of {}", format::bytes(ex_curr), format::bytes(ex_total));
            (Some(frac), msg)
        } else {
            (None, self.last_status.clone())
        }
    }
}

/// Splits an image reference for Docker's `POST /images/create` query parameters.
///
/// Digest references (`repo@sha256:...`) keep the full string in `from_image` with no `tag`.
pub fn split_pull_reference(reference: &str) -> (&str, Option<&str>) {
    let trimmed = reference.trim();
    if trimmed.contains('@') {
        (trimmed, None)
    } else {
        let (repo, tag) = Image::split_tag(trimmed);
        (repo, Some(tag))
    }
}

/// Builds Docker's `ContainerCreateBody` from Innovate's [`RunSpec`].
pub fn build_container_create_body(spec: &RunSpec) -> ContainerCreateBody {
    let cmd = (!spec.command.is_empty()).then(|| spec.command.clone());
    let env = (!spec.env.is_empty()).then(|| spec.env.iter().map(|(k, v)| format!("{k}={v}")).collect());

    let mut exposed_ports = Vec::new();
    let mut port_bindings: HashMap<String, Option<Vec<PortBinding>>> = HashMap::new();
    for port in &spec.ports {
        let proto = if port.protocol.is_empty() { "tcp" } else { port.protocol.as_str() };
        let key = format!("{}/{proto}", port.container_port);
        if !exposed_ports.contains(&key) {
            exposed_ports.push(key.clone());
        }
        if let Some(host_port) = port.host_port
            && let Some(list) = port_bindings.entry(key).or_insert_with(|| Some(Vec::new())).as_mut()
        {
            list.push(PortBinding { host_ip: port.host_ip.clone().filter(|s| !s.is_empty()), host_port: Some(host_port.to_string()) });
        }
    }

    let mounts: Vec<Mount> = spec
        .mounts
        .iter()
        .map(|m| {
            let typ = match m.kind.as_str() {
                "bind" => Some(MountType::BIND),
                "tmpfs" => Some(MountType::TMPFS),
                "volume" => Some(MountType::VOLUME),
                _ => None,
            };
            Mount {
                typ,
                source: (!m.source.is_empty()).then(|| m.source.clone()),
                target: Some(m.target.clone()),
                read_only: Some(m.read_only),
                ..Default::default()
            }
        })
        .collect();

    // Docker forbids setting both AutoRemove and a non-"no" RestartPolicy.
    let restart_policy = if spec.auto_remove { None } else { parse_restart_policy(&spec.restart_policy) };

    let host_config = HostConfig {
        port_bindings: (!port_bindings.is_empty()).then_some(port_bindings),
        mounts: (!mounts.is_empty()).then_some(mounts),
        network_mode: spec.network.clone().filter(|s| !s.is_empty()),
        restart_policy,
        auto_remove: spec.auto_remove.then_some(true),
        ..Default::default()
    };

    ContainerCreateBody {
        image: Some(spec.image.clone()),
        cmd,
        env,
        exposed_ports: (!exposed_ports.is_empty()).then_some(exposed_ports),
        host_config: Some(host_config),
        ..Default::default()
    }
}

fn parse_restart_policy(policy: &str) -> Option<RestartPolicy> {
    let trimmed = policy.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("on-failure:") {
        let retries = rest.parse::<i64>().ok();
        return Some(RestartPolicy { name: Some(RestartPolicyNameEnum::ON_FAILURE), maximum_retry_count: retries });
    }
    let name = match trimmed {
        "no" => RestartPolicyNameEnum::NO,
        "always" => RestartPolicyNameEnum::ALWAYS,
        "unless-stopped" => RestartPolicyNameEnum::UNLESS_STOPPED,
        "on-failure" => RestartPolicyNameEnum::ON_FAILURE,
        _ => return None,
    };
    Some(RestartPolicy { name: Some(name), maximum_retry_count: None })
}

/// Formats a prune summary line such as `Removed 2 containers, freed 12.4 MB`.
pub fn format_prune_summary(deleted: usize, singular: &str, reclaimed: i64) -> String {
    let freed = reclaimed.max(0) as u64;
    match (deleted, freed) {
        (0, 0) => "Nothing to remove".to_owned(),
        (0, bytes) => format!("Freed {}", format::bytes(bytes)),
        (n, 0) => format!("Removed {}", format::count(n, singular)),
        (n, bytes) => format!("Removed {}, freed {}", format::count(n, singular), format::bytes(bytes)),
    }
}

// ---------------------------------------------------------------------------
// Operation implementations
// ---------------------------------------------------------------------------

pub async fn start_container(docker: Docker, id: String, guard: OpGuard) {
    let res = docker.start_container(&id, None::<StartContainerOptions>).await.map(|_| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn stop_container(docker: Docker, id: String, guard: OpGuard) {
    let res = docker.stop_container(&id, None::<StopContainerOptions>).await.map(|_| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn restart_container(docker: Docker, id: String, guard: OpGuard) {
    let res = docker.restart_container(&id, None::<RestartContainerOptions>).await.map(|()| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn pause_container(docker: Docker, id: String, guard: OpGuard) {
    let res = docker.pause_container(&id).await.map(|()| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn unpause_container(docker: Docker, id: String, guard: OpGuard) {
    let res = docker.unpause_container(&id).await.map(|()| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn kill_container(docker: Docker, id: String, guard: OpGuard) {
    let res = docker.kill_container(&id, None::<KillContainerOptions>).await.map(|()| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn rename_container(docker: Docker, id: String, name: String, guard: OpGuard) {
    let opts = RenameContainerOptionsBuilder::new().name(&name).build();
    let res = docker.rename_container(&id, opts).await.map(|()| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn remove_container(docker: Docker, id: String, force: bool, volumes: bool, guard: OpGuard) {
    let opts = RemoveContainerOptionsBuilder::new().force(force).v(volumes).build();
    let res = docker.remove_container(&id, Some(opts)).await.map(|()| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn prune_containers(docker: Docker, guard: OpGuard) {
    let res = docker
        .prune_containers(None::<PruneContainersOptions>)
        .await
        .map(|resp| {
            let count = resp.containers_deleted.map_or(0, |v| v.len());
            let freed = resp.space_reclaimed.unwrap_or(0);
            Some(format_prune_summary(count, "container", freed))
        })
        .map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn pull_image_stream(docker: &Docker, reference: &str, guard: &OpGuard) -> Result<(), String> {
    let creds = credentials::lookup_for_image(reference).await;
    let (from_image, tag) = split_pull_reference(reference);
    let mut builder = CreateImageOptionsBuilder::new().from_image(from_image);
    if let Some(tag) = tag {
        builder = builder.tag(tag);
    }

    guard.progress(None, format!("Pulling {reference}"));
    let mut stream = docker.create_image(Some(builder.build()), None, creds);
    let mut tracker = PullProgress::new();
    let mut last_emit = Instant::now() - PROGRESS_THROTTLE;
    let mut last_snapshot: Option<(Option<f32>, String)> = None;

    while let Some(item) = stream.next().await {
        let info = item.map_err(|e| friendly_error(&e))?;
        let snap = tracker.update(&info)?;
        let now = Instant::now();
        if now.duration_since(last_emit) >= PROGRESS_THROTTLE && last_snapshot.as_ref() != Some(&snap) {
            guard.progress(snap.0, snap.1.clone());
            last_snapshot = Some(snap);
            last_emit = now;
        }
    }

    let final_snap = tracker.snapshot();
    if last_snapshot.as_ref() != Some(&final_snap) && !final_snap.1.is_empty() {
        guard.progress(final_snap.0, final_snap.1);
    }
    Ok(())
}

pub async fn pull_image(docker: Docker, reference: String, guard: OpGuard) {
    let res = pull_image_stream(&docker, &reference, &guard).await.map(|()| None);
    guard.finish(res);
}

pub async fn run_container(docker: Docker, spec: RunSpec, guard: OpGuard) {
    let res = run_container_inner(&docker, &spec, &guard).await;
    guard.finish(res);
}

/// Removal options for a container that failed to start: force removal and delete anonymous
/// volumes created with it while leaving named volumes intact.
fn failed_run_remove_options() -> bollard::query_parameters::RemoveContainerOptions {
    RemoveContainerOptionsBuilder::new().force(true).v(true).build()
}

async fn run_container_inner(docker: &Docker, spec: &RunSpec, guard: &OpGuard) -> Result<Option<String>, String> {
    if spec.image.trim().is_empty() {
        return Err("Specify an image to run.".to_owned());
    }

    // Pull image automatically if it isn't present locally.
    match docker.inspect_image(&spec.image, None::<InspectImageOptions>).await {
        Ok(_) => {}
        Err(BollardError::DockerResponseServerError { status_code: 404, .. }) => {
            pull_image_stream(docker, &spec.image, guard).await?;
        }
        Err(err) => return Err(friendly_error(&err)),
    }

    guard.progress(None, "Creating container");
    let opts = if spec.name.trim().is_empty() { None } else { Some(CreateContainerOptionsBuilder::new().name(spec.name.trim()).build()) };
    let body = build_container_create_body(spec);
    let created = docker.create_container(opts, body).await.map_err(|e| friendly_error(&e))?;

    guard.progress(None, "Starting container");
    if let Err(err) = docker.start_container(&created.id, None::<StartContainerOptions>).await {
        // Clean up the newly created container and its anonymous volumes so failed runs leave no orphans.
        let rm_opts = failed_run_remove_options();
        if let Err(rm_err) = docker.remove_container(&created.id, Some(rm_opts)).await {
            tracing::warn!(id = %created.id, %rm_err, "failed to clean up container after start error");
        }
        return Err(friendly_error(&err));
    }

    let label = if spec.name.trim().is_empty() { short_id(&created.id).to_owned() } else { spec.name.trim().to_owned() };
    Ok(Some(format!("Started {label}")))
}

pub async fn exec_container(docker: Docker, id: String, command: String, guard: OpGuard) {
    let res = exec_container_inner(&docker, &id, &command, &guard).await;
    guard.finish(res);
}

async fn exec_container_inner(docker: &Docker, id: &str, command: &str, guard: &OpGuard) -> Result<Option<String>, String> {
    let create = CreateExecOptions {
        attach_stdin: Some(false),
        attach_stdout: Some(true),
        attach_stderr: Some(true),
        tty: Some(false),
        cmd: Some(vec!["/bin/sh", "-c", command]),
        ..Default::default()
    };
    let exec = docker.create_exec(id, create).await.map_err(|e| friendly_error(&e))?;

    let start = StartExecOptions { detach: false, tty: false, output_capacity: None };
    let started = docker.start_exec(&exec.id, Some(start)).await.map_err(|e| friendly_error(&e))?;

    if let StartExecResults::Attached { mut output, .. } = started {
        while let Some(item) = output.next().await {
            let chunk = item.map_err(|e| friendly_error(&e))?;
            let (bytes, stderr) = match chunk {
                LogOutput::StdErr { message } => (message, true),
                LogOutput::StdOut { message } | LogOutput::Console { message } => (message, false),
                LogOutput::StdIn { .. } => continue,
            };
            let text = String::from_utf8_lossy(&bytes).into_owned();
            if !text.is_empty() {
                guard.emit(Event::ExecOutput { op: guard.op, text, stderr });
            }
        }
    }

    let inspected = docker.inspect_exec(&exec.id).await.map_err(|e| friendly_error(&e))?;
    match inspected.exit_code {
        Some(0) | None => Ok(None),
        Some(code) => Err(format!("Command exited with code {code}.")),
    }
}

pub async fn tag_image(docker: Docker, id: String, reference: String, guard: OpGuard) {
    let (repo, tag) = Image::split_tag(reference.trim());
    let opts = TagImageOptionsBuilder::new().repo(repo).tag(tag).build();
    let res = docker.tag_image(&id, Some(opts)).await.map(|()| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn remove_image(docker: Docker, id: String, force: bool, guard: OpGuard) {
    let opts = RemoveImageOptionsBuilder::new().force(force).build();
    let res = docker.remove_image(&id, Some(opts), None).await.map(|_| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn prune_images(docker: Docker, all: bool, guard: OpGuard) {
    let mut filters = HashMap::new();
    filters.insert("dangling", vec![if all { "false" } else { "true" }]);
    let opts = PruneImagesOptionsBuilder::new().filters(&filters).build();
    let res = docker
        .prune_images(Some(opts))
        .await
        .map(|resp| {
            let deleted = resp.images_deleted.as_ref().map_or(0, |v| v.iter().filter(|item| item.deleted.is_some()).count());
            let freed = resp.space_reclaimed.unwrap_or(0);
            Some(format_prune_summary(deleted, "image", freed))
        })
        .map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn create_volume(docker: Docker, name: String, driver: String, labels: Vec<(String, String)>, guard: OpGuard) {
    let req = VolumeCreateRequest {
        name: (!name.trim().is_empty()).then(|| name.trim().to_owned()),
        driver: (!driver.trim().is_empty()).then(|| driver.trim().to_owned()),
        labels: (!labels.is_empty()).then(|| labels.into_iter().collect()),
        ..Default::default()
    };
    let res = docker.create_volume(req).await.map(|_| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn remove_volume(docker: Docker, name: String, force: bool, guard: OpGuard) {
    let opts = RemoveVolumeOptionsBuilder::new().force(force).build();
    let res = docker.remove_volume(&name, Some(opts)).await.map(|()| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn prune_volumes(docker: Docker, all: bool, guard: OpGuard) {
    let opts = if all {
        let mut filters = HashMap::new();
        filters.insert("all", vec!["true"]);
        Some(PruneVolumesOptionsBuilder::new().filters(&filters).build())
    } else {
        // Without `all=true`, Docker Engine prunes only unused anonymous volumes.
        None
    };
    let res = docker
        .prune_volumes(opts)
        .await
        .map(|resp| {
            let deleted = resp.volumes_deleted.map_or(0, |v| v.len());
            let freed = resp.space_reclaimed.unwrap_or(0);
            Some(format_prune_summary(deleted, "volume", freed))
        })
        .map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn create_network(
    docker: Docker,
    name: String,
    driver: String,
    subnet: Option<String>,
    internal: bool,
    attachable: bool,
    guard: OpGuard,
) {
    let ipam = subnet
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| Ipam { config: Some(vec![IpamConfig { subnet: Some(s.to_owned()), ..Default::default() }]), ..Default::default() });
    let req = NetworkCreateRequest {
        name,
        driver: (!driver.trim().is_empty()).then(|| driver.trim().to_owned()),
        internal: Some(internal),
        attachable: Some(attachable),
        ipam,
        ..Default::default()
    };
    let res = docker.create_network(req).await.map(|_| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn remove_network(docker: Docker, id: String, guard: OpGuard) {
    let res = docker.remove_network(&id).await.map(|()| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn connect_network(docker: Docker, network: String, container: String, guard: OpGuard) {
    let req = NetworkConnectRequest { container, endpoint_config: None };
    let res = docker.connect_network(&network, req).await.map(|()| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn disconnect_network(docker: Docker, network: String, container: String, guard: OpGuard) {
    let req = NetworkDisconnectRequest { container, force: Some(false) };
    let res = docker.disconnect_network(&network, req).await.map(|()| None).map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn prune_networks(docker: Docker, guard: OpGuard) {
    let res = docker
        .prune_networks(None::<PruneNetworksOptions>)
        .await
        .map(|resp| {
            let deleted = resp.networks_deleted.map_or(0, |v| v.len());
            Some(format_prune_summary(deleted, "network", 0))
        })
        .map_err(|e| friendly_error(&e));
    guard.finish(res);
}

pub async fn prune_build_cache(docker: Docker, guard: OpGuard) {
    let res = docker
        .prune_build(None::<PruneBuildOptions>)
        .await
        .map(|resp| {
            let freed = resp.space_reclaimed.unwrap_or(0);
            Some(format_prune_summary(0, "cache entry", freed))
        })
        .map_err(|e| friendly_error(&e));
    guard.finish(res);
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use bollard::models::{ErrorDetail, ProgressDetail};
    use innovate_core::docker::{MountPoint, PortMapping};

    use super::*;

    #[test]
    fn pull_progress_aggregates_bytes_across_layers() {
        let mut p = PullProgress::new();
        let frame = |id: &str, status: &str, curr: Option<i64>, total: Option<i64>| CreateImageInfo {
            id: Some(id.into()),
            status: Some(status.into()),
            progress_detail: Some(ProgressDetail { current: curr, total }),
            error_detail: None,
        };

        let (frac, msg) = p.update(&frame("a", "Downloading", Some(500), Some(1_000))).expect("ok");
        assert_eq!(frac, Some(0.5));
        assert_eq!(msg, "500 B of 1.00 KB");

        let (frac, msg) = p.update(&frame("b", "Downloading", Some(1_000), Some(3_000))).expect("ok");
        // (500 + 1000) / (1000 + 3000) = 1500 / 4000 = 0.375
        assert_eq!(frac, Some(0.375));
        assert_eq!(msg, "1.50 KB of 4.00 KB");

        let (frac, _) = p.update(&frame("a", "Download complete", None, None)).expect("ok");
        // (1000 + 1000) / 4000 = 0.5
        assert_eq!(frac, Some(0.5));

        let (frac, _) = p.update(&frame("b", "Download complete", None, None)).expect("ok");
        assert_eq!(frac, Some(1.0));

        // Extracting phase takes over once downloads are done
        let (frac, msg) = p.update(&frame("b", "Extracting", Some(1_500), Some(3_000))).expect("ok");
        assert_eq!(frac, Some(0.5));
        assert!(msg.starts_with("Extracting "));
    }

    #[test]
    fn pull_progress_surfaces_error_detail() {
        let mut p = PullProgress::new();
        let info = CreateImageInfo {
            error_detail: Some(ErrorDetail { message: Some("pull access denied for private/app".into()), ..Default::default() }),
            ..Default::default()
        };
        let err = p.update(&info).expect_err("should fail");
        assert!(err.contains("docker login"));
    }

    #[test]
    fn splits_pull_references_for_tags_and_digests() {
        assert_eq!(split_pull_reference("redis"), ("redis", Some("latest")));
        assert_eq!(split_pull_reference("localhost:5000/app:v2"), ("localhost:5000/app", Some("v2")));
        assert_eq!(split_pull_reference("alpine@sha256:123456"), ("alpine@sha256:123456", None));
    }

    #[test]
    fn builds_run_spec_into_container_create_body() {
        let spec = RunSpec {
            image: "redis:8".into(),
            name: "my-cache".into(),
            command: vec!["redis-server".into(), "--appendonly".into(), "yes".into()],
            env: vec![("A".into(), "1".into())],
            ports: vec![PortMapping {
                container_port: 6379,
                host_port: Some(16379),
                host_ip: Some("127.0.0.1".into()),
                protocol: "tcp".into(),
            }],
            mounts: vec![MountPoint { kind: "volume".into(), source: "cache-data".into(), target: "/data".into(), read_only: true }],
            network: Some("app-net".into()),
            restart_policy: "unless-stopped".into(),
            auto_remove: false,
        };
        let body = build_container_create_body(&spec);
        assert_eq!(body.image.as_deref(), Some("redis:8"));
        assert_eq!(body.env, Some(vec!["A=1".to_owned()]));
        let host = body.host_config.expect("host_config");
        assert_eq!(host.network_mode.as_deref(), Some("app-net"));
        assert_eq!(host.restart_policy.and_then(|r| r.name), Some(RestartPolicyNameEnum::UNLESS_STOPPED));
        let bindings = host.port_bindings.expect("bindings");
        let port_list = bindings.get("6379/tcp").and_then(|v| v.as_ref()).expect("6379/tcp");
        assert_eq!(port_list[0].host_port.as_deref(), Some("16379"));
        let mounts = host.mounts.expect("mounts");
        assert_eq!(mounts[0].typ, Some(MountType::VOLUME));
        assert_eq!(mounts[0].source.as_deref(), Some("cache-data"));
        assert_eq!(mounts[0].read_only, Some(true));
    }

    #[test]
    fn op_guard_always_emits_exactly_once_even_on_drop() {
        let log: Arc<Mutex<Vec<Event>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_log = Arc::clone(&log);
        let sink: EventSink = Arc::new(move |ev| {
            sink_log.lock().expect("lock").push(ev);
        });

        {
            let _dropped = OpGuard::new(OpId(1), Arc::clone(&sink));
        }
        {
            let finished = OpGuard::new(OpId(2), Arc::clone(&sink));
            finished.finish(Ok(Some("done".into())));
        }

        let events = log.lock().expect("lock");
        assert_eq!(events.len(), 2);
        assert!(matches!(&events[0], Event::OpFinished { op: OpId(1), result: Err(_) }));
        assert!(matches!(&events[1], Event::OpFinished { op: OpId(2), result: Ok(Some(s)) } if s == "done"));
    }

    #[test]
    fn formats_prune_summaries() {
        assert_eq!(format_prune_summary(0, "container", 0), "Nothing to remove");
        assert_eq!(format_prune_summary(2, "container", 1_500_000), "Removed 2 containers, freed 1.50 MB");
        assert_eq!(format_prune_summary(0, "cache entry", 2_000_000_000), "Freed 2.00 GB");
        assert_eq!(format_prune_summary(1, "network", 0), "Removed 1 network");
    }

    #[test]
    fn failed_run_cleanup_removes_anonymous_volumes() {
        let opts = failed_run_remove_options();
        assert!(opts.force);
        assert!(opts.v);
    }
}
