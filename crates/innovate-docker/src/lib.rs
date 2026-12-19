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
use bollard::query_parameters::EventsOptionsBuilder;
use futures_util::StreamExt;
use innovate_core::docker::{Container, ContainerState, EngineStatus, Image, Network, Volume};
use innovate_core::{DockerCommand, Event, EventSink, Op};
use jiff::Timestamp;
use tokio::runtime::Handle;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, Sleep, sleep, sleep_until, timeout};

use crate::connection::{Backoff, Connection};
use crate::lists::{DiskReport, RefreshSet};
use crate::operations::OpGuard;
use crate::streams::{LogManager, StatsManager};

const EVENT_COALESCE: Duration = Duration::from_millis(150);
const PING_TIMEOUT: Duration = Duration::from_secs(3);
const REFRESH_RETRY: Duration = Duration::from_secs(5);
/// Some proxies in front of the engine refuse its events, so reopening has to be slow.
const EVENTS_RETRY: Duration = Duration::from_secs(2);

/// Starts the Docker backend on `runtime`. It runs until the returned sender is dropped.
pub fn spawn(runtime: &Handle, events: EventSink) -> UnboundedSender<DockerCommand> {
    let (tx, rx) = unbounded_channel();
    runtime.spawn(run_backend(rx, events));
    tx
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ListKind {
    Containers,
    Images,
    Volumes,
    Networks,
}

impl ListKind {
    const ALL: [Self; 4] = [Self::Containers, Self::Images, Self::Volumes, Self::Networks];

    fn index(self) -> usize {
        match self {
            Self::Containers => 0,
            Self::Images => 1,
            Self::Volumes => 2,
            Self::Networks => 3,
        }
    }

    fn alone(self) -> RefreshSet {
        RefreshSet {
            containers: self == Self::Containers,
            images: self == Self::Images,
            volumes: self == Self::Volumes,
            networks: self == Self::Networks,
        }
    }

    fn selected(self, mask: RefreshSet) -> bool {
        match self {
            Self::Containers => mask.containers,
            Self::Images => mask.images,
            Self::Volumes => mask.volumes,
            Self::Networks => mask.networks,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SlotState {
    in_flight: Option<u64>,
    queued: bool,
    applied_gen: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Completion {
    accept: bool,
    next_gen: Option<u64>,
}

/// Coalesces non-blocking list refreshes: at most one in flight plus one queued per list,
/// monotonic per-list generations so stale results never overwrite newer ones, and connection
/// generations so results from a prior connection are dropped.
#[derive(Debug)]
struct RefreshScheduler {
    conn_gen: u64,
    next_gen: u64,
    slots: [SlotState; 4],
}

impl RefreshScheduler {
    fn new() -> Self {
        Self { conn_gen: 0, next_gen: 1, slots: [SlotState::default(); 4] }
    }

    fn conn_gen(&self) -> u64 {
        self.conn_gen
    }

    fn reset_connection(&mut self) -> u64 {
        self.conn_gen += 1;
        self.slots = [SlotState::default(); 4];
        self.conn_gen
    }

    fn alloc_seq(&mut self) -> u64 {
        let seq = self.next_gen;
        self.next_gen += 1;
        seq
    }

    fn request(&mut self, mask: RefreshSet) -> Vec<(ListKind, u64)> {
        let mut to_spawn = Vec::new();
        for kind in ListKind::ALL {
            if !kind.selected(mask) {
                continue;
            }
            let idx = kind.index();
            if self.slots[idx].in_flight.is_none() {
                let seq = self.alloc_seq();
                self.slots[idx].in_flight = Some(seq);
                self.slots[idx].queued = false;
                to_spawn.push((kind, seq));
            } else {
                self.slots[idx].queued = true;
            }
        }
        to_spawn
    }

    fn complete(&mut self, conn_gen: u64, kind: ListKind, seq: u64, ok: bool) -> Completion {
        if conn_gen != self.conn_gen {
            return Completion { accept: false, next_gen: None };
        }
        let idx = kind.index();
        if self.slots[idx].in_flight == Some(seq) {
            self.slots[idx].in_flight = None;
        }
        let accept = ok && seq > self.slots[idx].applied_gen;
        if accept {
            self.slots[idx].applied_gen = seq;
        }
        let next_gen = if self.slots[idx].in_flight.is_none() && self.slots[idx].queued {
            let next = self.alloc_seq();
            self.slots[idx].in_flight = Some(next);
            self.slots[idx].queued = false;
            Some(next)
        } else {
            None
        };
        Completion { accept, next_gen }
    }
}

enum ListPayload {
    Containers(Vec<Container>),
    Images(Vec<Image>),
    Volumes(Vec<Volume>),
    Networks(Vec<Network>),
}

struct RefreshOutcome {
    conn_gen: u64,
    kind: ListKind,
    seq: u64,
    /// `Err(true)` means the fetch failed while the engine still answered ping; `Err(false)` means disconnected.
    result: Result<ListPayload, bool>,
}

enum EventStreamMsg {
    Event(EventMessage),
    Reconnected,
    Disconnected,
}

struct BackendState {
    events: EventSink,
    stats: StatsManager,
    logs: LogManager,
    scheduler: RefreshScheduler,
    containers: Vec<Container>,
    images: Vec<Image>,
    volumes: Vec<Volume>,
    volume_sizes: HashMap<String, u64>,
    disk_in_flight: bool,
    /// Asked for during a measurement, which may have missed what just changed.
    disk_again: bool,
    last_status: Option<EngineStatus>,
}

impl BackendState {
    fn new(events: EventSink) -> Self {
        Self {
            events,
            stats: StatsManager::new(),
            logs: LogManager::new(),
            scheduler: RefreshScheduler::new(),
            containers: Vec::new(),
            images: Vec::new(),
            volumes: Vec::new(),
            volume_sizes: HashMap::new(),
            disk_in_flight: false,
            disk_again: false,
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
        self.volume_sizes.clear();
        self.disk_in_flight = false;
        self.disk_again = false;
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
    let conn_gen = state.scheduler.reset_connection();

    // Operations, inspections and measurements. Dropped with the connection, which stops them: an
    // operation then reports that it was interrupted.
    let mut tasks = JoinSet::new();

    // Open the event stream BEFORE loading the first lists, anchored at the current second so
    // any change occurring while initial lists are fetched triggers a follow-up refresh.
    let event_since = Timestamp::now().as_second().max(0);
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<EventStreamMsg>();
    let ev_task = spawn_event_stream(docker.clone(), event_since, ev_tx);

    // Load all lists outside the command loop so slow list endpoints never block user commands.
    let (refresh_tx, mut refresh_rx) = mpsc::unbounded_channel::<RefreshOutcome>();
    let mut refresh_tasks: HashMap<ListKind, JoinHandle<()>> = HashMap::new();
    for (kind, seq) in state.scheduler.request(RefreshSet::ALL) {
        spawn_list_refresh(&docker, conn_gen, kind, seq, &refresh_tx, &mut refresh_tasks);
    }

    // Resume any streams that the UI requested before we finished connecting.
    state.stats.on_connected(&docker, &state.events);
    state.logs.on_connected(&docker, &state.events);

    // Measure disk usage once after connect in the background so initial lists aren't delayed.
    let (disk_tx, mut disk_rx) = mpsc::unbounded_channel::<(u64, Result<DiskReport, String>)>();
    trigger_disk_measure(&docker, conn_gen, &disk_tx, state, &mut tasks);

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
                        for (kind, seq) in state.scheduler.request(RefreshSet::ALL) {
                            spawn_list_refresh(&docker, conn_gen, kind, seq, &refresh_tx, &mut refresh_tasks);
                        }
                    }
                    DockerCommand::MeasureDisk => {
                        trigger_disk_measure(&docker, conn_gen, &disk_tx, state, &mut tasks);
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
                        tasks.spawn(async move {
                            match lists::fetch_container_details(&d, &id).await {
                                Ok(details) => sink(Event::ContainerDetails(Box::new(details))),
                                Err(err) => tracing::debug!(%id, %err, "inspect_container failed"),
                            }
                        });
                    }
                    DockerCommand::InspectImage { id } => {
                        let d = docker.clone();
                        let sink = Arc::clone(&state.events);
                        tasks.spawn(async move {
                            match lists::fetch_image_details(&d, &id).await {
                                Ok(details) => sink(Event::ImageDetails(Box::new(details))),
                                Err(err) => tracing::debug!(%id, %err, "inspect_image failed"),
                            }
                        });
                    }
                    other => spawn_operation(other, docker.clone(), endpoint.clone(), Arc::clone(&state.events), &mut tasks),
                }
            }

            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}

            outcome = refresh_rx.recv() => {
                let Some(outcome) = outcome else { continue };
                let ok = outcome.result.is_ok();
                let completion = state.scheduler.complete(outcome.conn_gen, outcome.kind, outcome.seq, ok);
                match outcome.result {
                    Ok(payload) if completion.accept => {
                        apply_list_payload(&docker, payload, state);
                    }
                    Ok(_) => {}
                    Err(reachable) => {
                        if outcome.conn_gen == state.scheduler.conn_gen() {
                            if !reachable {
                                break true;
                            }
                            // The engine still answers, so ask again instead of leaving the page loading.
                            pending_refresh.merge(outcome.kind.alone());
                            if refresh_timer.is_none() {
                                refresh_timer = Some(Box::pin(sleep_until(Instant::now() + REFRESH_RETRY)));
                            }
                        }
                    }
                }
                if let Some(next_gen) = completion.next_gen {
                    spawn_list_refresh(&docker, conn_gen, outcome.kind, next_gen, &refresh_tx, &mut refresh_tasks);
                }
            }

            ev = ev_rx.recv() => {
                match ev {
                    Some(EventStreamMsg::Event(msg)) => {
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
                    Some(EventStreamMsg::Reconnected) => {
                        pending_refresh.merge(RefreshSet::ALL);
                        if refresh_timer.is_none() {
                            refresh_timer = Some(Box::pin(sleep_until(Instant::now() + EVENT_COALESCE)));
                        }
                    }
                    Some(EventStreamMsg::Disconnected) | None => break true,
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
                if !mask.is_empty() {
                    for (kind, seq) in state.scheduler.request(mask) {
                        spawn_list_refresh(&docker, conn_gen, kind, seq, &refresh_tx, &mut refresh_tasks);
                    }
                }
            }

            disk = disk_rx.recv() => {
                if let Some((disk_conn_gen, res)) = disk && disk_conn_gen == state.scheduler.conn_gen() {
                    state.disk_in_flight = false;
                    if let Ok(report) = res {
                        state.volume_sizes = report.volume_sizes;
                        (state.events)(Event::DiskUsage(report.usage));
                        if lists::apply_volume_sizes(&mut state.volumes, &state.volume_sizes) {
                            (state.events)(Event::Volumes(state.volumes.clone()));
                        }
                    }
                    if std::mem::take(&mut state.disk_again) {
                        trigger_disk_measure(&docker, conn_gen, &disk_tx, state, &mut tasks);
                    }
                }
            }
        }
    };

    ev_task.abort();
    for (_, handle) in refresh_tasks.drain() {
        handle.abort();
    }
    should_reconnect
}

fn spawn_list_refresh(
    docker: &Docker,
    conn_gen: u64,
    kind: ListKind,
    seq: u64,
    tx: &UnboundedSender<RefreshOutcome>,
    tasks: &mut HashMap<ListKind, JoinHandle<()>>,
) {
    let docker = docker.clone();
    let tx = tx.clone();
    let handle = tokio::spawn(async move {
        let fetched = match kind {
            ListKind::Containers => lists::fetch_containers(&docker).await.map(ListPayload::Containers),
            ListKind::Images => lists::fetch_images(&docker, &[]).await.map(ListPayload::Images),
            ListKind::Volumes => lists::fetch_volumes(&docker, &[], &HashMap::new()).await.map(ListPayload::Volumes),
            ListKind::Networks => lists::fetch_networks(&docker).await.map(ListPayload::Networks),
        };
        let result = match fetched {
            Ok(payload) => Ok(payload),
            Err(err) => {
                tracing::warn!(?kind, %err, "failed to refresh list");
                let reachable = timeout(PING_TIMEOUT, docker.ping()).await.is_ok_and(|r| r.is_ok());
                Err(reachable)
            }
        };
        let _ = tx.send(RefreshOutcome { conn_gen, kind, seq, result });
    });
    tasks.insert(kind, handle);
}

fn apply_list_payload(docker: &Docker, payload: ListPayload, state: &mut BackendState) {
    match payload {
        ListPayload::Containers(containers) => {
            state.containers = containers;
            let running = state.running_ids();
            state.stats.sync_running(running, Some(docker), &state.events);
            (state.events)(Event::Containers(state.containers.clone()));

            if lists::apply_image_container_counts(&mut state.images, &state.containers) {
                (state.events)(Event::Images(state.images.clone()));
            }
            if lists::apply_volume_users(&mut state.volumes, &state.containers) {
                (state.events)(Event::Volumes(state.volumes.clone()));
            }
        }
        ListPayload::Images(mut images) => {
            lists::apply_image_container_counts(&mut images, &state.containers);
            state.images = images;
            (state.events)(Event::Images(state.images.clone()));
        }
        ListPayload::Volumes(mut volumes) => {
            lists::apply_volume_sizes(&mut volumes, &state.volume_sizes);
            lists::apply_volume_users(&mut volumes, &state.containers);
            state.volumes = volumes;
            (state.events)(Event::Volumes(state.volumes.clone()));
        }
        ListPayload::Networks(networks) => {
            (state.events)(Event::Networks(networks));
        }
    }
}

fn spawn_event_stream(docker: Docker, initial_since: i64, tx: UnboundedSender<EventStreamMsg>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut since = initial_since;
        loop {
            let since_str = since.to_string();
            let opts = EventsOptionsBuilder::new().since(&since_str).build();
            let mut stream = docker.events(Some(opts));
            while let Some(item) = stream.next().await {
                match item {
                    Ok(msg) => {
                        if let Some(t) = msg.time {
                            since = since.max(t);
                        }
                        if tx.send(EventStreamMsg::Event(msg)).is_err() {
                            return;
                        }
                    }
                    Err(err) => {
                        tracing::warn!(%err, "docker event stream errored");
                        break;
                    }
                }
            }

            // Probe reachability off the command loop before deciding whether to reopen or reconnect.
            if timeout(PING_TIMEOUT, docker.ping()).await.is_ok_and(|r| r.is_ok()) {
                sleep(EVENTS_RETRY).await;
                since = Timestamp::now().as_second().max(since);
                if tx.send(EventStreamMsg::Reconnected).is_err() {
                    return;
                }
            } else {
                let _ = tx.send(EventStreamMsg::Disconnected);
                return;
            }
        }
    })
}

fn trigger_disk_measure(
    docker: &Docker,
    conn_gen: u64,
    disk_tx: &UnboundedSender<(u64, Result<DiskReport, String>)>,
    state: &mut BackendState,
    tasks: &mut JoinSet<()>,
) {
    if state.disk_in_flight {
        state.disk_again = true;
        return;
    }
    state.disk_in_flight = true;
    let docker = docker.clone();
    let tx = disk_tx.clone();
    tasks.spawn(async move {
        let res = lists::fetch_disk_usage(&docker).await.map_err(|e| e.to_string());
        let _ = tx.send((conn_gen, res));
    });
}

fn spawn_operation(cmd: DockerCommand, docker: Docker, endpoint: String, events: EventSink, tasks: &mut JoinSet<()>) {
    match cmd {
        DockerCommand::Start { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::start_container(docker, id, guard));
        }
        DockerCommand::Stop { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::stop_container(docker, id, guard));
        }
        DockerCommand::Restart { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::restart_container(docker, id, guard));
        }
        DockerCommand::Pause { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::pause_container(docker, id, guard));
        }
        DockerCommand::Unpause { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::unpause_container(docker, id, guard));
        }
        DockerCommand::Kill { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::kill_container(docker, id, guard));
        }
        DockerCommand::Rename { op, id, name } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::rename_container(docker, id, name, guard));
        }
        DockerCommand::RemoveContainer { op, id, force, volumes } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::remove_container(docker, id, force, volumes, guard));
        }
        DockerCommand::PruneContainers { op } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::prune_containers(docker, guard));
        }
        DockerCommand::Run { op, spec } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::run_container(docker, *spec, guard));
        }
        DockerCommand::Exec { op, id, command } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::exec_container(docker, id, command, guard));
        }
        DockerCommand::Pull { op, reference } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::pull_image(docker, reference, guard));
        }
        DockerCommand::TagImage { op, id, reference } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::tag_image(docker, id, reference, guard));
        }
        DockerCommand::RemoveImage { op, id, force } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::remove_image(docker, id, force, guard));
        }
        DockerCommand::PruneImages { op, all } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::prune_images(docker, all, guard));
        }
        DockerCommand::CreateVolume { op, name, driver, labels } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::create_volume(docker, name, driver, labels, guard));
        }
        DockerCommand::RemoveVolume { op, name, force } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::remove_volume(docker, name, force, guard));
        }
        DockerCommand::PruneVolumes { op, all } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::prune_volumes(docker, all, guard));
        }
        DockerCommand::CreateNetwork { op, name, driver, subnet, internal, attachable } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::create_network(docker, name, driver, subnet, internal, attachable, guard));
        }
        DockerCommand::RemoveNetwork { op, id } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::remove_network(docker, id, guard));
        }
        DockerCommand::Connect { op, network, container } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::connect_network(docker, network, container, guard));
        }
        DockerCommand::Disconnect { op, network, container } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::disconnect_network(docker, network, container, guard));
        }
        DockerCommand::PruneNetworks { op } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::prune_networks(docker, guard));
        }
        DockerCommand::PruneBuildCache { op } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(operations::prune_build_cache(docker, guard));
        }
        DockerCommand::Compose { op, project, config_files, working_dir, action } => {
            let guard = OpGuard::new(op.id, events);
            tasks.spawn(compose::run_compose(project, config_files, working_dir, action, Some(endpoint), guard));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn measuring_the_disk_again_waits_for_the_measurement_under_way() {
        let docker = Docker::connect_with_http("http://127.0.0.1:9", 1, bollard::API_DEFAULT_VERSION).expect("a client");
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut state = BackendState::new(Arc::new(|_| {}));
        let mut tasks = JoinSet::new();
        trigger_disk_measure(&docker, 1, &tx, &mut state, &mut tasks);
        assert!(state.disk_in_flight && !state.disk_again);
        trigger_disk_measure(&docker, 1, &tx, &mut state, &mut tasks);
        assert!(state.disk_again, "a prune may have finished since the first began");
        assert_eq!(tasks.len(), 1);
    }

    #[test]
    fn refresh_scheduler_coalesces_to_one_in_flight_plus_one_queued() {
        let mut sched = RefreshScheduler::new();
        let conn = sched.reset_connection();

        let containers_only = RefreshSet { containers: true, ..RefreshSet::default() };
        let images_only = RefreshSet { images: true, ..RefreshSet::default() };

        // First request starts immediately
        let first = sched.request(containers_only);
        assert_eq!(first, vec![(ListKind::Containers, 1)]);

        // Multiple requests while in flight coalesce into a single queued follow-up
        assert!(sched.request(containers_only).is_empty());
        assert!(sched.request(containers_only).is_empty());
        assert!(sched.request(containers_only).is_empty());

        // Independent list kinds still run immediately
        assert_eq!(sched.request(images_only), vec![(ListKind::Images, 2)]);

        // Finishing gen 1 accepts it and kicks off the single queued refresh (gen 3)
        let done1 = sched.complete(conn, ListKind::Containers, 1, true);
        assert_eq!(done1, Completion { accept: true, next_gen: Some(3) });

        // Finishing gen 3 accepts it with nothing more queued
        let done3 = sched.complete(conn, ListKind::Containers, 3, true);
        assert_eq!(done3, Completion { accept: true, next_gen: None });
    }

    #[test]
    fn refresh_scheduler_never_overwrites_newer_result_with_older() {
        let mut sched = RefreshScheduler::new();
        let conn = sched.reset_connection();

        // Suppose gen 5 completed before an older gen 2 arrives out of order
        let newer = sched.complete(conn, ListKind::Networks, 5, true);
        assert!(newer.accept);

        let older = sched.complete(conn, ListKind::Networks, 2, true);
        assert!(!older.accept);
    }

    #[test]
    fn refresh_scheduler_drops_results_from_previous_connection() {
        let mut sched = RefreshScheduler::new();
        let conn1 = sched.reset_connection();
        let spawned1 = sched.request(RefreshSet::ALL);
        let c1_gen = spawned1.iter().find(|(k, _)| *k == ListKind::Containers).expect("containers").1;

        // Reconnect bumps connection generation and starts fresh initial fetches
        let conn2 = sched.reset_connection();
        assert_ne!(conn1, conn2);
        let spawned2 = sched.request(RefreshSet::ALL);
        let c2_gen = spawned2.iter().find(|(k, _)| *k == ListKind::Containers).expect("containers").1;

        // Late result from connection 1 is dropped and does not disturb connection 2's slot
        assert_eq!(sched.complete(conn1, ListKind::Containers, c1_gen, true), Completion { accept: false, next_gen: None });
        // Connection 2's own result still applies cleanly
        assert_eq!(sched.complete(conn2, ListKind::Containers, c2_gen, true), Completion { accept: true, next_gen: None });
    }

    #[test]
    fn refresh_scheduler_error_preserves_applied_gen_and_drains_queued() {
        let mut sched = RefreshScheduler::new();
        let conn = sched.reset_connection();
        let mask = RefreshSet { volumes: true, ..RefreshSet::default() };

        let first = sched.request(mask);
        assert_eq!(first, vec![(ListKind::Volumes, 1)]);
        // An event arrives while initial volume load is in flight
        assert!(sched.request(mask).is_empty());

        // Initial load fails: must not advance applied_gen, and must launch queued follow-up
        let failed = sched.complete(conn, ListKind::Volumes, 1, false);
        assert_eq!(failed, Completion { accept: false, next_gen: Some(2) });

        let retry = sched.complete(conn, ListKind::Volumes, 2, true);
        assert_eq!(retry, Completion { accept: true, next_gen: None });
    }
}
