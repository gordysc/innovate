//! What needs attention now, then how the machine is doing.

use std::collections::{HashMap, VecDeque};

use innovate_core::aspire::{AppHostState, Condition, Resource, ResourceHealth, ToolStatus};
use innovate_core::docker::{Container, ContainerState, DiskUsage, EngineEvent, EngineStatus, Health, StatsSample, Usage};
use innovate_core::telemetry::Severity;
use innovate_core::{AspireCommand, DockerCommand, OpId, format};
use jiff::{SignedDuration, Timestamp};
use rune::{Color, El, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, LineChart, Link, LinkVariant, natural_cmp};

use crate::app::{App, Docker, Route};
use crate::icons;
use crate::pages::{containers, images, logs, networks, resources, volumes};
use crate::theme::{self, Tone};
use crate::ui::dialogs::Confirm;
use crate::ui::widgets;
use crate::ui::{PageView, Ui};

pub const PRUNE_BUILD_CACHE_KEY: &str = "prune-build-cache";

/// Navigation targets for pages whose `show` helpers are being built in parallel branches.
/// Point each function at the real `pages::<module>::show` once those branches land.
pub mod jump {
    use crate::app::{App, Route};

    pub fn app_host(app: &mut App, path: &str) {
        app.select_app_host(Some(path.to_owned()));
        app.navigate(Route::Projects);
    }
}

