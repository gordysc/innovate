//! Answers the demo window's commands, so that everything in it works without Docker or .NET.

use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use innovate_core::{AspireCommand, Command, Op};
use rune::{AppHandle, Chrome};

use super::*;
use crate::launch;

/// Long enough to see a row go busy.
const WORK: Duration = Duration::from_millis(700);
const DEMO_ONLY: &str = "This is the demo, so there's nothing real to do this to.";

/// Opens the demo in a window.
pub fn run(chrome: Chrome) {
    let (commands, inbox) = mpsc::channel();
    let (events, outbox) = mpsc::channel::<Event>();
    let app = launch::spec().with_init(move || {
        let mut app = super::app(Backend::Channel(commands));
        app.events = Some(Arc::new(move |event| drop(events.send(event))));
        app
    });

    let handle: AppHandle<App> = app.handle();
    let clock = handle.clone();
    let notices = handle.clone();
    thread::spawn(move || {
        for command in inbox {
            let handle = handle.clone();
            // Each on its own thread, since several may be running at once.
            thread::spawn(move || {
                if is_work(&command) {
                    thread::sleep(WORK);
                }
                handle.update(move |s, _| answer(s, command));
            });
        }
    });
    thread::spawn(move || {
        for event in outbox {
            notices.update(move |s, _| s.apply(event));
        }
    });
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(1));
            clock.update(|s, _| pulse(s));
        }
    });
    app.chrome(chrome).run();
}

/// A second passing: the clock moves on and each running container is sampled again.
fn pulse(app: &mut App) {
    let now = app.now + SignedDuration::from_secs(1);
    let second = now.duration_since(super::now()).as_secs();
    let running = app.docker.containers.iter().enumerate().filter(|(_, c)| c.state == ContainerState::Running);
    let samples = running.map(|(i, c)| (c.id.clone(), StatsSample { at: now, ..sample(i, 90 + second) })).collect();
    app.apply(Event::Stats(samples));
    app.tick(now);
}

/// Whether a command is an operation the user waits for, rather than a question.
fn is_work(command: &Command) -> bool {
    use AspireCommand as A;
    use DockerCommand as D;
    !matches!(
        command,
        Command::Docker(
            D::Refresh
                | D::MeasureDisk
                | D::InspectContainer { .. }
                | D::InspectImage { .. }
                | D::WatchLogs { .. }
                | D::UnwatchLogs { .. }
                | D::WatchStats(_)
        ) | Command::Aspire(A::Refresh | A::SetKnown(_) | A::Select(_) | A::WatchMetric { .. } | A::LoadIntegrations { .. })
    )
}

fn answer(app: &mut App, command: Command) {
    let done = match command {
        Command::Docker(command) => docker(app, command),
        Command::Aspire(command) => aspire(app, command),
    };
    if let Some((op, result)) = done {
        app.apply(Event::OpFinished { op: op.id, result });
    }
}

type Done = Option<(Op, Result<Option<String>, String>)>;

