//! A made-up machine, for `--demo`, snapshots and tests: a running shop in Aspire, a Compose
//! blog beside it, and the odds and ends a real Docker engine collects. The same on every run.

pub mod engine;

use std::collections::BTreeMap;

use innovate_core::aspire::*;
use innovate_core::docker::*;
use innovate_core::settings::Settings;
use innovate_core::telemetry::*;
use innovate_core::{DockerCommand, Event, LogLine, LogSource};
use jiff::{SignedDuration, Timestamp};

use crate::app::{App, Route};
use crate::backend::Backend;
use crate::pages::containers::{self, Tab};

pub const SHOP: &str = "/home/dev/src/Shop/Shop.AppHost/Shop.AppHost.csproj";
const BILLING: &str = "/home/dev/src/Billing/Billing.AppHost/Billing.AppHost.csproj";
const LAB: &str = "/home/dev/src/lab/apphost.cs";

/// The moment the demo is frozen at.
pub fn now() -> Timestamp {
    Timestamp::from_second(1_781_272_800).unwrap_or_default()
}

fn ago(seconds: i64) -> Timestamp {
    now() - SignedDuration::from_secs(seconds)
}

pub fn app(backend: Backend) -> App {
    let settings =
        Settings { app_hosts: vec![SHOP.into(), BILLING.into(), LAB.into()], selected_app_host: Some(SHOP.into()), ..Settings::default() };
    let mut app = App::new(settings, backend, now());
    for event in events() {
        app.apply(event);
    }
    app
}

/// Everything the backends would have said by now.
pub fn events() -> Vec<Event> {
    let containers = containers();
    let mut events = vec![
        Event::Engine(EngineStatus::Connected(Box::new(engine()))),
        Event::Images(images(&containers)),
        Event::Volumes(volumes(&containers)),
        Event::Networks(networks(&containers)),
        Event::DiskUsage(disk()),
    ];
    let running: Vec<_> = containers.iter().filter(|c| c.state == ContainerState::Running).map(|c| c.id.clone()).collect();
    events.push(Event::Containers(containers));
    events.extend((0..90).map(|second| Event::Stats(running.iter().enumerate().map(|(i, id)| (id.clone(), sample(i, second))).collect())));
    events.extend(engine_events().into_iter().rev().map(Event::EngineEvent));
    let path = || SHOP.to_owned();
    events.extend([
        Event::Tools(ToolStatus::Ready { cli_version: "13.6.0".into(), sdk_version: "11.0.101".into() }),
        Event::AppHosts(vec![
            AppHost {
                path: path(),
                state: AppHostState::Running,
                sdk_version: Some("13.6.0".into()),
                pid: Some(48_213),
                dashboard_url: Some("https://localhost:17143".into()),
                ..AppHost::default()
            },
            AppHost { path: BILLING.into(), sdk_version: Some("13.5.2".into()), ..AppHost::default() },
            AppHost {
                path: LAB.into(),
                state: AppHostState::Failed,
                error: Some("CS0103: The name 'builder' does not exist in the current context".into()),
                ..AppHost::default()
            },
        ]),
        Event::Doctor(doctor()),
        Event::Integrations(demo_integrations()),
    ]);
    events.extend(session());
    events
}

/// What the running AppHost reports about itself.
fn session() -> Vec<Event> {
    let path = || SHOP.to_owned();
    vec![
        Event::Resources { path: path(), resources: resources() },
        Event::ConsoleLines { source: LogSource::AppHost(path()), reset: true, lines: console() },
        Event::Logs { path: path(), reset: true, entries: logs() },
        Event::Spans { path: path(), reset: true, spans: spans() },
        Event::Instruments { path: path(), instruments: instruments() },
        Event::Metric { path: path(), data: metric(&instruments()[0], 900) },
    ]
}

// Scenes

pub fn open_container(app: &mut App, tab: Tab) {
    let Some(id) = app.docker.containers.iter().find(|c| c.name.starts_with("cache")).map(|c| c.id.clone()) else { return };
    containers::show(app, &id, tab);
    app.apply(Event::ContainerDetails(Box::new(redis_details(id.clone()))));
    app.apply(Event::ConsoleLines { source: LogSource::Container(id), reset: true, lines: redis_log() });
}

fn redis_details(id: String) -> ContainerDetails {
    ContainerDetails {
        started: Some(ago(2_520)),
        restart_policy: "no".into(),
        working_dir: "/data".into(),
        hostname: short_id(&id).into(),
        id,
        entrypoint: vec!["/bin/sh".into()],
        cmd: vec!["-c".into(), "redis-server --requirepass $REDIS_PASSWORD".into()],
        env: vec![("REDIS_PASSWORD".into(), "q7Yw1ZkP".into()), ("PATH".into(), "/usr/local/sbin:/usr/local/bin:/usr/bin".into())],
        networks: vec![Endpoint {
            network: "aspire-session-network-Shop".into(),
            ip: "172.20.0.2".into(),
            gateway: "172.20.0.1".into(),
            ..Endpoint::default()
        }],
        raw_json: "{\n  \"Id\": \"cache-ybrunmvh\",\n  \"Name\": \"/cache-ybrunmvh\",\n  \"Config\": {\n    \"Image\": \"docker.io/library/redis:8.2\",\n    \"WorkingDir\": \"/data\",\n    \"Cmd\": [\"redis-server\", \"--appendonly\", \"yes\"]\n  },\n  \"State\": {\n    \"Status\": \"running\",\n    \"Running\": true,\n    \"Pid\": 4182\n  },\n  \"NetworkSettings\": {\n    \"IPAddress\": \"172.20.0.2\"\n  }\n}".into(),
        ..ContainerDetails::default()
    }
}

fn redis_log() -> Vec<LogLine> {
    let lines = [
        (2_520, "\x1b[2m1:C\x1b[0m oO0OoO0OoO0Oo Redis is starting oO0OoO0OoO0Oo"),
        (2_519, "\x1b[2m1:C\x1b[0m Redis version=8.2.1, bits=64, commit=00000000, modified=0, pid=1, just started"),
        (2_519, "\x1b[2m1:M\x1b[0m \x1b[33m# Warning: no config file specified, using the default config\x1b[0m"),
        (2_518, "\x1b[2m1:M\x1b[0m Running mode=standalone, port=6379."),
        (2_518, "\x1b[2m1:M\x1b[0m \x1b[32m* Ready to accept connections tcp\x1b[0m"),
    ];
    lines.iter().map(|(secs, t)| LogLine { at: Some(ago(*secs)), text: (*t).into(), ..LogLine::default() }).collect()
}

pub fn container_inspect(app: &mut App) {
    open_container(app, Tab::Inspect);
    app.pages.containers.inspect.json_query.replace_text_recorded("redis");
    app.changed();
}

pub fn container_logs_search(app: &mut App) {
    open_container(app, Tab::Logs);
    app.pages.containers.logs.timestamps = true;
    app.pages.containers.logs.follow = false;
    app.pages.containers.logs.at_bottom = false;
    app.pages.containers.logs.query.replace_text_recorded("Redis");
    app.changed();
}

pub fn container_terminal(app: &mut App) {
    open_container(app, Tab::Terminal);
    let Some(id) = app.pages.containers.open.clone() else { return };
    let sess = app.pages.containers.terminal.ensure(&id);
    sess.log.push("\x1b[1m$ redis-cli ping\x1b[0m\nPONG\n");
    sess.log.push("\x1b[1m$ cat /missing\x1b[0m\n\x1b[31mcat: /missing: No such file or directory\nExited with code 1\x1b[0m\n");
    sess.history = vec!["redis-cli ping".into(), "cat /missing".into()];
    app.changed();
}

pub fn container_terminal_stopped(app: &mut App) {
    let Some(id) = app.docker.containers.iter().find(|c| c.state == ContainerState::Exited).map(|c| c.id.clone()) else { return };
    containers::show(app, &id, Tab::Terminal);
}