/// An error log older than this stops counting as a problem to look at now.
const RECENT_ERRORS: SignedDuration = SignedDuration::from_mins(15);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProblemTarget {
    AppHost(String),
    Resource(String),
    Container(String),
    Logs(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub tone: Tone,
    pub kind: &'static str,
    pub title: String,
    pub detail: String,
    pub count: usize,
    pub at: Option<Timestamp>,
    pub target: ProblemTarget,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AggregateStats {
    pub labels: Vec<String>,
    pub cpu: Vec<f32>,
    pub memory: Vec<f32>,
    pub latest_cpu: f64,
    pub latest_memory: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BusyContainer {
    pub id: String,
    pub name: String,
    pub tone: Tone,
    pub cpu_percent: f64,
    pub memory: u64,
    pub cpu_history: Vec<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConditionCounts {
    pub healthy: usize,
    pub pending: usize,
    pub degraded: usize,
    pub failed: usize,
    pub idle: usize,
}

impl ConditionCounts {
    pub fn total(self) -> usize {
        self.healthy + self.pending + self.degraded + self.failed + self.idle
    }
}

#[derive(Default)]
pub struct State {
    problems: Vec<Problem>,
    stats: AggregateStats,
    busiest: Vec<BusyContainer>,
    conditions: ConditionCounts,
    cpu_hover: Option<usize>,
    memory_hover: Option<usize>,
    prune_op: Option<OpId>,
}

pub fn ask_prune_build_cache(app: &mut App, reclaimable: u64) {
    let confirm = Confirm::new(
        "Prune build cache?",
        format!("Removes unused build cache entries to free about {}. Future image builds may take longer.", format::bytes(reclaimable)),
        "Prune build cache",
        |s, _| {
            let id = s.start(PRUNE_BUILD_CACHE_KEY, "Pruning build cache", |op| DockerCommand::PruneBuildCache { op });
            s.pages.overview.prune_op = Some(id);
        },
    );
    app.ask(confirm);
}

pub fn finished(app: &mut App, op: OpId, result: &Result<Option<String>, String>) -> bool {
    if app.pages.overview.prune_op == Some(op) {
        app.pages.overview.prune_op = None;
        if result.is_ok() {
            app.send(DockerCommand::MeasureDisk);
        }
    }
    false
}

pub fn sync(app: &mut App) {
    let problems = collect_problems(app);
    let stats = aggregate_stats(&app.docker.stats);
    let busiest = busiest_containers(&app.docker, 5);
    let conditions = count_conditions(&app.aspire.resources, app.settings.show_hidden_resources);
    let page = &mut app.pages.overview;
    page.problems = problems;
    page.stats = stats;
    page.busiest = busiest;
    page.conditions = conditions;
    if page.cpu_hover.is_some_and(|i| i >= page.stats.cpu.len()) {
        page.cpu_hover = None;
    }
    if page.memory_hover.is_some_and(|i| i >= page.stats.memory.len()) {
        page.memory_hover = None;
    }
}

/// First run: neither Docker nor Aspire is ready or configured yet.
pub fn is_first_run(app: &App) -> bool {
    matches!(app.docker.engine, EngineStatus::Unavailable { .. })
        && app.aspire.app_hosts.is_empty()
        && !matches!(app.aspire.tools, ToolStatus::Checking)
}

/// Collects everything that needs attention, ordered by urgency: failed AppHosts, failing or
/// degraded resources, unhealthy or restarting containers, and recent error log groups.
pub fn collect_problems(app: &App) -> Vec<Problem> {
    let mut out = Vec::new();

    for host in &app.aspire.app_hosts {
        if host.state == AppHostState::Failed {
            out.push(Problem {
                tone: Tone::Bad,
                kind: "AppHost",
                title: host.name().to_owned(),
                detail: host.error.clone().unwrap_or_else(|| "Failed to start".to_owned()),
                count: 1,
                at: None,
                target: ProblemTarget::AppHost(host.path.clone()),
            });
        }
    }

    let mut resources: Vec<&Resource> = app
        .aspire
        .resources
        .iter()
        .filter(|r| (app.settings.show_hidden_resources || !r.hidden) && matches!(r.condition(), Condition::Failed | Condition::Degraded))
        .collect();
    resources.sort_by(|a, b| a.condition().cmp(&b.condition()).then_with(|| natural_cmp(&a.display_name, &b.display_name)));
    for r in resources {
        let tone = if r.condition() == Condition::Failed { Tone::Bad } else { Tone::Warn };
        out.push(Problem {
            tone,
            kind: "Resource",
            title: r.display_name.clone(),
            detail: resource_problem_detail(r),
            count: 1,
            at: r.stopped,
            target: ProblemTarget::Resource(r.name.clone()),
        });
    }

    let mut containers: Vec<&Container> = app
        .docker
        .containers
        .iter()
        // Docker keeps the last health result after a container exits, so it only counts while running.
        .filter(|c| {
            (c.state == ContainerState::Running && c.health == Some(Health::Unhealthy))
                || matches!(c.state, ContainerState::Restarting | ContainerState::Dead)
        })
        .collect();
    containers.sort_by(|a, b| {
        let rank = |c: &Container| match (c.state, c.health) {
            (_, Some(Health::Unhealthy)) | (ContainerState::Dead, _) => 0,
            _ => 1,
        };
        rank(a).cmp(&rank(b)).then_with(|| natural_cmp(&a.name, &b.name))
    });
    for c in containers {
        let (tone, detail) = container_problem_detail(c);
        out.push(Problem {
            tone,
            kind: "Container",
            title: c.name.clone(),
            detail,
            count: 1,
            at: None,
            target: ProblemTarget::Container(c.id.clone()),
        });
    }

    // Group identical error log messages per resource, keeping the newest timestamp.
    let mut log_groups: Vec<(String, String, usize, Timestamp)> = Vec::new();
    let recent = |at: Timestamp| app.now.duration_since(at) <= RECENT_ERRORS;
    // Newest first, so an idle page stops at the first old entry instead of reading them all every second.
    for entry in app.aspire.logs.iter().rev().take_while(|l| recent(l.at)).filter(|l| l.severity >= Severity::Error) {
        if let Some(group) = log_groups.iter_mut().find(|(res, msg, _, _)| res == &entry.resource && msg == &entry.message) {
            group.2 += 1;
        } else if log_groups.len() < 5 {
            log_groups.push((entry.resource.clone(), entry.message.clone(), 1, entry.at));
        }
    }
    for (resource, message, count, at) in log_groups {
        out.push(Problem {
            tone: Tone::Bad,
            kind: "Error log",
            title: resource.clone(),
            detail: message,
            count,
            at: Some(at),
            target: ProblemTarget::Logs(resource),
        });
    }

    out
}

fn resource_problem_detail(r: &Resource) -> String {
    if let Some(report) = r
        .health_reports
        .iter()
        .find(|h| h.status.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("Unhealthy") || s.eq_ignore_ascii_case("Degraded")))
        && let Some(desc) = report.description.as_deref().filter(|s| !s.is_empty())
    {
        return desc.to_owned();
    }
    if let Some(code) = r.exit_code.filter(|&c| c != 0) {
        return format!("Exited with code {code}");
    }
    match r.health {
        Some(ResourceHealth::Unhealthy) => "Health check failing".to_owned(),
        Some(ResourceHealth::Degraded) => "Degraded health".to_owned(),
        _ => r.state.clone(),
    }
}

fn container_problem_detail(c: &Container) -> (Tone, String) {
    if c.health == Some(Health::Unhealthy) {
        let detail = if c.status.is_empty() || c.status == "Running" { format!("Unhealthy · {}", c.image) } else { c.status.clone() };
        (Tone::Bad, detail)
    } else if c.state == ContainerState::Dead {
        (Tone::Bad, format!("Container dead · {}", c.image))
    } else {
        let detail = if c.status.is_empty() { format!("Restarting · {}", c.image) } else { c.status.clone() };
        (Tone::Warn, detail)
    }
}

pub fn count_conditions(resources: &[Resource], show_hidden: bool) -> ConditionCounts {
    let mut counts = ConditionCounts::default();
    for r in resources.iter().filter(|r| show_hidden || !r.hidden) {
        match r.condition() {
            Condition::Healthy => counts.healthy += 1,
            Condition::Pending => counts.pending += 1,
            Condition::Degraded => counts.degraded += 1,
            Condition::Failed => counts.failed += 1,
            Condition::Idle => counts.idle += 1,
        }
    }
    counts
}

/// Sums CPU percent and memory bytes across all running containers over up to the last two minutes,
/// aligning histories at the most recent sample.
pub fn aggregate_stats(stats: &HashMap<String, VecDeque<StatsSample>>) -> AggregateStats {
    let Some(longest) = stats.values().filter(|h| !h.is_empty()).max_by_key(|h| h.len()) else {
        return AggregateStats::default();
    };
    let len = longest.len().min(Docker::MAX_SAMPLES);
    let tz = jiff::tz::TimeZone::system();
    let mut labels = Vec::with_capacity(len);
    let mut cpu = Vec::with_capacity(len);
    let mut memory = Vec::with_capacity(len);
    let mut latest_cpu = 0.0;
    let mut latest_memory = 0_u64;

    for i in 0..len {
        let back = len - 1 - i;
        let ts = longest[longest.len() - 1 - back].at;
        labels.push(ts.to_zoned(tz.clone()).strftime("%H:%M:%S").to_string());
        let mut cpu_sum = 0.0_f64;
        let mut mem_sum = 0_u64;
        for history in stats.values() {
            if let Some(sample) = history.len().checked_sub(1 + back).and_then(|idx| history.get(idx)) {
                cpu_sum += sample.cpu_percent.max(0.0);
                mem_sum = mem_sum.saturating_add(sample.memory);
            }
        }
        cpu.push(cpu_sum as f32);
        memory.push(mem_sum as f32);
        if back == 0 {
            latest_cpu = cpu_sum;
            latest_memory = mem_sum;
        }
    }

    AggregateStats { labels, cpu, memory, latest_cpu, latest_memory }
}

/// Top running containers by current CPU usage, breaking ties with memory and name.
pub fn busiest_containers(docker: &Docker, limit: usize) -> Vec<BusyContainer> {
    let mut list: Vec<BusyContainer> = docker
        .containers
        .iter()
        .filter(|c| c.state == ContainerState::Running)
        .map(|c| {
            let latest = docker.latest_stats(&c.id);
            let history = docker.stats.get(&c.id).map(|h| h.iter().map(|s| s.cpu_percent).collect()).unwrap_or_default();
            BusyContainer {
                id: c.id.clone(),
                name: c.name.clone(),
                tone: theme::container_tone(c),
                cpu_percent: latest.map_or(0.0, |s| s.cpu_percent),
                memory: latest.map_or(0, |s| s.memory),
                cpu_history: history,
            }
        })
        .collect();
    list.sort_by(|a, b| {
        b.cpu_percent.total_cmp(&a.cpu_percent).then_with(|| b.memory.cmp(&a.memory)).then_with(|| natural_cmp(&a.name, &b.name))
    });
    list.truncate(limit);
    list
}

/// Turns a Docker engine event into a status tone and plain-English phrase.
pub fn describe_event(event: &EngineEvent) -> (Tone, String) {
    let name = if event.actor_name.is_empty() { innovate_core::docker::short_id(&event.actor) } else { &event.actor_name };
    let action = event.action.as_str();
    match (event.kind.as_str(), action) {
        ("container", "start") => (Tone::Good, format!("Started container {name}")),
        ("container", "stop") => (Tone::Idle, format!("Stopped container {name}")),
        ("container", "restart") => (Tone::Busy, format!("Restarted container {name}")),
        ("container", "die") => (Tone::Warn, format!("Container {name} exited")),
        ("container", "kill") => (Tone::Warn, format!("Killed container {name}")),
        ("container", "oom") => (Tone::Bad, format!("Container {name} ran out of memory")),
        ("container", "pause") => (Tone::Warn, format!("Paused container {name}")),
        ("container", "unpause") => (Tone::Good, format!("Resumed container {name}")),
        ("container", "create") => (Tone::Idle, format!("Created container {name}")),
        ("container", "destroy") => (Tone::Idle, format!("Removed container {name}")),
        ("container", a) if a.starts_with("health_status:") => {
            let status = a.trim_start_matches("health_status:").trim();
            let tone = match status {
                "healthy" => Tone::Good,
                "unhealthy" => Tone::Bad,
                _ => Tone::Busy,
            };
            (tone, format!("Container {name} became {status}"))
        }
        ("image", "pull") => (Tone::Good, format!("Pulled image {name}")),
        ("image", "delete") => (Tone::Idle, format!("Removed image {name}")),
        ("image", "tag") => (Tone::Idle, format!("Tagged image {name}")),
        ("image", "untag") => (Tone::Idle, format!("Untagged image {name}")),
        ("network", "create") => (Tone::Idle, format!("Created network {name}")),
        ("network", "destroy") => (Tone::Idle, format!("Removed network {name}")),
        ("network", "connect") => (Tone::Idle, format!("Connected a container to network {name}")),
        ("network", "disconnect") => (Tone::Idle, format!("Disconnected a container from network {name}")),
        ("volume", "create") => (Tone::Idle, format!("Created volume {name}")),
        ("volume", "destroy") => (Tone::Idle, format!("Removed volume {name}")),
        (kind, _) => {
            let verb = capitalise(action);
            if kind.is_empty() { (Tone::Idle, format!("{verb} {name}")) } else { (Tone::Idle, format!("{verb} {kind} {name}")) }
        }
    }
}

fn capitalise(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

// View

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let room = ui.room(app, false);
    let refresh = widgets::icon_button(k, &icons::RESTART, "Refresh Docker and Aspire", |s: &mut App| {
        s.send(DockerCommand::Refresh);
        s.send(AspireCommand::Refresh);
    });

    if is_first_run(app) {
        return PageView::new(Route::Overview.title(), first_run_view(app, k, room)).action(refresh);
    }

    let pad = if room < 720.0 { 16.0 } else { 20.0 };
    let mut sections = col().w_full().max_w(1140.0).padding(pad).gap(16.0);

    sections = sections.child(attention_band(app, k));
    sections = sections.child(apphost_section(app, k, room));
    sections = sections.child(docker_section(app, k, room));
    sections = sections.child(activity_section(app, k));

    let subtitle = overview_subtitle(app);
    let mut view = PageView::new(Route::Overview.title(), widgets::scroll(k, "overview-scroll", sections)).action(refresh);
    if !subtitle.is_empty() {
        view = view.subtitle(subtitle);
    }
    view
}

fn overview_subtitle(app: &App) -> String {
    let mut parts = Vec::new();
    if let Some(host) = app.aspire.selected_host() {
        parts.push(host.name().to_owned());
    }
    if let Some(info) = app.docker.engine.info() {
        parts.push(format!("Docker {}", info.version));
    }
    parts.join(" · ")
}

// First run

fn first_run_view(app: &App, k: &Kit, room: f32) -> El {
    let docker_hint = match &app.docker.engine {
        EngineStatus::Unavailable { hint, .. } if !hint.is_empty() => hint.clone(),
        _ => "Start Docker Desktop or your local Docker daemon so Innovate can show containers, images and volumes.".to_owned(),
    };
    let (aspire_tone, aspire_status, aspire_body, aspire_action) = match &app.aspire.tools {
        ToolStatus::Ready { cli_version, sdk_version } => (
            Tone::Good,
            format!("Aspire {cli_version}"),
            format!(".NET SDK {sdk_version} is ready. Open an existing AppHost or create a new one."),
            widgets::primary(k, "Open AppHosts", &icons::PROJECTS, |s: &mut App| s.navigate(Route::Projects)),
        ),
        ToolStatus::Missing { missing, help } => (
            Tone::Idle,
            "Not installed".to_owned(),
            format!("Missing {missing}. {help}"),
            widgets::secondary(k, "Check again", &icons::RESTART, |s: &mut App| s.send(AspireCommand::Refresh)),
        ),
        ToolStatus::Checking => (
            Tone::Busy,
            "Checking…".to_owned(),
            "Looking for the .NET 11 SDK and Aspire CLI.".to_owned(),
            widgets::secondary(k, "Check again", &icons::RESTART, |s: &mut App| s.send(AspireCommand::Refresh)),
        ),
    };

    let docker_card = setup_card(
        k,
        "Docker Engine",
        &icons::CONTAINERS,
        Tone::Idle,
        "Not running",
        &docker_hint,
        widgets::secondary(k, "Check again", &icons::RESTART, |s: &mut App| s.send(DockerCommand::Refresh)),
    );
    let aspire_card = setup_card(k, "Aspire and .NET 11", &icons::PROJECTS, aspire_tone, &aspire_status, &aspire_body, aspire_action);

    let cards = if room >= 680.0 {
        row().w_full().gap(14.0).items_stretch().child(docker_card.grow(1.0).min_w(0.0)).child(aspire_card.grow(1.0).min_w(0.0))
    } else {
        col().w_full().gap(12.0).child(docker_card).child(aspire_card)
    };

    let header = col().w_full().gap(6.0).child(text("Welcome to Innovate").font(k.ty.body_medium).color(k.c.text_base)).child(
        text("Neither Docker nor an Aspire AppHost is connected yet. Start either one to manage your services from here.")
            .font(k.ty.ui)
            .color(k.c.text_muted)
            .wrap(),
    );

    let footer = row()
        .w_full()
        .gap(16.0)
        .center_y()
        .child(
            Link::new("Open settings and run checks")
                .variant(LinkVariant::Accent)
                .trailing_icon(&icons::ARROW_RIGHT)
                .on_press(|s: &mut App| s.navigate(Route::Settings))
                .build(k),
        )
        .child(Link::new("Browse AppHosts").variant(LinkVariant::Muted).on_press(|s: &mut App| s.navigate(Route::Projects)).build(k));

    let inner = col().w_full().max_w(780.0).padding(28.0).gap(20.0).child(header).child(cards).child(footer);
    widgets::scroll(k, "overview-first-run", col().w_full().items_center().child(inner))
}

fn setup_card(k: &Kit, title: &str, glyph: &'static rune::Icon, tone: Tone, status: &str, body: &str, action: El) -> El {
    let head = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(row().size(32.0, 32.0).radius(8.0).center().fill(k.c.layer_02).child(icon(glyph, 16.0).color(k.c.icon_muted)))
        .child(text(title.to_owned()).font(k.ty.ui_medium).color(k.c.text_base).grow(1.0).min_w(0.0).truncate())
        .child(widgets::status(k, tone, status));

    widgets::card(k)
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .child(head)
        .child(text(body.to_owned()).font(k.ty.text_small).color(k.c.text_muted).wrap().grow(1.0))
        .child(row().w_full().pt(4.0).child(action))
}

// Problems first

fn attention_band(app: &App, k: &Kit) -> El {
    let problems = &app.pages.overview.problems;
    if problems.is_empty() {
        let summary = healthy_summary(app);
        return row()
            .key("attention-clear")
            .w_full()
            .px(14.0)
            .py(10.0)
            .gap(10.0)
            .center_y()
            .radius(k.radius.lg)
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_weak)
            .child(widgets::dot(k, Tone::Good))
            .child(text("Everything looks healthy").font(k.ty.text_small_medium).color(k.c.text_base))
            .child(text(summary).font(k.ty.text_small).color(k.c.text_muted).truncate().grow(1.0).min_w(0.0));
    }

    const MAX_SHOWN: usize = 8;
    let shown = problems.len().min(MAX_SHOWN);
    let head = row()
        .w_full()
        .px(14.0)
        .py(10.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
        .child(icon(&icons::ALERT, 15.0).color(k.c.danger.icon))
        .child(text("Needs attention").font(k.ty.ui_medium).color(k.c.text_base))
        .child(widgets::count_pill(k, problems.len(), Tone::Bad));

    let mut list = col().w_full();
    for (i, problem) in problems.iter().take(shown).enumerate() {
        let mut item = problem_row(problem, app.now, k);
        if i + 1 < shown || problems.len() > shown {
            item = item.border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak);
        }
        list = list.child(item.key(format!("problem-{i}")));
    }
    if problems.len() > shown {
        let more = problems.len() - shown;
        list = list.child(
            row()
                .w_full()
                .px(14.0)
                .py(8.0)
                .child(widgets::muted(k, format!("{more} more issues — check Resources, Containers or Structured logs."))),
        );
    }

    col()
        .key("attention-problems")
        .w_full()
        .radius(k.radius.lg)
        .clip_rounded(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.danger.border)
        .child(head)
        .child(list)
}

fn healthy_summary(app: &App) -> String {
    let mut parts = Vec::new();
    let resources = app.pages.overview.conditions.total();
    if resources > 0 {
        parts.push(format::count(resources, "resource"));
    }
    let running = app.docker.running();
    if running > 0 {
        parts.push(format!("{} running {}", running, if running == 1 { "container" } else { "containers" }));
    }
    if parts.is_empty() {
        "No failing resources, unhealthy containers or recent errors.".to_owned()
    } else {
        format!("No issues across {}.", parts.join(" and "))
    }
}

fn problem_row(problem: &Problem, now: Timestamp, k: &Kit) -> El {
    let target = problem.target.clone();
    let mut line = row()
        .w_full()
        .px(14.0)
        .py(9.0)
        .gap(10.0)
        .center_y()
        .hover_fill(k.c.hover)
        .cursor(rune::Cursor::Pointer)
        .role("button")
        .label(format!("{} {}: {}", problem.kind, problem.title, problem.detail))
        .on_press(move |s: &mut App| open_problem(s, &target))
        .child(widgets::dot(k, problem.tone))
        .child(row().w(68.0).child(widgets::badge(k, problem.kind)))
        .child(text(problem.title.clone()).font(k.ty.text_small_medium).color(k.c.text_base).truncate().shrink())
        .child(text(problem.detail.clone()).font(k.ty.text_small).color(k.c.text_muted).truncate().grow(1.0).min_w(0.0));

    if problem.count > 1 {
        line = line.child(widgets::badge(k, format!("×{}", problem.count)));
    }
    if let Some(at) = problem.at {
        line = line.child(text(format::ago(at, now)).font(k.ty.small).color(k.c.text_muted));
    }
    line.child(icon(&icons::CHEVRON_RIGHT, 14.0).color(k.c.icon_faint))
}

fn open_problem(app: &mut App, target: &ProblemTarget) {
    match target {
        ProblemTarget::AppHost(path) => jump::app_host(app, path),
        ProblemTarget::Resource(name) => resources::show(app, name),
        ProblemTarget::Container(id) => containers::show(app, id, containers::Tab::Details),
        ProblemTarget::Logs(resource) => logs::show_for_resource(app, resource),
    }
}

// Selected AppHost

fn apphost_section(app: &App, k: &Kit, room: f32) -> El {
    let Some(host) = app.aspire.selected_host() else {
        return empty_apphost_card(app, k);
    };
    let path = host.path.clone();
    let name = host.name().to_owned();
    let busy = app.busy(&host.path);

    let mut meta = Vec::new();
    if let Some(sdk) = &host.sdk_version {
        meta.push(format!("Aspire {sdk}"));
    }
    if let Some(pid) = host.pid {
        meta.push(format!("PID {pid}"));
    }

    let mut title_row = row()
        .gap(8.0)
        .center_y()
        .min_w(0.0)
        .grow(1.0)
        .child(widgets::aspire_badge(k))
        .child(text(name).font(k.ty.body_medium).color(k.c.text_base).truncate())
        .child(match busy {
            Some(op) => widgets::busy(k, op.op.title.clone()),
            None => widgets::status(k, host.state.into(), apphost_state_label(host.state)),
        });
    if !meta.is_empty() && room >= 640.0 {
        title_row = title_row.child(text(meta.join(" · ")).font(k.ty.small).color(k.c.text_muted).truncate());
    }

    let mut actions = row().gap(6.0).center_y();
    if let Some(url) = host.dashboard_url.clone().filter(|_| host.state == AppHostState::Running) {
        actions = actions.child(
            Button::new("Dashboard")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .trailing_with(|c| icon(&icons::EXTERNAL, 13.0).color(c))
                .on_press(move |s: &mut App, tx: &mut Tx| s.open_url(&url, tx))
                .build(k)
                .key("apphost-dashboard"),
        );
    }
    if busy.is_none() {
        match host.state {
            AppHostState::Running => {
                let stop_path = path.clone();
                let restart_path = path.clone();
                actions = actions
                    .child(widgets::icon_button(k, &icons::RESTART, "Restart AppHost", move |s: &mut App| {
                        s.restart_app_host(&restart_path);
                    }))
                    .child(
                        Button::new("Stop")
                            .variant(ButtonVariant::Neutral)
                            .control_size(ControlSize::Small)
                            .leading_with(|c| icon(&icons::STOP, 12.0).color(c))
                            .on_press(move |s: &mut App| s.stop_app_host(&stop_path))
                            .build(k)
                            .key("apphost-stop"),
                    );
            }
            AppHostState::Stopped | AppHostState::Failed => {
                let start_path = path.clone();
                actions = actions.child(
                    Button::new("Start")
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Small)
                        .leading_with(|c| icon(&icons::PLAY, 12.0).color(c))
                        .on_press(move |s: &mut App| s.start_app_host(&start_path))
                        .build(k)
                        .key("apphost-start"),
                );
            }
            AppHostState::Starting | AppHostState::Stopping => {}
        }
    }

    let header = row().w_full().gap(10.0).center_y().child(title_row).child(actions);
    let mut card = widgets::card(k).key("overview-apphost").w_full().padding(16.0).gap(12.0).child(header);

    let counts = app.pages.overview.conditions;
    if counts.total() > 0 {
        card = card.child(condition_bar(counts, k)).child(condition_legend(counts, app, k));
    } else if let Some(error) = &host.error {
        card = card.child(
            row()
                .w_full()
                .px(10.0)
                .py(8.0)
                .radius(k.radius.md)
                .fill(k.c.danger.bg)
                .child(text(error.clone()).font(k.ty.mono).color(k.c.danger.fg).wrap_anywhere()),
        );
    } else {
        card = card.child(widgets::muted(
            k,
            match host.state {
                AppHostState::Stopped => "Start this AppHost to inspect its resources, logs, traces and metrics.",
                AppHostState::Starting => "Waiting for resources to come online…",
                AppHostState::Stopping => "Stopping resources…",
                _ => "No resources reported yet.",
            },
        ));
    }

    card
}

fn empty_apphost_card(app: &App, k: &Kit) -> El {
    let (detail, button) = match &app.aspire.tools {
        ToolStatus::Missing { missing, help } => (
            format!("Missing {missing}. {help}"),
            widgets::secondary(k, "Check Aspire", &icons::RESTART, |s: &mut App| s.send(AspireCommand::Refresh)),
        ),
        _ => (
            "Choose an Aspire AppHost to watch its resources and telemetry here.".to_owned(),
            widgets::secondary(k, "Open AppHosts", &icons::PROJECTS, |s: &mut App| s.navigate(Route::Projects)),
        ),
    };
    widgets::card(k).key("overview-apphost-empty").w_full().padding(16.0).gap(8.0).child(
        row()
            .w_full()
            .gap(12.0)
            .center_y()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(3.0)
                    .child(text("No AppHost selected").font(k.ty.ui_medium).color(k.c.text_base))
                    .child(text(detail).font(k.ty.text_small).color(k.c.text_muted).wrap()),
            )
            .child(button),
    )
}

