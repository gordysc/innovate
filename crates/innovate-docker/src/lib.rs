//! Talks to the Docker Engine over its API and reports what it finds.

pub mod compose;
pub mod connection;
pub mod credentials;
pub mod lists;
pub mod operations;
mod process;
pub mod streams;

use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use bollard::Docker;
use bollard::models::EventMessage;
use bollard::query_parameters::EventsOptions;
use futures_util::StreamExt;
use innovate_core::docker::{Container, ContainerState, EngineStatus, Image, Volume};
use innovate_core::{DockerCommand, Event, EventSink, Op};
use tokio::runtime::Handle;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;
use tokio::time::{Instant, Sleep, sleep, sleep_until};

use crate::connection::{Backoff, Connection};
use crate::lists::{DiskReport, RefreshSet};
use crate::operations::OpGuard;
use crate::streams::{LogManager, StatsManager};

const EVENT_COALESCE: Duration = Duration::from_millis(150);

/// Starts the Docker backend on `runtime`. It runs until the returned sender is dropped.
pub fn spawn(runtime: &Handle, events: EventSink) -> UnboundedSender<DockerCommand> {
    let (tx, rx) = unbounded_channel();
    runtime.spawn(run_backend(rx, events));
    tx
}

struct BackendState {
    events: EventSink,
    stats: StatsManager,
    logs: LogManager,
    containers: Vec<Container>,
    images: Vec<Image>,
    volumes: Vec<Volume>,
    volume_sizes: HashMap<String, u64>,
    disk_in_flight: bool,
    last_status: Option<EngineStatus>,
}

impl BackendState {
    fn new(events: EventSink) -> Self {
        Self {
            events,
            stats: StatsManager::new(),
            logs: LogManager::new(),
            containers: Vec::new(),
            images: Vec::new(),
            volumes: Vec::new(),
            volume_sizes: HashMap::new(),
            disk_in_flight: false,
            last_status: None,
        }
    }

    fn emit_engine_status(&mut self, status: EngineStatus) {
        if self.last_status.as_ref() != Some(&status) {
            self.last_status = Some(status.clone());
            (self.events)(Event::Engine(status));
        }
    }

    fn reset_connection_caches(&mut self) {
        self.stats.stop_all();
        self.logs.stop_tasks();
        self.containers.clear();
        self.images.clear();
        self.volumes.clear();
        self.disk_in_flight = false;
    }

    fn running_ids(&self) -> HashSet<String> {
        self.containers.iter().filter(|c| c.state == ContainerState::Running).map(|c| c.id.clone()).collect()
    }
}

async fn run_backend(mut cmd_rx: UnboundedReceiver<DockerCommand>, events: EventSink) {
    let mut state = BackendState::new(events);
    let mut backoff = Backoff::new();
    let mut announce_connecting = true;

    loop {
        if announce_connecting {
            state.emit_engine_status(EngineStatus::Connecting);
            announce_connecting = false;
        }

        // Probe for the engine while continuing to respond to commands (never hang an Op).
        let connect_fut = connection::connect();
        tokio::pin!(connect_fut);

        let connected = loop {
            tokio::select! {
                res = &mut connect_fut => break Some(res),
                cmd = cmd_rx.recv() => {
                    let Some(cmd) = cmd else { return };
                    handle_disconnected_command(cmd, &mut state);
                }
            }
        };

        let Some(connect_result) = connected else { return };

        match connect_result {
            Ok(conn) => {
                backoff.reset();
                state.emit_engine_status(EngineStatus::Connected(Box::new(conn.info.clone())));
                let still_running = run_connected(conn, &mut cmd_rx, &mut state).await;
                state.reset_connection_caches();
                if !still_running {
                    return;
                }
                announce_connecting = true;
            }
            Err(unavailable) => {
                state.emit_engine_status(unavailable);
                let delay = backoff.next_delay();
                let retry_sleep = sleep(delay);
                tokio::pin!(retry_sleep);

                loop {
                    tokio::select! {
                        () = &mut retry_sleep => break,
                        cmd = cmd_rx.recv() => {
                            let Some(cmd) = cmd else { return };
                            if matches!(cmd, DockerCommand::Refresh) {
                                backoff.reset();
                                announce_connecting = true;
                                break;
                            }
                            handle_disconnected_command(cmd, &mut state);
                        }
                    }
                }
            }
        }
    }
}