pub fn container_run(app: &mut App) {
    containers::open_run(app, Some("nginx:1.27-alpine".into()));
    if let Some(run) = app.pages.containers.run.as_mut() {
        run.name.replace_text_recorded("docs-preview");
        run.add_port();
        run.ports[0].host.replace_text_recorded("8088");
        run.ports[0].container.replace_text_recorded("80");
        run.add_env();
        run.env[0].key.replace_text_recorded("NGINX_PORT");
        run.env[0].value.replace_text_recorded("80");
        run.add_mount();
        run.mounts[0].source.replace_text_recorded("docs_html");
        run.mounts[0].target.replace_text_recorded("/usr/share/nginx/html");
        run.mounts[0].read_only = true;
    }
    app.changed();
}

pub fn container_run_pulling(app: &mut App) {
    containers::open_run(app, Some("postgres:18".into()));
    let op = app.start("run:postgres:18", "Running postgres:18", |op| DockerCommand::Pull { op, reference: "postgres:18".into() });
    if let Some(run) = app.pages.containers.run.as_mut() {
        run.running_op = Some(op);
    }
    app.apply(Event::OpProgress { op, fraction: Some(0.64), message: "Pulling layer 3 of 5 · 84 MB of 136 MB".into() });
}

pub fn container_rename(app: &mut App) {
    app.navigate(Route::Containers);
    if let Some(id) = app.docker.containers.iter().find(|c| c.name == "registry").map(|c| c.id.clone()) {
        containers::open_rename(app, &id);
    }
}

pub fn container_bulk(app: &mut App) {
    app.navigate(Route::Containers);
    for c in app.docker.containers.iter().take(2) {
        app.pages.containers.checked.insert(c.id.clone());
    }
    app.changed();
}

pub fn containers_empty(app: &mut App) {
    app.apply(Event::Containers(Vec::new()));
    app.navigate(Route::Containers);
}

pub fn containers_loading(app: &mut App) {
    app.apply(Event::Engine(EngineStatus::Connecting));
    app.navigate(Route::Containers);
}

pub fn compose_no_config(app: &mut App) {
    let mut list = app.docker.containers.clone();
    let mut labels = BTreeMap::new();
    labels.insert(Owner::COMPOSE_PROJECT_LABEL.into(), "analytics".into());
    labels.insert(Owner::COMPOSE_SERVICE_LABEL.into(), "worker".into());
    list.push(Container {
        id: id("analytics-worker-1"),
        name: "analytics-worker-1".into(),
        image: "python:3.13-slim".into(),
        state: ContainerState::Exited,
        status: "Exited (0)".into(),
        created: Some(ago(7_200)),
        labels,
        owner: Owner::Compose { project: "analytics".into(), service: "worker".into() },
        ..Container::default()
    });
    app.apply(Event::Containers(list));
    app.navigate(Route::Compose);
}

pub fn compose_empty(app: &mut App) {
    let non_compose = app.docker.containers.iter().filter(|c| !matches!(c.owner, Owner::Compose { .. })).cloned().collect();
    app.apply(Event::Containers(non_compose));
    app.navigate(Route::Compose);
}

pub fn compose_unavailable(app: &mut App) {
    app.apply(Event::Engine(EngineStatus::Unavailable {
        error: "Cannot connect to the Docker daemon at unix:///var/run/docker.sock.".into(),
        hint: "Start Docker Desktop or the docker service, then try again.".into(),
    }));
    app.navigate(Route::Compose);
}

/// Work in progress, with a notice of something finished and something failed.
pub fn activity(app: &mut App) {
    app.navigate(Route::Containers);
    let op = app.start("postgres:18", "Pulling postgres:18", |op| DockerCommand::Pull { op, reference: "postgres:18".into() });
    app.apply(Event::OpProgress { op, fraction: Some(0.62), message: "84 MB of 136 MB".into() });
    app.notify(innovate_core::NoticeLevel::Success, "Pruning images: done", Some("Freed 1.2 GB".into()));
    app.notify(
        innovate_core::NoticeLevel::Error,
        "Starting blog-web-1 failed",
        Some("Ports are not available: 8080 is already in use.".into()),
    );
}

pub fn open_image(app: &mut App, tab: crate::pages::images::Tab) {
    let Some(id) = app.docker.images.iter().find(|img| img.tags.iter().any(|t| t.contains("postgres:17.6"))).map(|img| img.id.clone())
    else {
        return;
    };
    crate::pages::images::show(app, &id);
    app.pages.images.tab = tab;
    app.apply(Event::ImageDetails(Box::new(postgres_details(id))));
}

fn postgres_details(id: String) -> ImageDetails {
    let short = short_id(&id);
    ImageDetails {
        os: "linux".into(),
        arch: "amd64".into(),
        author: "PostgreSQL Docker Community".into(),
        entrypoint: vec!["docker-entrypoint.sh".into()],
        cmd: vec!["postgres".into()],
        env: vec![
            ("PATH".into(), "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/usr/lib/postgresql/17/bin".into()),
            ("GOSU_VERSION".into(), "1.17".into()),
            ("LANG".into(), "en_US.utf8".into()),
            ("PG_MAJOR".into(), "17".into()),
            ("PGDATA".into(), "/var/lib/postgresql/data".into()),
        ],
        exposed_ports: vec!["5432/tcp".into()],
        working_dir: "/".into(),
        user: "postgres".into(),
        layers: vec![
            ImageLayer { created: Some(ago(25 * 86_400)), created_by: "/bin/sh -c #(nop)  CMD [\"postgres\"]".into(), size: 0, comment: String::new() },
            ImageLayer { created: Some(ago(25 * 86_400)), created_by: "/bin/sh -c #(nop)  EXPOSE 5432".into(), size: 0, comment: String::new() },
            ImageLayer { created: Some(ago(25 * 86_400)), created_by: "/bin/sh -c #(nop)  ENTRYPOINT [\"docker-entrypoint.sh\"]".into(), size: 0, comment: String::new() },
            ImageLayer { created: Some(ago(25 * 86_400)), created_by: "COPY docker-entrypoint.sh /usr/local/bin/ # buildkit".into(), size: 12_800, comment: String::new() },
            ImageLayer { created: Some(ago(25 * 86_400)), created_by: "/bin/sh -c #(nop)  ENV PGDATA=/var/lib/postgresql/data".into(), size: 0, comment: String::new() },
            ImageLayer {
                created: Some(ago(25 * 86_400)),
                created_by: "RUN |1 PG_MAJOR=17 /bin/sh -c set -eux; apt-get update; apt-get install -y --no-install-recommends postgresql-17 postgresql-contrib-17; rm -rf /var/lib/apt/lists/* # buildkit".into(),
                size: 298_000_000,
                comment: String::new(),
            },
            ImageLayer {
                created: Some(ago(25 * 86_400)),
                created_by: "/bin/sh -c set -eux; apt-get update; apt-get install -y --no-install-recommends locales ca-certificates; localedef -i en_US -f UTF-8 en_US.UTF-8".into(),
                size: 62_000_000,
                comment: String::new(),
            },
            ImageLayer { created: Some(ago(29 * 86_400)), created_by: "ADD debian-bookworm-slim.tar.xz / # buildkit".into(), size: 78_000_000, comment: String::new() },
        ],
        raw_json: format!("{{\n  \"Id\": \"{id}\",\n  \"RepoTags\": [\n    \"docker.io/library/postgres:17.6\"\n  ],\n  \"Os\": \"linux\",\n  \"Architecture\": \"amd64\",\n  \"Size\": 438000000,\n  \"ShortId\": \"{short}\"\n}}"),
        id,
    }
}