fn docker(app: &mut App, command: DockerCommand) -> Done {
    use DockerCommand as D;
    let op = match command {
        D::Refresh | D::WatchStats(_) | D::UnwatchLogs { .. } => return None,
        D::MeasureDisk => {
            let usage = app.docker.disk.unwrap_or_else(disk);
            app.apply(Event::DiskUsage(usage));
            return None;
        }
        D::InspectContainer { id } => {
            if let Some(c) = app.docker.container(&id) {
                let details = container_details(c);
                app.apply(Event::ContainerDetails(Box::new(details)));
            }
            return None;
        }
        D::InspectImage { id } => {
            if let Some(image) = app.docker.images.iter().find(|image| image.id == id) {
                let details = image_details(image);
                app.apply(Event::ImageDetails(Box::new(details)));
            }
            return None;
        }
        D::WatchLogs { id } => {
            let lines = match app.docker.container(&id) {
                Some(c) if c.image.contains("redis") => redis_log(),
                Some(c) => plain_log(c),
                None => Vec::new(),
            };
            app.apply(Event::ConsoleLines { source: LogSource::Container(id), reset: true, lines });
            return None;
        }

        D::Start { op, id } | D::Restart { op, id } | D::Unpause { op, id } => {
            containers(app, |c| {
                if c.id == id {
                    set_state(c, ContainerState::Running)
                }
            });
            op
        }
        D::Stop { op, id } | D::Kill { op, id } => {
            containers(app, |c| {
                if c.id == id {
                    set_state(c, ContainerState::Exited)
                }
            });
            op
        }
        D::Pause { op, id } => {
            containers(app, |c| {
                if c.id == id {
                    set_state(c, ContainerState::Paused)
                }
            });
            op
        }
        D::Rename { op, id, name } => {
            containers(app, |c| {
                if c.id == id {
                    c.name.clone_from(&name)
                }
            });
            op
        }
        D::RemoveContainer { op, id, .. } => {
            keep_containers(app, |c| c.id != id);
            op
        }
        D::PruneContainers { op } => {
            keep_containers(app, |c| c.state.is_active());
            op
        }
        D::Run { op, spec } => {
            let name = if spec.name.is_empty() { format!("demo_{}", op.id.0) } else { spec.name.clone() };
            let mut container = Container {
                id: id(&name),
                name,
                image: spec.image.clone(),
                image_id: format!("sha256:{}", id(&spec.image)),
                command: spec.command.join(" "),
                created: Some(app.now),
                ports: spec.ports.clone(),
                mounts: spec.mounts.clone(),
                networks: vec![spec.network.clone().unwrap_or_else(|| "bridge".into())],
                ..Container::default()
            };
            set_state(&mut container, ContainerState::Running);
            let mut list = app.docker.containers.clone();
            list.push(container);
            app.apply(Event::Containers(list));
            op
        }
        D::Exec { op, .. } => {
            app.apply(Event::ExecOutput {
                op: op.id,
                text: "This is the demo, so there's no shell to run that in.\n".into(),
                stderr: false,
            });
            op
        }
        D::Compose { op, project, action, .. } => {
            use innovate_core::message::ComposeAction as C;
            let ours = |c: &Container| matches!(&c.owner, Owner::Compose { project: p, .. } if *p == project);
            match action {
                C::Up | C::Restart => containers(app, |c| {
                    if ours(c) {
                        set_state(c, ContainerState::Running)
                    }
                }),
                C::Stop => containers(app, |c| {
                    if ours(c) {
                        set_state(c, ContainerState::Exited)
                    }
                }),
                C::Down => keep_containers(app, |c| !ours(c)),
            }
            op
        }

        D::RemoveImage { op, id, .. } => {
            let list = app.docker.images.iter().filter(|image| image.id != id).cloned().collect();
            app.apply(Event::Images(list));
            op
        }
        D::TagImage { op, id, reference } => {
            let mut list = app.docker.images.clone();
            list.iter_mut().filter(|image| image.id == id).for_each(|image| image.tags.push(reference.clone()));
            app.apply(Event::Images(list));
            op
        }
        D::PruneImages { op, all } => {
            let list = app.docker.images.iter().filter(|i| i.containers > 0 || !(all || i.is_dangling())).cloned().collect();
            app.apply(Event::Images(list));
            op
        }
        D::CreateVolume { op, name, driver, labels } => {
            let mut list = app.docker.volumes.clone();
            list.push(Volume {
                mountpoint: format!("/var/lib/docker/volumes/{name}/_data"),
                name,
                driver,
                scope: "local".into(),
                created: Some(app.now),
                labels: labels.into_iter().collect(),
                size: Some(0),
                ..Volume::default()
            });
            app.apply(Event::Volumes(list));
            op
        }
        D::RemoveVolume { op, name, .. } => {
            let list = app.docker.volumes.iter().filter(|v| v.name != name).cloned().collect();
            app.apply(Event::Volumes(list));
            op
        }
        D::PruneVolumes { op, all } => {
            let list = app.docker.volumes.iter().filter(|v| !v.used_by.is_empty() || !(all || v.is_anonymous())).cloned().collect();
            app.apply(Event::Volumes(list));
            op
        }
        D::CreateNetwork { op, name, driver, subnet, internal, attachable } => {
            let mut list = app.docker.networks.clone();
            list.push(Network {
                id: id(&name),
                name,
                driver,
                scope: "local".into(),
                created: Some(app.now),
                internal,
                attachable,
                subnets: subnet.into_iter().map(|subnet| Subnet { subnet, ..Subnet::default() }).collect(),
                ..Network::default()
            });
            app.apply(Event::Networks(list));
            op
        }
        D::RemoveNetwork { op, id } => {
            let list = app.docker.networks.iter().filter(|n| n.id != id).cloned().collect();
            app.apply(Event::Networks(list));
            op
        }
        D::PruneNetworks { op } => {
            let list = app.docker.networks.iter().filter(|n| n.is_builtin() || !n.containers.is_empty()).cloned().collect();
            app.apply(Event::Networks(list));
            op
        }
        D::Disconnect { op, network, container } => {
            let mut list = app.docker.networks.clone();
            for n in list.iter_mut().filter(|n| n.id == network || n.name == network) {
                n.containers.retain(|member| member.id != container && member.name != container);
            }
            app.apply(Event::Networks(list));
            op
        }
        D::PruneBuildCache { op } => {
            let freed = if let Some(mut usage) = app.docker.disk {
                let freed = usage.build_cache.reclaimable;
                usage.build_cache.size = usage.build_cache.size.saturating_sub(freed);
                usage.build_cache.reclaimable = 0;
                usage.build_cache.count = usage.build_cache.active;
                app.apply(Event::DiskUsage(usage));
                freed
            } else {
                0
            };
            let detail = if freed > 0 { format!("Freed {}", innovate_core::format::bytes(freed)) } else { "Nothing to remove".into() };
            return Some((op, Ok(Some(detail))));
        }
        D::Pull { op, .. } | D::Connect { op, .. } => return Some((op, Err(DEMO_ONLY.into()))),
    };
    Some((op, Ok(None)))
}