fn handle_disconnected_command(cmd: DockerCommand, state: &mut BackendState) {
    match cmd {
        DockerCommand::Refresh
        | DockerCommand::MeasureDisk
        | DockerCommand::InspectContainer { .. }
        | DockerCommand::InspectImage { .. } => {}
        DockerCommand::WatchStats(on) => state.stats.set_enabled(on, None, &state.events),
        DockerCommand::WatchLogs { id } => state.logs.watch(id, None, &state.events),
        DockerCommand::UnwatchLogs { id } => state.logs.unwatch(&id),
        other => {
            if let Some(op) = command_op(&other) {
                operations::fail_disconnected(op, &state.events);
            }
        }
    }
}

/// Runs while connected to `conn`. Returns `true` if the connection was lost and we should
/// reconnect, or `false` if the command channel closed (app shutting down).
async fn run_connected(conn: Connection, cmd_rx: &mut UnboundedReceiver<DockerCommand>, state: &mut BackendState) -> bool {
    let docker = conn.docker.clone();
    let endpoint = conn.endpoint.clone();

    // Load all lists immediately on connect.
    if !refresh_lists(&docker, RefreshSet::ALL, state).await {
        return true;
    }

    // Resume any streams that the UI requested before we finished connecting.
    state.stats.on_connected(&docker, &state.events);
    state.logs.on_connected(&docker, &state.events);

    // Measure disk usage once after connect in the background so initial lists aren't delayed.
    let (disk_tx, mut disk_rx) = mpsc::unbounded_channel::<Result<DiskReport, String>>();
    trigger_disk_measure(&docker, &disk_tx, state);

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<Option<Result<EventMessage, String>>>();
    let mut ev_task = spawn_event_stream(docker.clone(), ev_tx.clone());

    let mut pending_refresh = RefreshSet::default();
    let mut refresh_timer: Option<Pin<Box<Sleep>>> = None;

    let should_reconnect = loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else { break false };
                match cmd {
                    DockerCommand::Refresh => {
                        pending_refresh = RefreshSet::default();
                        refresh_timer = None;
                        if !refresh_lists(&docker, RefreshSet::ALL, state).await {
                            break true;
                        }
                    }
                    DockerCommand::MeasureDisk => {
                        trigger_disk_measure(&docker, &disk_tx, state);
                    }
                    DockerCommand::WatchStats(on) => {
                        state.stats.set_enabled(on, Some(&docker), &state.events);
                    }
                    DockerCommand::WatchLogs { id } => {
                        state.logs.watch(id, Some(&docker), &state.events);
                    }
                    DockerCommand::UnwatchLogs { id } => {
                        state.logs.unwatch(&id);
                    }
                    DockerCommand::InspectContainer { id } => {
                        let d = docker.clone();
                        let sink = Arc::clone(&state.events);
                        tokio::spawn(async move {
                            match lists::fetch_container_details(&d, &id).await {
                                Ok(details) => sink(Event::ContainerDetails(Box::new(details))),
                                Err(err) => tracing::debug!(%id, %err, "inspect_container failed"),
                            }
                        });
                    }
                    DockerCommand::InspectImage { id } => {
                        let d = docker.clone();
                        let sink = Arc::clone(&state.events);
                        tokio::spawn(async move {
                            match lists::fetch_image_details(&d, &id).await {
                                Ok(details) => sink(Event::ImageDetails(Box::new(details))),
                                Err(err) => tracing::debug!(%id, %err, "inspect_image failed"),
                            }
                        });
                    }
                    other => spawn_operation(other, docker.clone(), endpoint.clone(), Arc::clone(&state.events)),
                }
            }

            ev = ev_rx.recv() => {
                match ev {
                    Some(Some(Ok(msg))) => {
                        if let Some(engine_ev) = lists::map_engine_event(&msg) {
                            (state.events)(Event::EngineEvent(engine_ev));
                        }
                        if let Some(cid) = lists::restarted_container_id(&msg) {
                            state.logs.notify_restarted(cid);
                        }
                        let mask = lists::affected_lists(&msg);
                        if !mask.is_empty() {
                            pending_refresh.merge(mask);
                            if refresh_timer.is_none() {
                                refresh_timer = Some(Box::pin(sleep_until(Instant::now() + EVENT_COALESCE)));
                            }
                        }
                    }
                    Some(Some(Err(err))) => {
                        tracing::warn!(%err, "docker event stream errored");
                        if docker.ping().await.is_ok() {
                            ev_task.abort();
                            ev_task = spawn_event_stream(docker.clone(), ev_tx.clone());
                            pending_refresh.merge(RefreshSet::ALL);
                            if refresh_timer.is_none() {
                                refresh_timer = Some(Box::pin(sleep_until(Instant::now() + EVENT_COALESCE)));
                            }
                        } else {
                            break true;
                        }
                    }
                    Some(None) | None => {
                        if docker.ping().await.is_ok() {
                            ev_task.abort();
                            ev_task = spawn_event_stream(docker.clone(), ev_tx.clone());
                            pending_refresh.merge(RefreshSet::ALL);
                            if refresh_timer.is_none() {
                                refresh_timer = Some(Box::pin(sleep_until(Instant::now() + EVENT_COALESCE)));
                            }
                        } else {
                            break true;
                        }
                    }
                }
            }

            () = async {
                if let Some(timer) = refresh_timer.as_mut() {
                    timer.as_mut().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                refresh_timer = None;
                let mask = std::mem::take(&mut pending_refresh);
                if !mask.is_empty() && !refresh_lists(&docker, mask, state).await {
                    break true;
                }
            }

            disk = disk_rx.recv() => {
                state.disk_in_flight = false;
                if let Some(Ok(report)) = disk {
                    state.volume_sizes = report.volume_sizes;
                    (state.events)(Event::DiskUsage(report.usage));
                    if lists::apply_volume_sizes(&mut state.volumes, &state.volume_sizes) {
                        (state.events)(Event::Volumes(state.volumes.clone()));
                    }
                }
            }
        }
    };

    ev_task.abort();
    should_reconnect
}