pub fn open_image_pull(app: &mut App) {
    app.navigate(Route::Images);
    crate::pages::images::open_pull(app);
    app.pages.images.pull.reference.replace_text_recorded("postgres:18");
    let op = app.start("postgres:18", "Pulling postgres:18", |op| DockerCommand::Pull { op, reference: "postgres:18".into() });
    app.pages.images.pull.op = Some(op);
    app.apply(Event::OpProgress { op, fraction: Some(0.62), message: "Downloading layer 3/5 — 84 MB of 136 MB".into() });
}

pub fn open_image_prune(app: &mut App) {
    app.navigate(Route::Images);
    crate::pages::images::open_prune(app);
    app.pages.images.prune.all = true;
    app.changed();
}

pub fn open_volume(app: &mut App) {
    if let Some(vol) = app.docker.volumes.iter_mut().find(|v| v.name == "shop-postgres-data") {
        vol.labels.insert("com.innovate.env".into(), "development".into());
        vol.labels.insert("com.innovate.backup".into(), "daily".into());
        vol.options.insert("type".into(), "ext4".into());
        vol.options.insert("o".into(), "noatime".into());
    }
    crate::pages::volumes::show(app, "shop-postgres-data");
}

pub fn open_volume_create(app: &mut App) {
    app.navigate(Route::Volumes);
    crate::pages::volumes::open_create(app);
    app.pages.volumes.create.name.replace_text_recorded("shop-uploads");
    app.pages
        .volumes
        .create
        .labels
        .push(crate::pages::volumes::LabelEntry { key: rune::TextEdit::new("app"), value: rune::TextEdit::new("shop") });
    app.changed();
}

pub fn open_volume_prune(app: &mut App) {
    app.navigate(Route::Volumes);
    crate::pages::volumes::open_prune(app);
    app.pages.volumes.prune.include_named = true;
    app.changed();
}

pub fn open_volumes_unmeasured(app: &mut App) {
    for v in &mut app.docker.volumes {
        v.size = None;
    }
    app.navigate(Route::Volumes);
}

pub fn open_network(app: &mut App) {
    if let Some(net) = app.docker.networks.iter_mut().find(|n| n.name == "aspire-session-network-Shop") {
        net.labels.insert("com.microsoft.developer.aspire.session".into(), "Shop".into());
    }
    crate::pages::networks::show(app, "aspire-session-network-Shop");
}

pub fn open_network_builtin(app: &mut App) {
    crate::pages::networks::show(app, "bridge");
}

pub fn open_network_create(app: &mut App) {
    app.navigate(Route::Networks);
    crate::pages::networks::open_create(app);
    app.pages.networks.create.name.replace_text_recorded("shop-internal");
    app.pages.networks.create.subnet.replace_text_recorded("172.28.0.0/16");
    app.pages.networks.create.internal = true;
    app.changed();
}

pub fn open_images_empty(app: &mut App) {
    app.apply(Event::Images(Vec::new()));
    app.navigate(Route::Images);
}

pub fn open_volumes_loading(app: &mut App) {
    app.apply(Event::Engine(EngineStatus::Connecting));
    app.navigate(Route::Volumes);
}

pub fn open_networks_unavailable(app: &mut App) {
    app.apply(Event::Engine(EngineStatus::Unavailable {
        error: "connect: no such file or directory (/var/run/docker.sock)".into(),
        hint: "Start Docker Desktop or the dockerd service, then try again.".into(),
    }));
    app.navigate(Route::Networks);
}

/// Overview when nothing is failing or unhealthy.
pub fn overview_healthy(app: &mut App) {
    app.aspire.app_hosts.retain(|h| h.state != AppHostState::Failed);
    app.aspire.resources.retain(|r| r.condition() != Condition::Failed);
    for c in &mut app.docker.containers {
        if c.health == Some(Health::Unhealthy) {
            c.health = Some(Health::Healthy);
        }
    }
    let entries = logs().into_iter().filter(|l| l.severity < Severity::Error).collect();
    app.apply(Event::Logs { path: SHOP.to_owned(), reset: true, entries });
    app.navigate(Route::Overview);
}

/// First run, before Docker or Aspire (.NET 11) is set up.
pub fn overview_first_run(app: &mut App) {
    app.apply(Event::Engine(EngineStatus::Unavailable {
        error: "Cannot connect to the Docker daemon at unix:///var/run/docker.sock.".into(),
        hint: "Start Docker Desktop or the Docker daemon, then check again.".into(),
    }));
    app.apply(Event::Tools(ToolStatus::Missing {
        missing: ".NET 11 SDK and Aspire CLI".into(),
        help: "Install the .NET 11 SDK and run `dotnet tool install -g aspire` to manage AppHosts.".into(),
    }));
    app.select_app_host(None);
    app.apply(Event::AppHosts(Vec::new()));
    app.navigate(Route::Overview);
}

pub fn overview_prune_cache(app: &mut App) {
    app.navigate(Route::Overview);
    let reclaimable = app.docker.disk.map_or(0, |d| d.build_cache.reclaimable);
    crate::pages::overview::ask_prune_build_cache(app, reclaimable);
}

/// Command palette open with recent items ready.
pub fn palette(app: &mut App) {
    app.navigate(Route::Overview);
    app.palette.record_recent("page:Containers");
    app.palette.record_recent("page:Logs");
    app.palette.open_with("");
}

/// Command palette filtered by a fuzzy query with matched letters marked.
pub fn palette_search(app: &mut App) {
    app.navigate(Route::Overview);
    app.palette.open_with("cache");
}

/// Settings with third-party notices expanded.
pub fn settings_notices(app: &mut App) {
    app.pages.settings.notices_open = true;
    app.navigate(Route::Settings);
}

// Docker

fn engine() -> EngineInfo {
    EngineInfo {
        name: "workstation".into(),
        version: "29.1.0".into(),
        api_version: "1.52".into(),
        os: "Debian GNU/Linux 13".into(),
        arch: "x86_64".into(),
        kernel: "6.17.4".into(),
        cpus: 16,
        memory: 32 << 30,
        storage_driver: "overlay2".into(),
        root_dir: "/var/lib/docker".into(),
        endpoint: "unix:///var/run/docker.sock".into(),
    }
}

/// A plausible ID that's always the same for a name.
fn id(name: &str) -> String {
    let mut x = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    (0..4)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            format!("{x:016x}")
        })
        .collect()
}

struct Row {
    name: &'static str,
    image: &'static str,
    state: ContainerState,
    age: i64,
    ports: &'static [(u16, Option<u16>)],
    owner: Owner,
    health: Option<Health>,
    mount: Option<(&'static str, &'static str)>,
}

fn containers() -> Vec<Container> {
    use ContainerState::{Exited, Paused, Running};
    let aspire = |resource: &str| Owner::Aspire { resource: resource.into() };
    let compose = |service: &str| Owner::Compose { project: "blog".into(), service: service.into() };
    let row = |name, image, state, age, ports, owner| Row { name, image, state, age, ports, owner, health: None, mount: None };
    let rows = [
        row("cache-ybrunmvh", "docker.io/library/redis:8.2", Running, 2_520, &[(6379, Some(40_213))], aspire("cache-ybrunmvh")),
        Row {
            mount: Some(("shop-postgres-data", "/var/lib/postgresql/data")),
            ..row(
                "postgres-kqzmwtdp",
                "docker.io/library/postgres:17.6",
                Running,
                2_520,
                &[(5432, Some(40_214))],
                aspire("postgres-kqzmwtdp"),
            )
        },
        row(
            "messaging-hhvbcxne",
            "docker.io/library/rabbitmq:4.1-management",
            Running,
            2_515,
            &[(5672, Some(40_215)), (15672, Some(40_216))],
            aspire("messaging-hhvbcxne"),
        ),
        Row {
            health: Some(Health::Healthy),
            mount: Some(("blog_content", "/var/lib/ghost/content")),
            ..row("blog-web-1", "ghost:6-alpine", Running, 86_400 * 3, &[(2368, Some(8080))], compose("web"))
        },
        Row {
            health: Some(Health::Unhealthy),
            mount: Some(("blog_db", "/var/lib/mysql")),
            ..row("blog-db-1", "mysql:8.4", Running, 86_400 * 3, &[(3306, None), (33060, None)], compose("db"))
        },
        row("blog-backup-1", "restic/restic:0.18.0", Exited, 86_400 * 2, &[], compose("backup")),
        row("registry", "registry:3", Running, 86_400 * 41, &[(5000, Some(5000))], Owner::None),
        row("buildx_buildkit_default0", "moby/buildkit:buildx-stable-1", Paused, 86_400 * 12, &[], Owner::None),
        row("eager_hopper", "node:24-slim", Exited, 3_600 * 7, &[(3000, None)], Owner::None),
        row("sleepy_lovelace", "ubuntu:24.04", Exited, 86_400 * 20, &[], Owner::None),
    ];
    rows.into_iter().map(container).collect()
}