fn apphost_state_label(state: AppHostState) -> &'static str {
    match state {
        AppHostState::Running => "Running",
        AppHostState::Starting => "Starting",
        AppHostState::Stopping => "Stopping",
        AppHostState::Failed => "Failed",
        AppHostState::Stopped => "Stopped",
    }
}

fn condition_bar(counts: ConditionCounts, k: &Kit) -> El {
    let segments = [
        (counts.healthy, Tone::Good),
        (counts.pending, Tone::Busy),
        (counts.degraded, Tone::Warn),
        (counts.failed, Tone::Bad),
        (counts.idle, Tone::Idle),
    ];
    segments
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .fold(row().w_full().h(6.0).gap(2.0).radius(3.0).clip_rounded(3.0).fill(k.c.layer_03), |bar, (n, tone)| {
            bar.child(el().grow(n as f32).h_full().fill(tone.colour(k)))
        })
        .a11y_hidden()
}

fn condition_legend(counts: ConditionCounts, app: &App, k: &Kit) -> El {
    let items = [
        (counts.healthy, Tone::Good, "healthy"),
        (counts.pending, Tone::Busy, "starting"),
        (counts.degraded, Tone::Warn, "degraded"),
        (counts.failed, Tone::Bad, "failed"),
        (counts.idle, Tone::Idle, "idle"),
    ];
    let left = items.into_iter().filter(|(n, _, _)| *n > 0).fold(row().gap(14.0).center_y().flex_wrap(), |r, (n, tone, label)| {
        r.child(
            row()
                .gap(6.0)
                .center_y()
                .child(widgets::dot(k, tone))
                .child(text(format!("{n} {label}")).font(k.ty.text_small).color(k.c.text_base)),
        )
    });

    let mut links = row().gap(12.0).center_y();
    links = links.child(
        Link::new(format!("{} resources", counts.total()))
            .variant(LinkVariant::Muted)
            .trailing_icon(&icons::ARROW_RIGHT)
            .on_press(|s: &mut App| s.navigate(Route::Resources))
            .build(k),
    );
    if app.aspire.errors() > 0 {
        links = links.child(
            Link::new(format::count(app.aspire.errors(), "error log"))
                .variant(LinkVariant::Danger)
                .on_press(|s: &mut App| s.navigate(Route::Logs))
                .build(k),
        );
    }

    row().w_full().gap(12.0).center_y().child(left.grow(1.0).min_w(0.0)).child(links)
}