fn spawn_event_stream(docker: Docker, tx: UnboundedSender<Option<Result<EventMessage, String>>>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut stream = docker.events(None::<EventsOptions>);
        while let Some(item) = stream.next().await {
            let mapped = item.map_err(|e| e.to_string());
            if tx.send(Some(mapped)).is_err() {
                return;
            }
        }
        let _ = tx.send(None);
    })
}

fn trigger_disk_measure(docker: &Docker, disk_tx: &UnboundedSender<Result<DiskReport, String>>, state: &mut BackendState) {
    if state.disk_in_flight {
        return;
    }
    state.disk_in_flight = true;
    let docker = docker.clone();
    let tx = disk_tx.clone();
    tokio::spawn(async move {
        let res = lists::fetch_disk_usage(&docker).await.map_err(|e| e.to_string());
        let _ = tx.send(res);
    });
}

/// Refreshes the requested lists, returning `false` if the engine appears unreachable.
async fn refresh_lists(docker: &Docker, mask: RefreshSet, state: &mut BackendState) -> bool {
    // Refresh containers first when requested so Image.containers and Volume.used_by see fresh data.
    if mask.containers {
        match lists::fetch_containers(docker).await {
            Ok(containers) => {
                state.containers = containers;
                let running = state.running_ids();
                state.stats.sync_running(running, Some(docker), &state.events);
                (state.events)(Event::Containers(state.containers.clone()));

                if !mask.images && lists::apply_image_container_counts(&mut state.images, &state.containers) {
                    (state.events)(Event::Images(state.images.clone()));
                }
                if !mask.volumes && lists::apply_volume_users(&mut state.volumes, &state.containers) {
                    (state.events)(Event::Volumes(state.volumes.clone()));
                }
            }
            Err(err) => {
                tracing::warn!(%err, "failed to refresh containers");
                if docker.ping().await.is_err() {
                    return false;
                }
            }
        }
    }

    let img_fut = async { if mask.images { Some(lists::fetch_images(docker, &state.containers).await) } else { None } };
    let vol_fut =
        async { if mask.volumes { Some(lists::fetch_volumes(docker, &state.containers, &state.volume_sizes).await) } else { None } };
    let net_fut = async { if mask.networks { Some(lists::fetch_networks(docker).await) } else { None } };

    let (img_res, vol_res, net_res) = tokio::join!(img_fut, vol_fut, net_fut);

    let mut had_error = false;
    if let Some(res) = img_res {
        match res {
            Ok(images) => {
                state.images = images;
                (state.events)(Event::Images(state.images.clone()));
            }
            Err(err) => {
                tracing::warn!(%err, "failed to refresh images");
                had_error = true;
            }
        }
    }
    if let Some(res) = vol_res {
        match res {
            Ok(volumes) => {
                state.volumes = volumes;
                (state.events)(Event::Volumes(state.volumes.clone()));
            }
            Err(err) => {
                tracing::warn!(%err, "failed to refresh volumes");
                had_error = true;
            }
        }
    }
    if let Some(res) = net_res {
        match res {
            Ok(networks) => {
                (state.events)(Event::Networks(networks));
            }
            Err(err) => {
                tracing::warn!(%err, "failed to refresh networks");
                had_error = true;
            }
        }
    }

    !(had_error && docker.ping().await.is_err())
}