fn container(r: Row) -> Container {
    let mut labels = BTreeMap::new();
    let network = match &r.owner {
        Owner::Aspire { resource } => {
            labels.insert(Owner::ASPIRE_NAME_LABEL.into(), resource.clone());
            "aspire-session-network-Shop"
        }
        Owner::Compose { project, service } => {
            labels.insert(Owner::COMPOSE_PROJECT_LABEL.into(), project.clone());
            labels.insert(Owner::COMPOSE_SERVICE_LABEL.into(), service.clone());
            labels.insert("com.docker.compose.project.working_dir".into(), "/home/dev/src/blog".into());
            labels.insert("com.docker.compose.project.config_files".into(), "/home/dev/src/blog/compose.yaml".into());
            "blog_default"
        }
        Owner::None => "bridge",
    };
    Container {
        id: id(r.name),
        name: r.name.into(),
        image: r.image.into(),
        image_id: format!("sha256:{}", id(r.image)),
        command: "docker-entrypoint.sh".into(),
        state: r.state,
        status: match r.state {
            ContainerState::Running => "Running".into(),
            ContainerState::Paused => "Up 12 days (Paused)".into(),
            _ => "Exited (0)".into(),
        },
        health: r.health,
        created: Some(ago(r.age)),
        ports: r
            .ports
            .iter()
            .map(|&(container_port, host_port)| PortMapping {
                container_port,
                host_port,
                host_ip: host_port.map(|_| "127.0.0.1".into()),
                protocol: "tcp".into(),
            })
            .collect(),
        mounts: r
            .mount
            .iter()
            .map(|(source, target)| MountPoint {
                kind: "volume".into(),
                source: (*source).into(),
                target: (*target).into(),
                read_only: false,
            })
            .collect(),
        networks: vec![network.into()],
        labels,
        owner: r.owner,
    }
}

/// A steady load with a ripple and the odd spike, different for each container.
fn sample(container: usize, second: i64) -> StatsSample {
    let t = second as f64;
    let phase = container as f64 * 1.7;
    let ripple = (t / 7.0 + phase).sin() + (t / 2.3 + phase * 2.0).sin() * 0.4 + 1.5;
    let spike = if (second + container as i64 * 13) % 37 < 3 { 9.0 } else { 0.0 };
    let busy = [1.0, 2.6, 1.8, 3.4, 5.2, 0.3][container % 6];
    let memory = [34, 182, 148, 211, 418, 22][container % 6] as f64 * 1_048_576.0;
    StatsSample {
        at: ago(90 - second),
        cpu_percent: ripple * busy + spike,
        memory: (memory * (1.0 + ripple * 0.01)) as u64,
        memory_limit: 32 << 30,
        net_rx_rate: ripple * busy * 4_200.0,
        net_tx_rate: ripple * busy * 2_900.0,
        block_read_rate: if spike > 0.0 { 180_000.0 } else { 0.0 },
        block_write_rate: ripple * busy * 6_000.0,
        pids: 12 + container as u64,
    }
}

fn images(containers: &[Container]) -> Vec<Image> {
    let mb = |n: u64| n * 1_000_000;
    let rows: [(&str, u64, i64); 12] = [
        ("docker.io/library/redis:8.2", mb(137), 18),
        ("docker.io/library/postgres:17.6", mb(438), 25),
        ("docker.io/library/rabbitmq:4.1-management", mb(264), 31),
        ("ghost:6-alpine", mb(612), 9),
        ("mysql:8.4", mb(781), 40),
        ("restic/restic:0.18.0", mb(44), 66),
        ("registry:3", mb(58), 90),
        ("moby/buildkit:buildx-stable-1", mb(229), 35),
        ("node:24-slim", mb(226), 14),
        ("ubuntu:24.04", mb(78), 52),
        ("mcr.microsoft.com/dotnet/aspnet:11.0", mb(232), 6),
        ("", mb(318), 4),
    ];
    rows.into_iter()
        .map(|(tag, size, days)| {
            let image_id = format!("sha256:{}", id(tag));
            Image {
                tags: if tag.is_empty() { Vec::new() } else { vec![tag.into()] },
                digests: if tag.is_empty() {
                    Vec::new()
                } else {
                    vec![format!("{}@sha256:{}", Image::split_tag(tag).0, id(&format!("digest {tag}")))]
                },
                size,
                created: Some(ago(days * 86_400)),
                containers: containers.iter().filter(|c| c.image_id == image_id).count(),
                labels: BTreeMap::new(),
                id: image_id,
            }
        })
        .collect()
}

fn volumes(containers: &[Container]) -> Vec<Volume> {
    let anonymous = id("anonymous");
    let rows = [
        ("shop-postgres-data", 184, 9),
        ("blog_content", 932, 41),
        ("blog_db", 412, 41),
        ("nuget-cache", 2_611, 120),
        (anonymous.as_str(), 61, 22),
    ];
    rows.into_iter()
        .map(|(name, mb, days)| Volume {
            name: name.into(),
            driver: "local".into(),
            mountpoint: format!("/var/lib/docker/volumes/{name}/_data"),
            scope: "local".into(),
            created: Some(ago(days * 86_400)),
            size: Some(mb * 1_000_000),
            used_by: containers.iter().filter(|c| c.mounts.iter().any(|m| m.source == name)).map(|c| c.id.clone()).collect(),
            ..Volume::default()
        })
        .collect()
}

fn networks(containers: &[Container]) -> Vec<Network> {
    let rows = [
        ("bridge", "bridge", "172.17.0"),
        ("host", "host", ""),
        ("none", "null", ""),
        ("aspire-session-network-Shop", "bridge", "172.20.0"),
        ("blog_default", "bridge", "172.18.0"),
    ];
    rows.into_iter()
        .map(|(name, driver, prefix)| Network {
            id: id(name),
            name: name.into(),
            driver: driver.into(),
            scope: "local".into(),
            created: Some(ago(86_400 * 41)),
            attachable: name.starts_with("aspire"),
            subnets: if prefix.is_empty() {
                Vec::new()
            } else {
                vec![Subnet { subnet: format!("{prefix}.0/16"), gateway: format!("{prefix}.1") }]
            },
            containers: containers
                .iter()
                .filter(|c| c.state.is_active() && c.networks.iter().any(|n| n == name))
                .enumerate()
                .map(|(i, c)| NetworkMember {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    ipv4: format!("{prefix}.{}/16", i + 2),
                    mac: format!("02:42:ac:14:00:{:02x}", i + 2),
                    ..NetworkMember::default()
                })
                .collect(),
            ..Network::default()
        })
        .collect()
}