// Docker section

fn docker_section(app: &App, k: &Kit, room: f32) -> El {
    match &app.docker.engine {
        EngineStatus::Unavailable { error, hint } => {
            let retry = widgets::secondary(k, "Try again", &icons::RESTART, |s: &mut App| s.send(DockerCommand::Refresh));
            return widgets::card(k).key("overview-docker-unavailable").w_full().padding(16.0).gap(8.0).child(
                row()
                    .w_full()
                    .gap(12.0)
                    .center_y()
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(4.0)
                            .child(widgets::status(k, Tone::Bad, "Docker isn't available"))
                            .child(text(hint.clone()).font(k.ty.text_small).color(k.c.text_muted).wrap())
                            .child(text(error.clone()).font(k.ty.small).color(k.c.text_faint).wrap()),
                    )
                    .child(retry),
            );
        }
        EngineStatus::Connecting if !app.docker.loaded => {
            return widgets::card(k).key("overview-docker-loading").w_full().padding(16.0).child(widgets::busy(k, "Connecting to Docker…"));
        }
        _ => {}
    }

    let compute = docker_compute_card(app, k, room);
    let busiest = busiest_card(app, k);
    let disk = disk_card(app, k);

    let lower = if room >= 760.0 {
        row().w_full().gap(14.0).items_stretch().child(busiest.grow(1.0).min_w(0.0)).child(disk.grow(1.0).min_w(0.0))
    } else {
        col().w_full().gap(14.0).child(busiest).child(disk)
    };

    col().key("overview-docker").w_full().gap(14.0).child(compute).child(lower)
}