fn spawn_operation(cmd: DockerCommand, docker: Docker, endpoint: String, events: EventSink) {
    match cmd {
        DockerCommand::Start { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::start_container(docker, id, guard));
        }
        DockerCommand::Stop { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::stop_container(docker, id, guard));
        }
        DockerCommand::Restart { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::restart_container(docker, id, guard));
        }
        DockerCommand::Pause { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::pause_container(docker, id, guard));
        }
        DockerCommand::Unpause { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::unpause_container(docker, id, guard));
        }
        DockerCommand::Kill { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::kill_container(docker, id, guard));
        }
        DockerCommand::Rename { op, id, name } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::rename_container(docker, id, name, guard));
        }
        DockerCommand::RemoveContainer { op, id, force, volumes } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::remove_container(docker, id, force, volumes, guard));
        }
        DockerCommand::PruneContainers { op } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::prune_containers(docker, guard));
        }
        DockerCommand::Run { op, spec } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::run_container(docker, *spec, guard));
        }
        DockerCommand::Exec { op, id, command } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::exec_container(docker, id, command, guard));
        }
        DockerCommand::Pull { op, reference } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::pull_image(docker, reference, guard));
        }
        DockerCommand::TagImage { op, id, reference } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::tag_image(docker, id, reference, guard));
        }
        DockerCommand::RemoveImage { op, id, force } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::remove_image(docker, id, force, guard));
        }
        DockerCommand::PruneImages { op, all } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::prune_images(docker, all, guard));
        }
        DockerCommand::CreateVolume { op, name, driver, labels } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::create_volume(docker, name, driver, labels, guard));
        }
        DockerCommand::RemoveVolume { op, name, force } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::remove_volume(docker, name, force, guard));
        }
        DockerCommand::PruneVolumes { op, all } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::prune_volumes(docker, all, guard));
        }
        DockerCommand::CreateNetwork { op, name, driver, subnet, internal, attachable } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::create_network(docker, name, driver, subnet, internal, attachable, guard));
        }
        DockerCommand::RemoveNetwork { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::remove_network(docker, id, guard));
        }
        DockerCommand::Connect { op, network, container } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::connect_network(docker, network, container, guard));
        }
        DockerCommand::Disconnect { op, network, container } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::disconnect_network(docker, network, container, guard));
        }
        DockerCommand::PruneNetworks { op } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::prune_networks(docker, guard));
        }
        DockerCommand::PruneBuildCache { op } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(operations::prune_build_cache(docker, guard));
        }
        DockerCommand::Compose { op, project, config_files, working_dir, action } => {
            let guard = OpGuard::new(op.id, events);
            tokio::spawn(compose::run_compose(project, config_files, working_dir, action, Some(endpoint), guard));
        }
        DockerCommand::Refresh
        | DockerCommand::MeasureDisk
        | DockerCommand::InspectContainer { .. }
        | DockerCommand::InspectImage { .. }
        | DockerCommand::WatchLogs { .. }
        | DockerCommand::UnwatchLogs { .. }
        | DockerCommand::WatchStats(_) => {}
    }
}

fn command_op(cmd: &DockerCommand) -> Option<&Op> {
    match cmd {
        DockerCommand::Start { op, .. }
        | DockerCommand::Stop { op, .. }
        | DockerCommand::Restart { op, .. }
        | DockerCommand::Pause { op, .. }
        | DockerCommand::Unpause { op, .. }
        | DockerCommand::Kill { op, .. }
        | DockerCommand::Rename { op, .. }
        | DockerCommand::RemoveContainer { op, .. }
        | DockerCommand::PruneContainers { op }
        | DockerCommand::Run { op, .. }
        | DockerCommand::Exec { op, .. }
        | DockerCommand::Pull { op, .. }
        | DockerCommand::TagImage { op, .. }
        | DockerCommand::RemoveImage { op, .. }
        | DockerCommand::PruneImages { op, .. }
        | DockerCommand::CreateVolume { op, .. }
        | DockerCommand::RemoveVolume { op, .. }
        | DockerCommand::PruneVolumes { op, .. }
        | DockerCommand::CreateNetwork { op, .. }
        | DockerCommand::RemoveNetwork { op, .. }
        | DockerCommand::Connect { op, .. }
        | DockerCommand::Disconnect { op, .. }
        | DockerCommand::PruneNetworks { op }
        | DockerCommand::PruneBuildCache { op }
        | DockerCommand::Compose { op, .. } => Some(op),
        DockerCommand::Refresh
        | DockerCommand::MeasureDisk
        | DockerCommand::InspectContainer { .. }
        | DockerCommand::InspectImage { .. }
        | DockerCommand::WatchLogs { .. }
        | DockerCommand::UnwatchLogs { .. }
        | DockerCommand::WatchStats(_) => None,
    }
}