fn aspire(app: &mut App, command: AspireCommand) -> Done {
    use AspireCommand as A;
    let op = match command {
        A::Refresh | A::SetKnown(_) | A::LoadIntegrations { .. } => return None,
        A::Select(path) => {
            // Choosing an AppHost forgets the last one's session, and only Shop has one to show.
            let running = app.aspire.app_hosts.iter().any(|h| h.path == SHOP && h.state == AppHostState::Running);
            if running && path.as_deref() == Some(SHOP) {
                super::session().into_iter().for_each(|event| app.apply(event));
            }
            return None;
        }
        A::Doctor => {
            app.apply(Event::Doctor(doctor()));
            return None;
        }
        A::WatchMetric { id, seconds } => {
            let instrument = id.and_then(|id| app.aspire.instruments.iter().find(|i| i.id == id).cloned());
            if let (Some(instrument), Some(path)) = (instrument, app.aspire.selected.clone()) {
                app.apply(Event::Metric { path, data: metric(&instrument, seconds) });
            }
            return None;
        }
        A::Start { op, path } | A::Restart { op, path } => {
            app_host(app, &path, AppHostState::Running);
            op
        }
        A::Stop { op, path } => {
            app_host(app, &path, AppHostState::Stopped);
            op
        }
        A::Resource { op, path, resource, command } => {
            let running = command != "stop";
            let mut list = app.aspire.resources.clone();
            for r in list.iter_mut().filter(|r| r.name == resource) {
                r.state = if running { "Running" } else { "Exited" }.into();
                r.health = running.then_some(ResourceHealth::Healthy);
                r.health_reports.clear();
                r.exit_code = (!running).then_some(0);
                for c in &mut r.commands {
                    c.enabled = (c.name == "start") != running;
                }
            }
            app.apply(Event::Resources { path, resources: list });
            op
        }
        A::Discover { op, .. } | A::AddIntegration { op, .. } | A::NewProject { op, .. } | A::Export { op, .. } => {
            return Some((op, Err(DEMO_ONLY.into())));
        }
    };
    Some((op, Ok(None)))
}

fn app_host(app: &mut App, path: &str, state: AppHostState) {
    let mut hosts = app.aspire.app_hosts.clone();
    for host in hosts.iter_mut().filter(|h| h.path == path) {
        host.state = state;
        host.error = None;
    }
    app.apply(Event::AppHosts(hosts));
    // Only one AppHost has made-up telemetry behind it.
    if path == SHOP {
        let resources = if state == AppHostState::Running { resources() } else { Vec::new() };
        app.apply(Event::Resources { path: path.to_owned(), resources });
    }
}

fn containers(app: &mut App, change: impl Fn(&mut Container)) {
    let mut list = app.docker.containers.clone();
    list.iter_mut().for_each(change);
    app.apply(Event::Containers(list));
}

fn keep_containers(app: &mut App, keep: impl Fn(&Container) -> bool) {
    let list = app.docker.containers.iter().filter(|c| keep(c)).cloned().collect();
    app.apply(Event::Containers(list));
}

fn set_state(c: &mut Container, state: ContainerState) {
    c.state = state;
    c.health = None;
    c.status = match state {
        ContainerState::Running => "Up 1 second",
        ContainerState::Paused => "Up 1 second (Paused)",
        _ => "Exited (0) 1 second ago",
    }
    .into();
}