fn docker_compute_card(app: &App, k: &Kit, room: f32) -> El {
    let running = app.docker.running();
    let total = app.docker.containers.len();
    let host_meta = app
        .docker
        .engine
        .info()
        .map(|info| format!("{} · {} CPUs · {}", info.version, info.cpus, format::bytes(info.memory)))
        .unwrap_or_default();

    let head = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(
            row()
                .gap(10.0)
                .center_y()
                .grow(1.0)
                .min_w(0.0)
                .child(text("Docker").font(k.ty.body_medium).color(k.c.text_base))
                .child(text(host_meta).font(k.ty.small).color(k.c.text_muted).truncate()),
        )
        .child(
            Link::new(format!("{running} running of {total}"))
                .variant(LinkVariant::Muted)
                .trailing_icon(&icons::ARROW_RIGHT)
                .on_press(|s: &mut App| s.navigate(Route::Containers))
                .build(k),
        );

    let stats = &app.pages.overview.stats;
    let body = if stats.cpu.len() < 2 {
        let message = if running == 0 {
            "No containers are running. CPU and memory history appear here when containers run."
        } else {
            "Sampling CPU and memory across running containers…"
        };
        row().w_full().py(14.0).child(widgets::muted(k, message))
    } else {
        let page = &app.pages.overview;
        let cpu_limit = app.docker.engine.info().map(|i| format!("of {}%", i.cpus * 100)).unwrap_or_default();
        let mem_limit = app.docker.engine.info().map(|i| format!("of {}", format::bytes(i.memory))).unwrap_or_default();

        let cpu_chart = LineChart::new("overview-cpu")
            .label("Total CPU over the last two minutes")
            .labels(stats.labels.clone())
            .series_colored("CPU", stats.cpu.clone(), theme::tokens(k).docker)
            .height(92.0)
            .max_x_labels(4)
            .format(|v| format::percent_axis(f64::from(v)))
            .hovered(page.cpu_hover)
            .on_hover(|s: &mut App, i| s.pages.overview.cpu_hover = i)
            .build(k);

        let mem_chart = LineChart::new("overview-memory")
            .label("Total memory over the last two minutes")
            .labels(stats.labels.clone())
            .series_colored("Memory", stats.memory.clone(), theme::tokens(k).series[1])
            .height(92.0)
            .max_x_labels(4)
            .format(|v| format::bytes(v.max(0.0) as u64))
            .hovered(page.memory_hover)
            .on_hover(|s: &mut App, i| s.pages.overview.memory_hover = i)
            .build(k);

        let cpu_panel = chart_panel(k, "CPU", format::percent(stats.latest_cpu), cpu_limit, cpu_chart);
        let mem_panel = chart_panel(k, "Memory", format::bytes(stats.latest_memory), mem_limit, mem_chart);

        if room >= 680.0 {
            row().w_full().gap(20.0).child(cpu_panel.grow(1.0).min_w(0.0)).child(mem_panel.grow(1.0).min_w(0.0))
        } else {
            col().w_full().gap(16.0).child(cpu_panel).child(mem_panel)
        }
    };

    widgets::card(k).w_full().padding(16.0).gap(14.0).child(head).child(body)
}