fn disk() -> DiskUsage {
    DiskUsage {
        images: Usage { count: 12, active: 10, size: 3_417_000_000, reclaimable: 550_000_000 },
        containers: Usage { count: 10, active: 6, size: 214_000_000, reclaimable: 87_000_000 },
        volumes: Usage { count: 5, active: 3, size: 4_200_000_000, reclaimable: 2_672_000_000 },
        build_cache: Usage { count: 143, active: 0, size: 6_120_000_000, reclaimable: 6_120_000_000 },
    }
}

fn engine_events() -> Vec<EngineEvent> {
    let rows = [
        (42, "container", "health_status: unhealthy", "blog-db-1"),
        (610, "image", "pull", "mcr.microsoft.com/dotnet/aspnet:11.0"),
        (2_515, "container", "start", "messaging-hhvbcxne"),
        (2_520, "container", "start", "postgres-kqzmwtdp"),
        (2_520, "container", "start", "cache-ybrunmvh"),
        (2_522, "network", "create", "aspire-session-network-Shop"),
        (25_200, "container", "die", "eager_hopper"),
    ];
    rows.into_iter()
        .map(|(seconds, kind, action, name)| EngineEvent {
            at: ago(seconds),
            kind: kind.into(),
            action: action.into(),
            actor: id(name),
            actor_name: name.into(),
        })
        .collect()
}

// Aspire

fn resources() -> Vec<Resource> {
    let commands = |running: bool| {
        [("start", "Start", !running), ("stop", "Stop", running), ("restart", "Restart", running)]
            .map(|(name, title, enabled)| ResourceCommand {
                name: name.into(),
                display_name: title.into(),
                description: format!("{title} the resource"),
                enabled,
            })
            .to_vec()
    };
    let url = |name: &str, url: &str| ResourceUrl { name: name.into(), display_name: None, url: url.into() };
    let needs = |names: &[&str]| {
        names
            .iter()
            .flat_map(|n| ["Reference", "WaitFor"].map(|kind| Relationship { kind: kind.into(), resource: (*n).into() }))
            .collect::<Vec<_>>()
    };
    let base = |name: &str, kind: &str, state: &str| Resource {
        name: name.into(),
        display_name: name.split('-').next().unwrap_or(name).into(),
        kind: kind.into(),
        state: state.into(),
        health: (state == "Running").then_some(ResourceHealth::Healthy),
        created: Some(ago(2_525)),
        started: Some(ago(2_518)),
        commands: commands(state == "Running"),
        ..Resource::default()
    };
    let contained = |name: &str, image: &str, port: u16| Resource {
        source: image.into(),
        urls: vec![url("tcp", &format!("tcp://localhost:{port}"))],
        properties: BTreeMap::from([("container.id".into(), id(name).into()), ("container.image".into(), image.into())]),
        health_reports: vec![HealthReport {
            name: format!("{}_check", name.split('-').next().unwrap_or(name)),
            status: Some("Healthy".into()),
            ..HealthReport::default()
        }],
        ..base(name, "Container", "Running")
    };
    let project = |name: &str, display: &str, state: &str, port: u16, deps: &[&str]| Resource {
        display_name: display.into(),
        source: format!("{display}.csproj"),
        urls: if port == 0 {
            Vec::new()
        } else {
            vec![url("https", &format!("https://localhost:{port}")), url("http", &format!("http://localhost:{}", port - 2_000))]
        },
        relationships: needs(deps),
        environment: vec![
            ("ASPNETCORE_ENVIRONMENT".into(), Some("Development".into())),
            ("ConnectionStrings__cache".into(), None),
            ("OTEL_SERVICE_NAME".into(), Some(display.into())),
        ],
        properties: BTreeMap::from([
            ("project.path".into(), format!("/home/dev/src/Shop/{display}/{display}.csproj").into()),
            ("executable.pid".into(), (48_300 + port % 97).into()),
        ]),
        ..base(name, "Project", state)
    };
    let parameter = |name: &str, state: &str| Resource {
        name: name.into(),
        display_name: name.into(),
        kind: "Parameter".into(),
        state: state.into(),
        source: format!("Parameters:{name}"),
        ..Resource::default()
    };
    vec![
        contained("cache-ybrunmvh", "docker.io/library/redis:8.2", 40_213),
        contained("postgres-kqzmwtdp", "docker.io/library/postgres:17.6", 40_214),
        Resource { display_name: "shopdb".into(), source: String::new(), relationships: vec![Relationship { kind: "Parent".into(), resource: "postgres".into() }], ..base("shopdb", "PostgresDatabaseResource", "Running") },
        contained("messaging-hhvbcxne", "docker.io/library/rabbitmq:4.1-management", 40_215),
        project("catalog-api-mwrzdptc", "catalog-api", "Running", 7_301, &["shopdb", "cache"]),
        Resource {
            health: Some(ResourceHealth::Unhealthy),
            health_reports: vec![HealthReport {
                name: "https_/health_200_check".into(),
                status: Some("Unhealthy".into()),
                description: Some("Discover endpoint https://localhost:7302/health is not responding with code in 200...299 range, the current status is ServiceUnavailable.".into()),
                exception: None,
            }],
            ..project("basket-api-tqnvbxka", "basket-api", "Running", 7_302, &["cache", "messaging"])
        },
        project("ordering-worker-pdkcevwr", "ordering-worker", "Running", 0, &["messaging", "shopdb"]),
        project("webfrontend-zgkrypqs", "webfrontend", "Running", 7_300, &["catalog-api", "basket-api"]),
        Resource { exit_code: Some(0), health: None, stopped: Some(ago(2_500)), ..project("migrations-aqwhdmzs", "migrations", "Finished", 0, &["shopdb"]) },
        Resource { exit_code: Some(134), health: None, stopped: Some(ago(2_490)), ..project("recommender-uytbnwel", "recommender", "Exited", 0, &["catalog-api"]) },
        Resource { hidden: true, ..base("aspire-dashboard", "Executable", "Running") },
        parameter("postgres-password", "Running"),
        parameter("stripe-api-key", "Running"),
    ]
}

fn console() -> Vec<LogLine> {
    let rows = [
        ("migrations-aqwhdmzs", "\x1b[32minfo\x1b[39m: Shop.Migrations[0]\n      Applied 14 migrations to shopdb", false),
        (
            "catalog-api-mwrzdptc",
            "\x1b[32minfo\x1b[39m: Microsoft.Hosting.Lifetime[14]\n      Now listening on: https://localhost:7301",
            false,
        ),
        (
            "basket-api-tqnvbxka",
            "\x1b[32minfo\x1b[39m: Microsoft.Hosting.Lifetime[14]\n      Now listening on: https://localhost:7302",
            false,
        ),
        ("recommender-uytbnwel", "Unhandled exception. System.IO.FileNotFoundException: Could not find file 'model.onnx'.", true),
        ("recommender-uytbnwel", "   at Shop.Recommender.Model.Load(String path) in Model.cs:line 27", true),
        (
            "webfrontend-zgkrypqs",
            "\x1b[32minfo\x1b[39m: Microsoft.Hosting.Lifetime[0]\n      Application started. Press Ctrl+C to shut down.",
            false,
        ),
        (
            "basket-api-tqnvbxka",
            "\x1b[33mwarn\x1b[39m: Shop.Basket.Broker[3]\n      Connection to messaging dropped, retrying in 2s",
            false,
        ),
        ("catalog-api-mwrzdptc", "\x1b[32minfo\x1b[39m: Shop.Catalog.Products[1]\n      Served 24 products from cache", false),
        ("ordering-worker-pdkcevwr", "\x1b[32minfo\x1b[39m: Shop.Ordering.Worker[0]\n      Order 10482 confirmed", false),
    ];
    (0..6)
        .flat_map(|round| rows.iter().enumerate().map(move |(i, row)| (round * rows.len() as i64 + i as i64, row)))
        .flat_map(|(n, (resource, text, stderr))| {
            text.lines().map(move |line| LogLine {
                at: Some(ago(2_500 - n * 40)),
                resource: Some((*resource).into()),
                text: line.into(),
                stderr: *stderr,
            })
        })
        .collect()
}