fn container_details(c: &Container) -> ContainerDetails {
    if c.image.contains("redis") {
        return redis_details(c.id.clone());
    }
    ContainerDetails {
        id: c.id.clone(),
        started: c.created,
        restart_policy: "no".into(),
        working_dir: "/".into(),
        hostname: c.short_id().into(),
        entrypoint: vec![c.command.clone()],
        env: vec![("PATH".into(), "/usr/local/sbin:/usr/local/bin:/usr/bin".into())],
        networks: c.networks.iter().map(|network| Endpoint { network: network.clone(), ..Endpoint::default() }).collect(),
        raw_json: serde_json::json!({ "Id": c.id, "Name": format!("/{}", c.name), "Config": { "Image": c.image } }).to_string(),
        ..ContainerDetails::default()
    }
}

fn image_details(image: &Image) -> ImageDetails {
    if image.display_name().contains("postgres") {
        return postgres_details(image.id.clone());
    }
    ImageDetails {
        id: image.id.clone(),
        os: "linux".into(),
        arch: "amd64".into(),
        env: vec![("PATH".into(), "/usr/local/sbin:/usr/local/bin:/usr/bin".into())],
        working_dir: "/".into(),
        layers: vec![ImageLayer {
            created: image.created,
            created_by: "COPY . / # buildkit".into(),
            size: image.size,
            comment: String::new(),
        }],
        raw_json: serde_json::json!({ "Id": image.id, "RepoTags": image.tags, "Size": image.size }).to_string(),
        ..ImageDetails::default()
    }
}

fn plain_log(c: &Container) -> Vec<LogLine> {
    [(30, format!("Starting {}", c.name)), (29, "Configuration loaded".into()), (28, "Ready".into())]
        .map(|(seconds, text)| LogLine { at: Some(ago(seconds)), text, ..LogLine::default() })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs what the window would, without its pauses.
    fn drain(app: &mut App, inbox: &mpsc::Receiver<Command>) {
        while let Ok(command) = inbox.try_recv() {
            answer(app, command);
        }
    }

    #[test]
    fn operations_finish_and_change_what_they_name() {
        let (commands, inbox) = mpsc::channel();
        let mut app = super::super::app(Backend::Channel(commands));
        let id = app.docker.containers[0].id.clone();

        app.start(id.clone(), "Stopping cache", |op| DockerCommand::Stop { op, id: id.clone() });
        assert!(app.busy(&id).is_some());
        drain(&mut app, &inbox);
        assert!(app.busy(&id).is_none());
        assert_eq!(app.docker.container(&id).map(|c| c.state), Some(ContainerState::Exited));

        app.start(id.clone(), "Removing cache", |op| DockerCommand::RemoveContainer { op, id: id.clone(), force: false, volumes: false });
        drain(&mut app, &inbox);
        assert!(app.docker.container(&id).is_none());
    }

    #[test]
    fn coming_back_to_an_app_host_brings_its_session_back() {
        let (commands, inbox) = mpsc::channel();
        let mut app = super::super::app(Backend::Channel(commands));
        app.select_app_host(Some(BILLING.into()));
        drain(&mut app, &inbox);
        assert!(app.aspire.resources.is_empty() && app.aspire.logs.is_empty());

        app.select_app_host(Some(SHOP.into()));
        drain(&mut app, &inbox);
        assert!(!app.aspire.resources.is_empty() && !app.aspire.logs.is_empty());
        assert!(!app.aspire.traces.is_empty() && !app.aspire.instruments.is_empty());
    }

    #[test]
    fn inspecting_a_container_shows_its_details() {
        let (commands, inbox) = mpsc::channel();
        let mut app = super::super::app(Backend::Channel(commands));
        let id = app.docker.containers[4].id.clone();
        containers::show(&mut app, &id, Tab::Logs);
        drain(&mut app, &inbox);
        assert!(app.docker.details(&id).is_some());
        assert!(app.consoles.contains_key(&LogSource::Container(id)));
    }

    #[test]
    fn pruning_build_cache_in_demo_frees_space_and_export_reports_demo() {
        let (commands, inbox) = mpsc::channel();
        let mut app = super::super::app(Backend::Channel(commands));
        app.settings.confirm_destructive = false;
        let before = app.docker.disk.expect("demo disk").build_cache.reclaimable;
        assert!(before > 0);

        crate::pages::overview::ask_prune_build_cache(&mut app, before);
        drain(&mut app, &inbox);
        let after = app.docker.disk.expect("disk after prune").build_cache;
        assert_eq!(after.reclaimable, 0);
        assert_eq!(after.size, 0);
        assert!(app.toasts.iter().any(|t| t.notice.detail.as_deref() == Some("Freed 6.12 GB")));

        app.start_export_app_host(SHOP, "/tmp/Shop-telemetry.zip".into());
        drain(&mut app, &inbox);
        assert!(app.toasts.iter().any(|t| t.notice.title == "Exporting Shop telemetry failed"));
    }
}