fn chart_panel(k: &Kit, title: &str, value: String, cap: String, chart: El) -> El {
    let mut readout = row().gap(6.0).center_y().child(text(value).font(k.ty.mono).color(k.c.text_base));
    if !cap.is_empty() {
        readout = readout.child(text(cap).font(k.ty.small).color(k.c.text_muted));
    }
    let head = row().w_full().gap(8.0).center_y().child(widgets::heading(k, title)).child(el().grow(1.0)).child(readout);
    col().w_full().gap(6.0).child(head).child(chart)
}

fn busiest_card(app: &App, k: &Kit) -> El {
    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(widgets::heading(k, "Busiest containers"))
        .child(el().grow(1.0))
        .child(Link::new("All containers").variant(LinkVariant::Muted).on_press(|s: &mut App| s.navigate(Route::Containers)).build(k));

    let busiest = &app.pages.overview.busiest;
    let body = if busiest.is_empty() {
        widgets::muted(k, "No running containers.")
    } else {
        let max_cpu = busiest.iter().map(|c| c.cpu_percent).fold(1.0_f64, f64::max);
        busiest.iter().enumerate().fold(col().w_full().gap(2.0), |list, (i, item)| {
            let id = item.id.clone();
            let spark = widgets::sparkline(&item.cpu_history, max_cpu, theme::tokens(k).docker).size(42.0, 14.0);
            let row_el = row()
                .key(format!("busy-{i}"))
                .w_full()
                .h(32.0)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .radius(k.radius.md)
                .hover_fill(k.c.hover)
                .cursor(rune::Cursor::Pointer)
                .role("button")
                .label(format!("{} CPU {} memory {}", item.name, format::percent(item.cpu_percent), format::bytes(item.memory)))
                .on_press(move |s: &mut App| containers::show(s, &id, containers::Tab::Stats))
                .child(widgets::dot(k, item.tone))
                .child(text(item.name.clone()).font(k.ty.text_small_medium).color(k.c.text_base).truncate().grow(1.0).min_w(0.0))
                .child(spark)
                .child(row().w(48.0).justify_end().child(text(format::percent(item.cpu_percent)).font(k.ty.mono).color(k.c.text_base)))
                .child(row().w(66.0).justify_end().child(text(format::bytes(item.memory)).font(k.ty.mono).color(k.c.text_muted)));
            list.child(row_el)
        })
    };

    widgets::card(k).w_full().padding(16.0).gap(10.0).child(head).child(body)
}