/// `(service, name, kind, parent, start ms, length ms, error, attributes)` for one kind of request.
type SpanRow = (&'static str, &'static str, SpanKind, Option<usize>, i64, i64, bool, &'static [(&'static str, &'static str)]);

const BROWSE: &[SpanRow] = &[
    (
        "webfrontend",
        "GET /",
        SpanKind::Server,
        None,
        0,
        84,
        false,
        &[("http.request.method", "GET"), ("url.path", "/"), ("http.response.status_code", "200")],
    ),
    (
        "webfrontend",
        "GET",
        SpanKind::Client,
        Some(0),
        6,
        61,
        false,
        &[("http.request.method", "GET"), ("url.full", "https://catalog-api/products")],
    ),
    (
        "catalog-api",
        "GET /products",
        SpanKind::Server,
        Some(1),
        9,
        55,
        false,
        &[("http.request.method", "GET"), ("http.route", "/products"), ("http.response.status_code", "200")],
    ),
    ("catalog-api", "GET", SpanKind::Client, Some(2), 12, 3, false, &[("db.system", "redis"), ("db.statement", "GET products:all")]),
    (
        "catalog-api",
        "shopdb",
        SpanKind::Client,
        Some(2),
        17,
        34,
        false,
        &[("db.system", "postgresql"), ("db.statement", "SELECT id, name, price FROM products ORDER BY name LIMIT 24")],
    ),
    ("webfrontend", "render Home", SpanKind::Internal, Some(0), 70, 11, false, &[]),
];
const CHECKOUT: &[SpanRow] = &[
    (
        "webfrontend",
        "POST /checkout",
        SpanKind::Server,
        None,
        0,
        412,
        true,
        &[("http.request.method", "POST"), ("http.response.status_code", "500")],
    ),
    (
        "webfrontend",
        "POST",
        SpanKind::Client,
        Some(0),
        8,
        396,
        true,
        &[("http.request.method", "POST"), ("url.full", "https://basket-api/basket/checkout")],
    ),
    (
        "basket-api",
        "POST /basket/checkout",
        SpanKind::Server,
        Some(1),
        12,
        388,
        true,
        &[("http.route", "/basket/checkout"), ("http.response.status_code", "503")],
    ),
    ("basket-api", "HGETALL", SpanKind::Client, Some(2), 15, 4, false, &[("db.system", "redis"), ("db.statement", "HGETALL basket:8812")]),
    (
        "basket-api",
        "orders publish",
        SpanKind::Producer,
        Some(2),
        24,
        371,
        true,
        &[("messaging.system", "rabbitmq"), ("messaging.destination.name", "orders")],
    ),
];
const ORDER: &[SpanRow] = &[
    (
        "ordering-worker",
        "orders process",
        SpanKind::Consumer,
        None,
        0,
        47,
        false,
        &[("messaging.system", "rabbitmq"), ("messaging.destination.name", "orders")],
    ),
    (
        "ordering-worker",
        "shopdb",
        SpanKind::Client,
        Some(0),
        5,
        18,
        false,
        &[("db.system", "postgresql"), ("db.statement", "INSERT INTO orders (id, total) VALUES ($1, $2)")],
    ),
    (
        "ordering-worker",
        "shopdb",
        SpanKind::Client,
        Some(0),
        26,
        9,
        false,
        &[("db.system", "postgresql"), ("db.statement", "UPDATE stock SET quantity = quantity - 1 WHERE product_id = $1")],
    ),
];

const TRACES: i64 = 48;

fn trace_rows(n: i64) -> &'static [SpanRow] {
    match n % 8 {
        3 => CHECKOUT,
        1 | 6 => ORDER,
        _ => BROWSE,
    }
}

fn trace_id(n: i64) -> String {
    id(&format!("trace {n}"))[..32].into()
}

fn spans() -> Vec<Span> {
    let pairs = |rows: &[(&str, &str)]| rows.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect();
    (0..TRACES)
        .flat_map(|n| {
            let trace_id = trace_id(n);
            let begin = ago(n * 37 + 3);
            // Each request is a little quicker or slower than the last.
            let stretch = 100 + (n * 53) % 90;
            trace_rows(n).iter().enumerate().map(move |(i, &(resource, name, kind, parent, start, length, error, attributes))| {
                let ms = |v: i64| SignedDuration::from_micros(v * stretch * 10);
                Span {
                    trace_id: trace_id.clone(),
                    span_id: format!("{:016x}", n * 100 + i as i64 + 1),
                    parent_id: parent.map(|p| format!("{:016x}", n * 100 + p as i64 + 1)),
                    name: name.into(),
                    kind,
                    resource: resource.into(),
                    instance: format!("{resource}-demo"),
                    scope: if kind == SpanKind::Server { "Microsoft.AspNetCore".into() } else { "System.Net.Http".into() },
                    start: begin + ms(start),
                    end: begin + ms(start + length),
                    error,
                    status_message: error.then(|| "The broker did not confirm the message in time.".into()),
                    attributes: pairs(attributes),
                    events: if error && kind == SpanKind::Producer {
                        vec![SpanEvent {
                            name: "exception".into(),
                            at: begin + ms(start + length),
                            attributes: pairs(&[
                                ("exception.type", "RabbitMQ.Client.Exceptions.PublishException"),
                                ("exception.message", "The broker did not confirm the message in time."),
                            ]),
                        }]
                    } else {
                        Vec::new()
                    },
                    links: Vec::new(),
                }
            })
        })
        .collect()
}

fn logs() -> Vec<LogEntry> {
    let rows: [(&str, Severity, &str, &str, &[(&str, &str)]); 8] = [
        (
            "webfrontend",
            Severity::Information,
            "Microsoft.AspNetCore.Hosting.Diagnostics",
            "Request finished HTTP/2 GET https://localhost:7300/ - 200 in 84.2ms",
            &[("StatusCode", "200"), ("ElapsedMilliseconds", "84.2")],
        ),
        ("catalog-api", Severity::Information, "Shop.Catalog.Products", "Served 24 products from cache", &[("Count", "24")]),
        ("ordering-worker", Severity::Information, "Shop.Ordering.Worker", "Order 10482 confirmed", &[("OrderId", "10482")]),
        (
            "basket-api",
            Severity::Warning,
            "Shop.Basket.Broker",
            "Connection to messaging dropped, retrying in 2s",
            &[("Delay", "00:00:02")],
        ),
        (
            "catalog-api",
            Severity::Debug,
            "Microsoft.EntityFrameworkCore.Database.Command",
            "Executed DbCommand (34ms) SELECT id, name, price FROM products ORDER BY name LIMIT 24",
            &[("elapsed", "34")],
        ),
        (
            "webfrontend",
            Severity::Information,
            "System.Net.Http.HttpClient.CatalogClient",
            "Received HTTP response headers after 61.3ms - 200",
            &[("StatusCode", "200")],
        ),
        (
            "basket-api",
            Severity::Error,
            "Shop.Basket.Checkout",
            "Checkout failed for basket 8812: the broker did not confirm the message in time.",
            &[("BasketId", "8812"), ("exception.type", "RabbitMQ.Client.Exceptions.PublishException")],
        ),
        ("ordering-worker", Severity::Trace, "Shop.Ordering.Worker", "Polling orders", &[]),
    ];
    const COUNT: i64 = 160;
    (0..COUNT)
        .map(|n| {
            // Errors are rare enough to stand out.
            let pick = if n % 8 == 6 && n % 48 != 6 { 0 } else { (n % 8) as usize };
            let (resource, severity, source, message, attributes) = rows[pick];
            let failed = severity == Severity::Error;
            LogEntry {
                id: n as u64 + 1,
                at: ago((COUNT - n) * 11) + SignedDuration::from_millis(n * 137 % 1_000),
                severity,
                resource: resource.into(),
                instance: format!("{resource}-demo"),
                message: message.into(),
                source: source.into(),
                event_name: None,
                attributes: attributes.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect(),
                trace_id: (severity >= Severity::Information).then(|| trace_id(if failed { 3 } else { 0 })),
                span_id: (severity >= Severity::Information).then(|| format!("{:016x}", if failed { 303 } else { 1 })),
            }
        })
        .collect()
}

fn instruments() -> Vec<Instrument> {
    let http = ["webfrontend", "catalog-api", "basket-api"].into_iter().flat_map(|resource| {
        [
            (
                "Microsoft.AspNetCore.Hosting",
                "http.server.request.duration",
                InstrumentKind::Histogram,
                "s",
                "Duration of HTTP server requests.",
            ),
            (
                "Microsoft.AspNetCore.Hosting",
                "http.server.active_requests",
                InstrumentKind::UpDownCounter,
                "{request}",
                "Number of active HTTP server requests.",
            ),
            ("System.Runtime", "dotnet.process.memory.working_set", InstrumentKind::Gauge, "By", "Physical memory mapped to the process."),
            (
                "System.Runtime",
                "dotnet.gc.collections",
                InstrumentKind::Counter,
                "{collection}",
                "Garbage collections since the process started.",
            ),
        ]
        .map(|row| (resource, row))
    });
    let orders = ("ordering-worker", ("Shop.Ordering", "shop.orders.confirmed", InstrumentKind::Counter, "{order}", "Orders confirmed."));
    http.chain([orders])
        .map(|(resource, (meter, name, kind, unit, description))| Instrument {
            id: InstrumentId { resource: resource.into(), meter: meter.into(), name: name.into() },
            kind,
            unit: unit.into(),
            description: description.into(),
        })
        .collect()
}

/// What an instrument measured over the last `seconds`.
pub fn metric(instrument: &Instrument, seconds: u32) -> MetricData {
    const EVERY: i64 = 10;
    let count = i64::from(seconds) / EVERY;
    let ripple = |i: i64, phase: f64| ((i as f64 / 6.0 + phase).sin() + 1.4) / 2.4;
    let point = |i: i64, value| MetricPoint { start: ago((count - i) * EVERY), end: ago((count - i - 1) * EVERY), value, reports: 1 };
    let routes: &[(&str, f64)] = match instrument.kind {
        InstrumentKind::Histogram => &[("/", 0.0), ("/products", 2.1)],
        _ => &[("", 0.0)],
    };
    let series = routes
        .iter()
        .map(|&(route, phase)| {
            let mut total = 0.0;
            let mut counts = vec![0_u64; 8];
            let points = (0..count)
                .map(|i| {
                    let v = ripple(i, phase);
                    point(
                        i,
                        match instrument.kind {
                            InstrumentKind::Counter => {
                                total += (v * 5.0).round();
                                MetricValue::Number(total)
                            }
                            InstrumentKind::UpDownCounter => MetricValue::Number((v * 9.0).round()),
                            InstrumentKind::Gauge => MetricValue::Number(118e6 + v * 24e6),
                            InstrumentKind::Histogram => {
                                for (bucket, share) in [4.0, 12.0, 20.0, 11.0, 5.0, 2.0, 1.0, 0.0].into_iter().enumerate() {
                                    counts[bucket] += (share * v) as u64;
                                }
                                let count = counts.iter().sum();
                                MetricValue::Histogram {
                                    sum: count as f64 * 0.04,
                                    count,
                                    counts: counts.clone(),
                                    bounds: vec![0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5],
                                }
                            }
                        },
                    )
                })
                .collect();
            let attributes = if route.is_empty() {
                Vec::new()
            } else {
                vec![("http.request.method".into(), "GET".into()), ("http.route".into(), route.into())]
            };
            MetricSeries { attributes, points }
        })
        .collect();
    MetricData { id: instrument.id.clone(), series }
}

fn doctor() -> Vec<DoctorCheck> {
    let check = |category: &str, name: &str, status, message: &str| DoctorCheck {
        category: category.into(),
        name: name.into(),
        status,
        message: message.into(),
        ..DoctorCheck::default()
    };
    vec![
        check("sdk", "dotnet-sdk", CheckStatus::Pass, ".NET SDK 11.0.101 found"),
        check("container", "container-runtime", CheckStatus::Pass, "Docker 29.1.0 is running"),
        DoctorCheck {
            fix: Some("Run `dotnet dev-certs https --trust`, then restart your browser.".into()),
            link: Some("https://aka.ms/aspire-prerequisites".into()),
            ..check("environment", "dev-certs", CheckStatus::Warning, "The HTTPS development certificate isn't fully trusted")
        },
    ]
}

pub fn console_paused(app: &mut App) {
    app.navigate(Route::Console);
    app.pages.console.timestamps = true;
    app.pages.console.follow = false;
    app.pages.console.query.replace_text_recorded("products");
    app.changed();
}

pub fn console_empty(app: &mut App) {
    app.navigate(Route::Console);
    app.consoles.clear();
    app.changed();
}

pub fn logs_inspector(app: &mut App) {
    app.navigate(Route::Logs);
    if let Some(err) = app.aspire.logs.iter_mut().rev().find(|l| l.severity == Severity::Error) {
        err.attributes.push((
            "exception.stacktrace".into(),
            "RabbitMQ.Client.Exceptions.PublishException: The broker did not confirm the message in time.\n   at Shop.Basket.Broker.PublishAsync(OrderPlaced evt, CancellationToken ct) in Broker.cs:line 84\n   at Shop.Basket.CheckoutEndpoint.HandleAsync(CheckoutRequest req) in CheckoutEndpoint.cs:line 41".into(),
        ));
        let id = err.id;
        app.pages.logs.attr_filters.push(crate::pages::logs::AttrFilter::new("BasketId", crate::pages::logs::AttrOp::Equals, "8812"));
        app.pages.logs.open = Some(id);
        app.pages.logs.table.select(id.to_string());
    }
    app.changed();
}

pub fn logs_paused(app: &mut App) {
    app.navigate(Route::Logs);
    let cap = app.aspire.logs.back().map(|e| e.id.saturating_sub(14));
    app.pages.logs.paused = true;
    app.pages.logs.paused_max_id = cap;
    app.changed();
}

pub fn logs_unavailable(app: &mut App) {
    app.navigate(Route::Logs);
    app.apply(Event::TelemetryUnavailable {
        path: SHOP.into(),
        reason: "Could not reach the Aspire dashboard telemetry endpoint on https://localhost:17143. Check that the AppHost is running."
            .into(),
    });
}

pub fn metrics_unavailable(app: &mut App) {
    app.navigate(Route::Metrics);
    app.apply(Event::MetricsUnavailable {
        path: SHOP.into(),
        reason: "Innovate can't read metrics from this version of Aspire yet. Look for an Innovate update, or open the AppHost's dashboard to see them. (Schema 99: no such column: end_time.)"
            .into(),
    });
}

/// Parameters among the resources, one of them still waiting for its value.
pub fn resources_parameters(app: &mut App) {
    app.settings.show_parameters = true;
    if let Some(r) = app.aspire.resources.iter_mut().find(|r| r.name == "stripe-api-key") {
        r.state = "ValueMissing".into();
    }
    app.navigate(Route::Resources);
}

pub fn console_picker(app: &mut App) {
    app.navigate(Route::Console);
    app.pages.console.resource_picker.open();
}