fn disk_card(app: &App, k: &Kit) -> El {
    let measure = widgets::icon_button(k, &icons::RESTART, "Measure disk usage", |s: &mut App| s.send(DockerCommand::MeasureDisk));
    let Some(disk) = app.docker.disk else {
        let btn = widgets::secondary(k, "Measure disk", &icons::DISK, |s: &mut App| s.send(DockerCommand::MeasureDisk));
        return widgets::card(k)
            .w_full()
            .padding(16.0)
            .gap(10.0)
            .child(widgets::heading(k, "Disk usage"))
            .child(widgets::muted(k, "Disk usage hasn't been measured yet."))
            .child(row().pt(4.0).child(btn));
    };

    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(widgets::heading(k, "Disk usage"))
        .child(el().grow(1.0))
        .child(text(format::bytes(disk.total())).font(k.ty.mono).color(k.c.text_base))
        .child(measure);

    let reclaimable = disk.reclaimable();
    let sub = if reclaimable > 0 {
        format!("{} reclaimable across unused objects", format::bytes(reclaimable))
    } else {
        "Nothing reclaimable right now".to_owned()
    };

    let kinds = disk_kinds(disk, k);
    let total = disk.total();
    let bar = if total == 0 {
        row().w_full().h(8.0).radius(4.0).fill(k.c.layer_03).a11y_hidden()
    } else {
        kinds
            .iter()
            .filter(|(_, u, _, _)| u.size > 0)
            .fold(row().w_full().h(8.0).gap(2.0).radius(4.0).clip_rounded(4.0).fill(k.c.layer_03), |b, (_, u, colour, _)| {
                b.child(el().grow(u.size as f32).h_full().fill(*colour))
            })
            .a11y_hidden()
    };

    let pruning_cache = app.busy(PRUNE_BUILD_CACHE_KEY).is_some();
    let rows = kinds.into_iter().fold(col().w_full().gap(2.0), |list, (name, usage, colour, route)| {
        let prune = (route.is_none() && (usage.reclaimable > 0 || pruning_cache)).then_some(pruning_cache);
        list.child(disk_row(name, usage, colour, route, prune, k))
    });

    widgets::card(k)
        .w_full()
        .padding(16.0)
        .gap(10.0)
        .child(head)
        .child(bar)
        .child(text(sub).font(k.ty.small).color(k.c.text_muted))
        .child(rows)
}

fn disk_kinds(disk: DiskUsage, k: &Kit) -> [(&'static str, Usage, Color, Option<Route>); 4] {
    let series = theme::tokens(k).series;
    [
        ("Images", disk.images, series[0], Some(Route::Images)),
        ("Containers", disk.containers, series[1], Some(Route::Containers)),
        ("Volumes", disk.volumes, series[2], Some(Route::Volumes)),
        ("Build cache", disk.build_cache, series[4], None),
    ]
}

fn disk_row(name: &'static str, usage: Usage, colour: Color, route: Option<Route>, prune: Option<bool>, k: &Kit) -> El {
    let counts = if usage.active > 0 {
        format!("{} · {} active", format::thousands(usage.count), format::thousands(usage.active))
    } else {
        format::thousands(usage.count)
    };
    let reclaim = if usage.reclaimable > 0 { format!("{} freeable", format::bytes(usage.reclaimable)) } else { "—".to_owned() };

    let mut line = row()
        .key(name)
        .w_full()
        .min_h(30.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.md)
        .child(el().size(8.0, 8.0).radius(2.0).fill(colour).a11y_hidden())
        .child(text(name).font(k.ty.text_small_medium).color(k.c.text_base));

    if let Some(pruning) = prune {
        let reclaimable = usage.reclaimable;
        let btn = Button::new(if pruning { "Pruning…" } else { "Prune" })
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Small)
            .disabled(pruning)
            .leading_with(|c| icon(&icons::BROOM, 12.0).color(c))
            .on_press(move |s: &mut App| ask_prune_build_cache(s, reclaimable))
            .build(k)
            .key("disk-prune-build-cache");
        line = line
            .child(text(counts.clone()).font(k.ty.small).color(k.c.text_muted).truncate().shrink().min_w(0.0))
            .child(btn)
            .child(el().grow(1.0).min_w(0.0));
    } else {
        line = line.child(text(counts.clone()).font(k.ty.small).color(k.c.text_muted).truncate().grow(1.0).min_w(0.0));
    }

    line = line
        .child(row().w(68.0).justify_end().child(text(format::bytes(usage.size)).font(k.ty.mono).color(k.c.text_base)))
        .child(row().w(96.0).justify_end().child(text(reclaim).font(k.ty.small).color(k.c.text_muted)));

    if let Some(route) = route {
        line = line
            .hover_fill(k.c.hover)
            .cursor(rune::Cursor::Pointer)
            .role("button")
            .label(format!("{name}: {}, {}", format::bytes(usage.size), counts))
            .on_press(move |s: &mut App| s.navigate(route));
    }
    line
}

// Recent activity

fn activity_section(app: &App, k: &Kit) -> El {
    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(widgets::heading(k, "Recent activity"))
        .child(el().grow(1.0))
        .child(widgets::muted(k, "Docker engine"));

    let body = if app.docker.events.is_empty() {
        widgets::muted(k, "No recent engine activity.")
    } else {
        app.docker.events.iter().take(8).enumerate().fold(col().w_full().gap(1.0), |list, (i, event)| {
            let (tone, message) = describe_event(event);
            let age = format::ago(event.at, app.now);
            let nav = event_target(app, event);
            let mut line = row()
                .key(format!("event-{i}"))
                .w_full()
                .min_h(28.0)
                .px(8.0)
                .py(5.0)
                .gap(10.0)
                .center_y()
                .radius(k.radius.md)
                .child(widgets::dot(k, tone))
                .child(text(message.clone()).font(k.ty.text_small).color(k.c.text_base).truncate().grow(1.0).min_w(0.0))
                .child(text(age).font(k.ty.small).color(k.c.text_muted));
            if let Some(target) = nav {
                line = line
                    .hover_fill(k.c.hover)
                    .cursor(rune::Cursor::Pointer)
                    .role("button")
                    .label(message)
                    .on_press(move |s: &mut App| open_event(s, &target));
            }
            list.child(line)
        })
    };

    widgets::card(k).key("overview-activity").w_full().padding(16.0).gap(10.0).child(head).child(body)
}

#[derive(Clone)]
enum EventTarget {
    Container(String),
    Image(String),
    Volume(String),
    Network(String),
}

fn event_target(app: &App, event: &EngineEvent) -> Option<EventTarget> {
    match event.kind.as_str() {
        "container" => {
            let c = app.docker.containers.iter().find(|c| c.id == event.actor || c.name == event.actor_name)?;
            Some(EventTarget::Container(c.id.clone()))
        }
        "image" => {
            let img = app.docker.images.iter().find(|img| img.id == event.actor || img.tags.iter().any(|t| t == &event.actor_name))?;
            Some(EventTarget::Image(img.id.clone()))
        }
        "volume" => {
            let vol = app.docker.volumes.iter().find(|v| v.name == event.actor_name || v.name == event.actor)?;
            Some(EventTarget::Volume(vol.name.clone()))
        }
        "network" => {
            let net = app.docker.networks.iter().find(|n| n.id == event.actor || n.name == event.actor_name)?;
            Some(EventTarget::Network(net.id.clone()))
        }
        _ => None,
    }
}

fn open_event(app: &mut App, target: &EventTarget) {
    match target {
        EventTarget::Container(id) => containers::show(app, id, containers::Tab::Details),
        EventTarget::Image(id) => images::show(app, id),
        EventTarget::Volume(name) => volumes::show(app, name),
        EventTarget::Network(id) => networks::show(app, id),
    }
}