pub fn trace_waterfall(app: &mut App) {
    // Pick the checkout trace with error spans and attach a sample span link so every inspector section shows.
    let target_trace = trace_id(3);
    let linked_trace = trace_id(0);
    if let Some(trace) = app.aspire.traces.iter_mut().find(|t| t.id == target_trace)
        && let Some((span, _)) = trace.spans.get_mut(2)
        && span.links.is_empty()
    {
        span.links.push(SpanLink { trace_id: linked_trace, span_id: format!("{:016x}", 1) });
    }
    let span_id = format!("{:016x}", 303);
    crate::pages::traces::show_trace(app, &target_trace, Some(&span_id));
}

pub fn traces_empty(app: &mut App) {
    app.navigate(Route::Traces);
    app.apply(Event::Spans { path: SHOP.into(), reset: true, spans: Vec::new() });
}

pub fn metrics_counter(app: &mut App) {
    app.navigate(Route::Metrics);
    if let Some(inst) = app.aspire.instruments.iter().find(|i| i.kind == InstrumentKind::Counter).cloned() {
        app.pages.metrics.selected = Some(inst.id.clone());
        app.pages.metrics.counter_mode = crate::pages::metrics::data::CounterMode::Rate;
        app.apply(Event::Metric { path: SHOP.into(), data: metric(&inst, 900) });
    }
}

pub fn metrics_gauge(app: &mut App) {
    app.navigate(Route::Metrics);
    if let Some(inst) = app.aspire.instruments.iter().find(|i| i.kind == InstrumentKind::Gauge).cloned() {
        app.pages.metrics.selected = Some(inst.id.clone());
        app.apply(Event::Metric { path: SHOP.into(), data: metric(&inst, 900) });
    }
}

pub fn metrics_loading(app: &mut App) {
    app.navigate(Route::Metrics);
    app.aspire.metric = None;
    app.changed();
}

pub fn metrics_empty(app: &mut App) {
    app.navigate(Route::Metrics);
    app.apply(Event::Instruments { path: SHOP.into(), instruments: Vec::new() });
}

fn demo_integrations() -> Vec<Integration> {
    [
        ("Redis", "Aspire.Hosting.Redis", "13.6.0"),
        ("Redis", "Aspire.Hosting.Redis", "13.5.2"),
        ("PostgreSQL", "Aspire.Hosting.PostgreSQL", "13.6.0"),
        ("RabbitMQ", "Aspire.Hosting.RabbitMQ", "13.6.0"),
        ("SQL Server", "Aspire.Hosting.SqlServer", "13.6.0"),
        ("MongoDB", "Aspire.Hosting.MongoDB", "13.6.0"),
        ("Kafka", "Aspire.Hosting.Kafka", "13.6.0"),
        ("Azure Storage", "Aspire.Hosting.Azure.Storage", "13.6.0"),
    ]
    .into_iter()
    .map(|(name, package, version)| Integration { name: name.into(), package: package.into(), version: version.into() })
    .collect()
}

pub fn projects_missing_tools(app: &mut App) {
    app.apply(Event::Tools(ToolStatus::Missing {
        missing: ".NET 11 SDK and Aspire CLI".into(),
        help: "Install the .NET 11 SDK and run `curl -sSL https://aspire.dev/install.sh | bash` to add the Aspire CLI to your PATH.".into(),
    }));
    app.navigate(Route::Projects);
}

pub fn projects_empty(app: &mut App) {
    app.apply(Event::AppHosts(Vec::new()));
    app.select_app_host(None);
    app.navigate(Route::Projects);
}

pub fn projects_loading(app: &mut App) {
    app.aspire.loaded = false;
    app.navigate(Route::Projects);
}

pub fn projects_starting(app: &mut App) {
    app.apply(Event::AppHosts(vec![
        AppHost { path: SHOP.into(), state: AppHostState::Starting, sdk_version: Some("13.6.0".into()), ..AppHost::default() },
        AppHost { path: BILLING.into(), sdk_version: Some("13.5.2".into()), ..AppHost::default() },
    ]));
    app.navigate(Route::Projects);
}

pub fn projects_new_dialog(app: &mut App) {
    app.navigate(Route::Projects);
    crate::pages::projects::open_new_project(app);
    app.pages.projects.new_project.name.replace_text_recorded("Checkout");
}

pub fn projects_integration_dialog(app: &mut App) {
    app.navigate(Route::Projects);
    crate::pages::projects::open_add_integration(app, SHOP);
}

pub fn projects_discover_dialog(app: &mut App) {
    app.navigate(Route::Projects);
    crate::pages::projects::discovered(
        app,
        "/home/dev/src/Commerce".into(),
        vec![
            "/home/dev/src/Commerce/Store.AppHost/Store.AppHost.csproj".into(),
            "/home/dev/src/Commerce/Warehouse.AppHost/Warehouse.AppHost.csproj".into(),
            SHOP.into(),
        ],
    );
}

pub fn projects_export_dialog(app: &mut App) {
    app.navigate(Route::Projects);
    app.ask_export_app_host(SHOP);
}

pub fn resources_graph(app: &mut App) {
    app.pages.resources.mode = crate::pages::resources::Mode::Graph;
    app.navigate(Route::Resources);
}

pub fn resources_inspector(app: &mut App) {
    if let Some(pg) = app.aspire.resources.iter_mut().find(|r| r.name == "postgres-kqzmwtdp") {
        pg.volumes.push(ResourceVolume {
            source: "shop-postgres-data".into(),
            target: "/var/lib/postgresql/data".into(),
            mount_type: "volume".into(),
            read_only: false,
        });
    }
    if let Some(basket) = app.aspire.resources.iter_mut().find(|r| r.name == "basket-api-tqnvbxka") {
        basket.commands.push(ResourceCommand {
            name: "clear-cache".into(),
            display_name: "Clear cache".into(),
            description: "Flushes cached basket entries.".into(),
            enabled: true,
        });
    }
    crate::pages::resources::show(app, "basket-api-tqnvbxka");
}

pub fn resources_graph_inspector(app: &mut App) {
    app.pages.resources.mode = crate::pages::resources::Mode::Graph;
    crate::pages::resources::show(app, "catalog-api-mwrzdptc");
}

pub fn resources_empty(app: &mut App) {
    app.apply(Event::Resources { path: SHOP.into(), resources: Vec::new() });
    app.navigate(Route::Resources);
}

pub fn resources_starting(app: &mut App) {
    app.apply(Event::AppHosts(vec![AppHost {
        path: SHOP.into(),
        state: AppHostState::Starting,
        sdk_version: Some("13.6.0".into()),
        ..AppHost::default()
    }]));
    app.apply(Event::Resources { path: SHOP.into(), resources: Vec::new() });
    app.navigate(Route::Resources);
}

pub fn resources_failed(app: &mut App) {
    app.select_app_host(Some(LAB.into()));
    app.navigate(Route::Resources);
}

pub fn resources_loading(app: &mut App) {
    app.aspire.loaded = false;
    app.aspire.app_hosts.clear();
    app.navigate(Route::Resources);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_is_the_same_every_time_and_hangs_together() {
        let app = app(Backend::Null);
        assert_eq!(app.docker.containers, containers());
        assert!(app.docker.projects.iter().any(|p| p.name == "blog" && p.running == 2));
        assert_eq!(app.aspire.traces.len() as i64, TRACES);
        assert!(app.docker.volumes.iter().any(|v| !v.used_by.is_empty()));
        // Links between pages have somewhere to go.
        let cache = app.aspire.resource("cache-ybrunmvh").and_then(Resource::container_id).expect("has a container");
        assert!(app.docker.container(cache).is_some());
        for log in app.aspire.logs.iter().filter_map(|l| l.trace_id.as_ref()) {
            assert!(app.aspire.traces.iter().any(|t| &t.id == log));
        }
        for instrument in &app.aspire.instruments {
            assert!(!metric(instrument, 300).series[0].points.is_empty());
        }
    }
}