#[cfg(test)]
mod tests {
    use innovate_core::Event;

    use super::*;
    use crate::backend::Backend;
    use crate::demo;

    #[test]
    fn collects_demo_problems_in_priority_order_and_groups_repeat_error_logs() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Overview);
        let kinds: Vec<(&str, &str)> = app.pages.overview.problems.iter().map(|p| (p.kind, p.title.as_str())).collect();
        assert_eq!(
            kinds,
            [
                ("AppHost", "lab"),
                ("Resource", "basket-api"),
                ("Resource", "recommender"),
                ("Container", "blog-db-1"),
                ("Error log", "basket-api"),
            ]
        );
        let log_problem = app.pages.overview.problems.last().expect("error log problem");
        assert!(log_problem.count > 1, "repeated error logs collapse into one row");
    }

    #[test]
    fn healthy_machine_has_no_problems() {
        let mut app = demo::app(Backend::Null);
        app.aspire.app_hosts.retain(|h| h.state != AppHostState::Failed);
        app.aspire.resources.retain(|r| r.condition() != Condition::Failed);
        app.docker.containers.retain(|c| c.health != Some(Health::Unhealthy));
        app.aspire.logs.clear();
        app.changed();
        assert!(app.pages.overview.problems.is_empty());
    }

    #[test]
    fn exited_containers_and_old_errors_are_not_problems() {
        let mut app = demo::app(Backend::Null);
        for c in app.docker.containers.iter_mut().filter(|c| c.health == Some(Health::Unhealthy)) {
            c.state = ContainerState::Exited;
        }
        app.now += SignedDuration::from_hours(1);
        let kinds: Vec<&str> = collect_problems(&app).iter().map(|p| p.kind).collect();
        assert!(!kinds.contains(&"Container") && !kinds.contains(&"Error log"), "{kinds:?}");
    }

    #[test]
    fn first_run_is_detected_when_docker_and_aspire_are_absent() {
        let mut app = App::new(innovate_core::settings::Settings::default(), Backend::Null, demo::now());
        app.apply(Event::Engine(EngineStatus::Unavailable { error: "connection refused".into(), hint: "Start Docker".into() }));
        app.apply(Event::Tools(ToolStatus::Missing {
            missing: ".NET 11 SDK and Aspire CLI".into(),
            help: "Install .NET 11 and the Aspire CLI.".into(),
        }));
        assert!(is_first_run(&app));
    }

    #[test]
    fn aggregates_container_stats_aligned_at_latest_sample() {
        let mut stats = HashMap::new();
        let s = |sec: i64, cpu: f64, mem: u64| StatsSample {
            at: Timestamp::from_second(1_700_000_000 + sec).expect("ts"),
            cpu_percent: cpu,
            memory: mem,
            ..StatsSample::default()
        };
        stats.insert("a".into(), VecDeque::from([s(1, 10.0, 100), s(2, 20.0, 200), s(3, 30.0, 300)]));
        stats.insert("b".into(), VecDeque::from([s(2, 5.0, 50), s(3, 15.0, 150)]));
        let agg = aggregate_stats(&stats);
        assert_eq!(agg.cpu, [10.0, 25.0, 45.0]);
        assert_eq!(agg.memory, [100.0, 250.0, 450.0]);
        assert!((agg.latest_cpu - 45.0).abs() < 1e-6);
        assert_eq!(agg.latest_memory, 450);
    }

    #[test]
    fn busiest_containers_rank_by_cpu_then_memory() {
        let app = demo::app(Backend::Null);
        let top = busiest_containers(&app.docker, 3);
        assert_eq!(top.len(), 3);
        assert!(top.windows(2).all(|w| w[0].cpu_percent >= w[1].cpu_percent));
    }

    #[test]
    fn describes_docker_events_in_plain_words() {
        let ev = |kind: &str, action: &str, name: &str| {
            describe_event(&EngineEvent {
                at: demo::now(),
                kind: kind.into(),
                action: action.into(),
                actor: "0123456789abcdef".into(),
                actor_name: name.into(),
            })
        };
        assert_eq!(ev("container", "health_status: unhealthy", "blog-db-1"), (Tone::Bad, "Container blog-db-1 became unhealthy".into()));
        assert_eq!(ev("image", "pull", "redis:8.2"), (Tone::Good, "Pulled image redis:8.2".into()));
        assert_eq!(ev("container", "die", "eager_hopper"), (Tone::Warn, "Container eager_hopper exited".into()));
        assert_eq!(ev("network", "create", "shop"), (Tone::Idle, "Created network shop".into()));
    }

    #[test]
    fn pruning_build_cache_confirms_then_sends_prune_and_remeasures_disk() {
        use std::sync::mpsc::channel;

        let (tx, rx) = channel();
        let mut app = demo::app(Backend::Channel(tx));
        while rx.try_recv().is_ok() {}

        ask_prune_build_cache(&mut app, 6_120_000_000);
        assert!(rx.try_recv().is_err(), "confirmation must hold back the prune command");
        let confirm = app.confirm.take().expect("confirm dialog opened");
        assert_eq!(confirm.title, "Prune build cache?");
        assert_eq!(confirm.verb, "Prune build cache");

        (confirm.action)(&mut app, false);
        let op_id = match rx.try_recv() {
            Ok(innovate_core::Command::Docker(DockerCommand::PruneBuildCache { op })) => op.id,
            other => panic!("expected PruneBuildCache, got {other:?}"),
        };
        assert!(app.busy(PRUNE_BUILD_CACHE_KEY).is_some());

        app.apply(Event::OpFinished { op: op_id, result: Ok(Some("Freed 6.12 GB".into())) });
        assert!(app.busy(PRUNE_BUILD_CACHE_KEY).is_none());
        assert!(
            rx.try_iter().any(|c| matches!(c, innovate_core::Command::Docker(DockerCommand::MeasureDisk))),
            "disk usage must be measured again after pruning build cache"
        );
        assert_eq!(app.toasts.last().and_then(|t| t.notice.detail.as_deref()), Some("Freed 6.12 GB"));

        // Failed prune does not trigger MeasureDisk.
        app.settings.confirm_destructive = false;
        ask_prune_build_cache(&mut app, 1_000);
        let op_id = match rx.try_recv() {
            Ok(innovate_core::Command::Docker(DockerCommand::PruneBuildCache { op })) => op.id,
            other => panic!("expected PruneBuildCache, got {other:?}"),
        };
        app.apply(Event::OpFinished { op: op_id, result: Err("daemon busy".into()) });
        assert!(rx.try_iter().all(|c| !matches!(c, innovate_core::Command::Docker(DockerCommand::MeasureDisk))));
    }
}
