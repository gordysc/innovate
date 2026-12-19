//! Every container: a live table, and details of the selected one.

use std::borrow::Cow;
use std::cmp::Ordering;

use innovate_core::docker::{Container, ContainerState, Owner, PortMapping};
use innovate_core::{DockerCommand, LogSource, OpId, format};
use rune::{Align, El, PointerPress, TextEdit, Tx, col, row, text};
use rune_kit::{
    Cell, Kit, LineChart, LogView, MenuItem, SegmentedControl, SortDir, Table, TableColumn, TableState, context_menu, natural_cmp,
};

use crate::app::{App, Route, Watches};
use crate::icons;
use crate::theme;
use crate::ui::dialogs::Confirm;
use crate::ui::widgets::{self, Inspector};
use crate::ui::{PageView, Ui};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Running,
    Stopped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Details,
    Logs,
    Stats,
}

impl Tab {
    const ALL: [Tab; 3] = [Self::Details, Self::Logs, Self::Stats];
}

pub struct State {
    pub table: TableState,
    pub query: TextEdit,
    pub filter: Filter,
    pub tab: Tab,
    /// The container whose details show.
    pub open: Option<String>,
    pub follow: bool,
    /// The row menu's container, and where it was asked for.
    menu: Option<(String, PointerPress)>,
    /// Indexes into `docker.containers`, filtered and sorted.
    rows: Vec<usize>,
}

impl Default for State {
    fn default() -> Self {
        let mut table = TableState::new();
        table.set_sort("name", SortDir::Ascending);
        Self {
            table,
            query: TextEdit::new(""),
            filter: Filter::All,
            tab: Tab::Details,
            open: None,
            follow: true,
            menu: None,
            rows: Vec::new(),
        }
    }
}

pub fn sync(app: &mut App) {
    let page = &mut app.pages.containers;
    let docker = &app.docker;
    let query = page.query.text.trim().to_lowercase();
    page.rows = (0..docker.containers.len())
        .filter(|&i| {
            let c = &docker.containers[i];
            let shown = match page.filter {
                Filter::All => true,
                Filter::Running => c.state.is_active(),
                Filter::Stopped => !c.state.is_active(),
            };
            shown && (query.is_empty() || matches(c, &query))
        })
        .collect();
    if let Some((column, dir)) = page.table.sort() {
        page.rows.sort_by(|&a, &b| {
            let (a, b) = (&docker.containers[a], &docker.containers[b]);
            // Names break ties, so rows don't trade places as values change.
            dir.apply(compare(app_stats(docker, a), app_stats(docker, b), a, b, column)).then_with(|| natural_cmp(&a.name, &b.name))
        });
    }
    if page.open.as_ref().is_some_and(|id| docker.loaded && docker.container(id).is_none()) {
        page.open = None;
    }
}

fn matches(c: &Container, query: &str) -> bool {
    let owner = match &c.owner {
        Owner::None => "",
        Owner::Compose { project, .. } => project,
        Owner::Aspire { .. } => "aspire",
    };
    [&c.name, &c.image, &c.id, owner].iter().any(|field| field.to_lowercase().contains(query))
}

fn app_stats(docker: &crate::app::Docker, c: &Container) -> (f64, u64) {
    docker.latest_stats(&c.id).map_or((0.0, 0), |s| (s.cpu_percent, s.memory))
}

fn compare(a_stats: (f64, u64), b_stats: (f64, u64), a: &Container, b: &Container, column: &str) -> Ordering {
    match column {
        "state" => a.state.cmp(&b.state),
        "image" => natural_cmp(&a.image, &b.image),
        "cpu" => a_stats.0.total_cmp(&b_stats.0),
        "memory" => a_stats.1.cmp(&b_stats.1),
        // Newest first reads as "smallest age first".
        "age" => b.created.cmp(&a.created),
        _ => natural_cmp(&a.name, &b.name),
    }
}

pub fn watches(app: &App, want: &mut Watches) {
    want.stats = true;
    let Some(container) = app.pages.containers.open.as_ref().and_then(|id| app.docker.container(id)) else { return };
    want.container_details = Some((container.id.clone(), container.state));
    if app.pages.containers.tab == Tab::Logs {
        want.container_logs = Some(container.id.clone());
    }
}

/// Opens a container's details from anywhere in the app.
pub fn show(app: &mut App, id: &str, tab: Tab) {
    let page = &mut app.pages.containers;
    page.open = Some(id.to_owned());
    page.tab = tab;
    page.filter = Filter::All;
    page.query.replace_text_recorded("");
    page.table.select(id.to_owned());
    app.navigate(Route::Containers);
}

pub fn exec_output(_app: &mut App, _op: OpId, _text: &str, _stderr: bool) {}

pub fn finished(_app: &mut App, _op: OpId, _result: &Result<Option<String>, String>) -> bool {
    false
}

// Actions

/// What can be done to a container, given its state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
    Restart,
    Pause,
    Unpause,
    Remove,
}

impl Action {
    fn for_state(state: ContainerState) -> &'static [Action] {
        match state {
            ContainerState::Running | ContainerState::Restarting => &[Self::Stop, Self::Restart, Self::Pause, Self::Remove],
            ContainerState::Paused => &[Self::Unpause, Self::Stop, Self::Remove],
            ContainerState::Created | ContainerState::Exited => &[Self::Start, Self::Remove],
            ContainerState::Dead => &[Self::Remove],
            ContainerState::Removing => &[],
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Start => "Start",
            Self::Stop => "Stop",
            Self::Restart => "Restart",
            Self::Pause => "Pause",
            Self::Unpause => "Resume",
            Self::Remove => "Remove",
        }
    }

    fn icon(self) -> &'static rune::Icon {
        match self {
            Self::Start | Self::Unpause => &icons::PLAY,
            Self::Stop => &icons::STOP,
            Self::Restart => &icons::RESTART,
            Self::Pause => &icons::PAUSE,
            Self::Remove => &icons::TRASH,
        }
    }
}

pub fn act(app: &mut App, id: &str, action: Action) {
    let Some(container) = app.docker.container(id) else { return };
    let (name, id, active) = (container.name.clone(), id.to_owned(), container.state.is_active());
    if action == Action::Remove {
        let body = if active {
            "It's running, so it will be stopped first. Anything written inside the container is lost."
        } else {
            "Anything written inside the container is lost."
        };
        let confirm = Confirm::new(format!("Remove {name}?"), body, "Remove", move |s, volumes| {
            let id = id.clone();
            s.start(id.clone(), format!("Removing {name}"), |op| DockerCommand::RemoveContainer { op, id, force: active, volumes });
        });
        return app.ask(confirm.option("Also remove its anonymous volumes", false));
    }
    let verb = match action {
        Action::Start => "Starting",
        Action::Stop => "Stopping",
        Action::Restart => "Restarting",
        Action::Pause => "Pausing",
        Action::Unpause => "Resuming",
        Action::Remove => "Removing",
    };
    app.start(id.clone(), format!("{verb} {name}"), |op| match action {
        Action::Start => DockerCommand::Start { op, id },
        Action::Stop => DockerCommand::Stop { op, id },
        Action::Restart => DockerCommand::Restart { op, id },
        Action::Pause => DockerCommand::Pause { op, id },
        Action::Unpause => DockerCommand::Unpause { op, id },
        Action::Remove => DockerCommand::RemoveContainer { op, id, force: active, volumes: false },
    });
}

// View

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let page = &app.pages.containers;
    let running = app.docker.running();
    let filters =
        row().gap(8.0).center_y().child(widgets::search(k, &page.query, "Filter containers", |s| &mut s.pages.containers.query)).child(
            SegmentedControl::new(&["All", "Running", "Stopped"], Some(page.filter as usize))
                .label("Show")
                .on_pick(|s: &mut App, i, _| {
                    s.pages.containers.filter = [Filter::All, Filter::Running, Filter::Stopped][i];
                    s.changed();
                })
                .build(k),
        );
    let body = widgets::docker_gate(app, k).unwrap_or_else(|| {
        if app.docker.containers.is_empty() {
            widgets::empty(
                k,
                &icons::CONTAINERS,
                "No containers yet",
                "Containers show here as soon as they're created, by Innovate or anything else.",
                None,
            )
        } else if page.rows.is_empty() {
            widgets::empty(k, &icons::SEARCH, "Nothing matches", "Try another name, image or ID.", None)
        } else {
            table(app, ui)
        }
    });
    PageView::new(Route::Containers.title(), body)
        .subtitle(format!("{running} running of {}", app.docker.containers.len()))
        .filters(filters)
        .inspector(inspector(app, k))
}

fn table(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let cells = k.clone();
    // The details repeat what a narrow table leaves out.
    let room = ui.room(app, app.pages.containers.open.is_some());
    let table = Table::new(
        |s: &App| &s.pages.containers.table,
        |s: &mut App| &mut s.pages.containers.table,
        |s: &App| s.pages.containers.rows.len(),
        |s: &App, i| Cow::Borrowed(at(s, i).map_or("", |c| c.id.as_str())),
    )
    .name("Containers")
    .column(TableColumn::new("name", "Name").flex(2.0).min(150.0).sortable())
    .column(TableColumn::new("state", "Status").width(126.0).min(90.0).sortable());
    let table = if room >= 560.0 { table.column(TableColumn::new("image", "Image").flex(1.6).min(120.0).sortable()) } else { table };
    let table = if room >= 900.0 { table.column(TableColumn::new("ports", "Ports").flex(1.0).min(90.0)) } else { table };
    let table = table
        .column(TableColumn::new("cpu", "CPU").width(118.0).min(64.0).align(Align::End).sortable())
        .column(TableColumn::new("memory", "Memory").width(82.0).min(64.0).align(Align::End).sortable());
    let table = if room >= 740.0 {
        table.column(TableColumn::new("age", "Created").width(84.0).min(64.0).align(Align::End).sortable())
    } else {
        table
    };
    let table = table
        .cell(move |s: &App, i, column| at(s, i).map_or_else(|| Cell::text(""), |c| cell(s, c, column, &cells)))
        .row(|s: &App, i, el| {
            let Some(id) = at(s, i).map(|c| c.id.clone()) else { return el };
            el.on_secondary_press(move |s: &mut App, press, _| {
                s.pages.containers.table.select(id.clone());
                s.pages.containers.menu = Some((id.clone(), press));
            })
        })
        .on_sort(|s: &mut App, _, _, _| s.changed())
        .on_select(|s: &mut App, id, _| {
            s.pages.containers.open = Some(id.to_owned());
            s.changed();
        })
        .build(app, k);
    row_menu(app, ui, table)
}

fn at(app: &App, row: usize) -> Option<&Container> {
    app.docker.containers.get(*app.pages.containers.rows.get(row)?)
}

fn cell(app: &App, c: &Container, column: &str, k: &Kit) -> Cell {
    let stats = app.docker.latest_stats(&c.id);
    match column {
        "name" => {
            let mut name = row()
                .gap(7.0)
                .center_y()
                .min_w(0.0)
                .child(text(c.name.clone()).font(k.ty.text_small_medium).color(k.c.text_base).truncate().shrink().min_w(0.0));
            match &c.owner {
                Owner::Aspire { .. } => name = name.child(widgets::aspire_badge(k)),
                Owner::Compose { project, .. } => name = name.child(widgets::badge(k, project.clone())),
                Owner::None => {}
            }
            Cell::el(name)
        }
        "state" => Cell::el(match app.busy(&c.id) {
            Some(op) => widgets::busy(k, op.op.title.split(' ').next().unwrap_or_default()),
            None => widgets::status(k, theme::container_tone(c), theme::container_label(c)),
        }),
        "image" => Cell::text(c.image.clone()).muted(),
        "ports" => Cell::text(ports(&c.ports)).mono().muted(),
        "cpu" => match (stats, app.docker.stats.get(&c.id)) {
            (Some(now), Some(history)) => {
                let values: Vec<f64> = history.iter().map(|s| s.cpu_percent).collect();
                Cell::el(
                    row().gap(8.0).center_y().child(widgets::sparkline(&values, 0.0, theme::tokens(k).docker).size(44.0, 16.0)).child(
                        row().w(50.0).justify_end().child(text(format::percent(now.cpu_percent)).font(k.ty.mono).color(k.c.text_base)),
                    ),
                )
            }
            _ => Cell::text("—").muted(),
        },
        "memory" => stats.map_or_else(|| Cell::text("—").muted(), |s| Cell::text(format::bytes(s.memory)).mono()),
        _ => Cell::text(c.created.map_or_else(String::new, |at| format::ago(at, app.now))).muted(),
    }
}

/// `8080→80, 5432`: published ports first, each once however many addresses it's bound to.
fn ports(ports: &[PortMapping]) -> String {
    let mut shown: Vec<String> = Vec::new();
    for port in ports.iter().filter(|p| p.host_port.is_some()).chain(ports.iter().filter(|p| p.host_port.is_none())) {
        let label = match port.host_port {
            Some(host) if host != port.container_port => format!("{host}→{}", port.container_port),
            _ => port.container_port.to_string(),
        };
        if !shown.contains(&label) {
            shown.push(label);
        }
    }
    shown.join(", ")
}

fn row_menu(app: &App, ui: &mut Ui, table: El) -> El {
    let target = app.pages.containers.menu.as_ref();
    let container = target.and_then(|(id, _)| app.docker.container(id));
    let mut menu =
        context_menu("container-menu", table, target.map(|(_, press)| *press)).on_close(|s: &mut App| s.pages.containers.menu = None);
    if let Some(c) = container {
        for &action in Action::for_state(c.state) {
            let id = c.id.clone();
            if action == Action::Remove {
                menu = menu.separator();
            }
            menu = menu.item(MenuItem::new(action.label()).icon(action.icon()).danger(action == Action::Remove).on_select(
                move |s: &mut App| {
                    s.pages.containers.menu = None;
                    act(s, &id, action);
                },
            ));
        }
        let id = c.id.clone();
        menu = menu.separator().item(MenuItem::new("Copy ID").icon(&icons::COPY).on_select_tx(move |s: &mut App, tx| {
            s.pages.containers.menu = None;
            s.copy(id.clone(), "container ID", tx);
        }));
    }
    menu.build(ui.k, &mut ui.layer)
}

// Inspector

fn inspector(app: &App, k: &Kit) -> Option<El> {
    let page = &app.pages.containers;
    let c = app.docker.container(page.open.as_deref()?)?;
    let actions = Action::for_state(c.state)
        .iter()
        .map(|&action| {
            let id = c.id.clone();
            widgets::icon_button(k, action.icon(), action.label(), move |s: &mut App| act(s, &id, action)).key(action.label())
        })
        .collect();
    let tabs = SegmentedControl::new(&["Details", "Logs", "Stats"], Tab::ALL.iter().position(|t| *t == page.tab))
        .label("Container details")
        .as_tabs()
        .on_pick(|s: &mut App, i, _| {
            s.pages.containers.tab = Tab::ALL[i];
            s.changed();
        })
        .build(k);
    let status = match app.busy(&c.id) {
        Some(op) => widgets::busy(k, op.op.title.clone()),
        None => widgets::status(k, theme::container_tone(c), c.status.clone()),
    };
    let body = match page.tab {
        Tab::Details => details(app, c, k),
        Tab::Logs => logs(app, c, k),
        Tab::Stats => stats(app, c, k),
    };
    let inspector = Inspector { title: c.name.clone(), subtitle: c.image.clone(), status, actions, tabs: Some(tabs), body };
    Some(inspector.build(k, |s: &mut App, _: &mut Tx| {
        s.pages.containers.open = None;
        s.changed();
    }))
}

fn details(app: &App, c: &Container, k: &Kit) -> El {
    let d = app.docker.details(&c.id);
    let detail = |f: fn(&innovate_core::docker::ContainerDetails) -> String| d.map(f).unwrap_or_default();
    let mut sections = vec![widgets::section(
        k,
        "Container",
        widgets::facts(
            k,
            [
                ("ID", c.short_id().to_owned()),
                ("Command", c.command.clone()),
                ("Started", d.and_then(|d| d.started).map(|at| format::ago(at, app.now)).unwrap_or_default()),
                (
                    "Exit code",
                    if c.state.is_active() { String::new() } else { detail(|d| d.exit_code.map(|n| n.to_string()).unwrap_or_default()) },
                ),
                ("Error", detail(|d| d.error.clone())),
                ("Restart policy", detail(|d| d.restart_policy.clone())),
                ("Working folder", detail(|d| d.working_dir.clone())),
            ],
        ),
    )];
    if !c.ports.is_empty() {
        let list = c.ports.iter().fold(col().w_full().gap(6.0), |list, port| list.child(port_row(port, k)));
        sections.push(widgets::section(k, "Ports", list));
    }
    if let Some(d) = d.filter(|d| !d.networks.is_empty()) {
        let list = d.networks.iter().fold(col().w_full().gap(6.0), |list, n| {
            let name = text(n.network.clone()).font(k.ty.text_small).color(k.c.text_base).truncate().grow(1.0).min_w(0.0);
            list.child(
                row().w_full().gap(12.0).child(name).child(text(n.ip.clone()).font(k.ty.mono).color(k.c.text_muted).selectable(true)),
            )
        });
        sections.push(widgets::section(k, "Networks", list));
    }
    if !c.mounts.is_empty() {
        let list = c.mounts.iter().fold(col().w_full().gap(10.0), |list, m| {
            let access = if m.read_only { "read only" } else { "read and write" };
            list.child(
                col()
                    .w_full()
                    .gap(2.0)
                    .child(text(m.target.clone()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true))
                    .child(
                        text(format!("{} · {} · {access}", m.source, m.kind))
                            .font(k.ty.small)
                            .color(k.c.text_muted)
                            .wrap_anywhere()
                            .selectable(true),
                    ),
            )
        });
        sections.push(widgets::section(k, "Mounts", list));
    }
    widgets::inspector_body(k, "container-details", sections)
}

fn port_row(port: &PortMapping, k: &Kit) -> El {
    let inside = format!("{}/{}", port.container_port, port.protocol);
    let mut line = row().w_full().gap(8.0).center_y().child(text(inside).font(k.ty.mono).color(k.c.text_base).grow(1.0));
    if let Some(host) = port.host_port {
        let url = format!("http://localhost:{host}");
        line = line.child(text(format!("localhost:{host}")).font(k.ty.mono).color(k.c.text_muted));
        if port.protocol == "tcp" {
            line = line
                .child(widgets::icon_button(k, &icons::EXTERNAL, "Open in browser", move |s: &mut App, tx: &mut Tx| s.open_url(&url, tx)));
        }
    } else {
        line = line.child(widgets::muted(k, "Not published"));
    }
    line
}

fn logs(app: &App, c: &Container, k: &Kit) -> El {
    let source = LogSource::Container(c.id.clone());
    if app.consoles.get(&source).is_none_or(|console| console.lines().is_empty()) {
        return widgets::empty(k, &icons::CONSOLE, "No output yet", "Lines show here as the container writes them.", None);
    }
    thread_local!(static NOTHING: &'static rune_kit::AnsiLog = Box::leak(Box::default()));
    LogView::new(move |s: &App| s.consoles.get(&source).map_or_else(|| NOTHING.with(|n| *n), |console| console.log()))
        .stick_bottom(true)
        .wrap(app.settings.wrap_logs)
        .selectable(true)
        .build(app, k)
        .key("container-log")
}

fn stats(app: &App, c: &Container, k: &Kit) -> El {
    let Some(history) = app.docker.stats.get(&c.id).filter(|h| !h.is_empty()) else {
        let detail = if c.state == ContainerState::Running {
            "The first sample takes a second or two."
        } else {
            "Start the container to see what it uses."
        };
        return widgets::empty(k, &icons::METRICS, "No samples yet", detail, None);
    };
    let labels: Vec<String> =
        history.iter().map(|s| s.at.to_zoned(jiff::tz::TimeZone::system()).strftime("%H:%M:%S").to_string()).collect();
    let chart = |key: &str, series: &[(&str, fn(&innovate_core::docker::StatsSample) -> f64)], show: fn(f64) -> String| {
        let mut chart =
            LineChart::new(key).label(key).labels(labels.clone()).height(96.0).max_x_labels(4).format(move |v| show(f64::from(v)));
        for (i, (name, value)) in series.iter().enumerate() {
            let points = history.iter().map(|s| value(s) as f32);
            chart = chart.series_colored(*name, points.collect::<Vec<_>>(), theme::tokens(k).series[i]);
        }
        chart.build(k)
    };
    let bytes = |v: f64| format::bytes(v.max(0.0) as u64);
    let latest = history.back().copied().unwrap_or_default();
    let title = |name: &str, value: String, chart: El| {
        let head = row()
            .w_full()
            .child(widgets::heading(k, name))
            .child(rune::el().grow(1.0))
            .child(text(value).font(k.ty.mono).color(k.c.text_base));
        col().key(name).w_full().gap(8.0).child(head).child(chart)
    };
    widgets::inspector_body(
        k,
        "container-stats",
        [
            title("CPU", format::percent(latest.cpu_percent), chart("CPU", &[("CPU", |s| s.cpu_percent)], format::percent)),
            title(
                "Memory",
                format!("{} of {}", format::bytes(latest.memory), format::bytes(latest.memory_limit)),
                chart("Memory", &[("Memory", |s| s.memory as f64)], bytes),
            ),
            title(
                "Network",
                format!("↓ {}  ↑ {}", format::rate(latest.net_rx_rate), format::rate(latest.net_tx_rate)),
                chart("Network", &[("Received", |s| s.net_rx_rate), ("Sent", |s| s.net_tx_rate)], format::rate),
            ),
            title(
                "Disk",
                format!("R {}  W {}", format::rate(latest.block_read_rate), format::rate(latest.block_write_rate)),
                chart("Disk", &[("Read", |s| s.block_read_rate), ("Written", |s| s.block_write_rate)], format::rate),
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Backend;
    use crate::demo;

    #[test]
    fn filters_and_sorts_by_what_is_asked() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Containers);
        assert_eq!(app.pages.containers.rows.len(), app.docker.containers.len());

        app.pages.containers.filter = Filter::Stopped;
        app.changed();
        assert!(app.pages.containers.rows.iter().all(|&i| !app.docker.containers[i].state.is_active()));

        app.pages.containers.filter = Filter::All;
        app.pages.containers.table.set_sort("memory", SortDir::Descending);
        app.changed();
        let memory: Vec<u64> =
            (0..app.pages.containers.rows.len()).filter_map(|i| at(&app, i)).map(|c| app_stats(&app.docker, c).1).collect();
        assert!(memory.is_sorted_by(|a, b| a >= b));
    }

    #[test]
    fn ports_show_once_however_many_addresses_bind_them() {
        let port = |container_port, host_port| PortMapping { container_port, host_port, host_ip: None, protocol: "tcp".into() };
        assert_eq!(ports(&[port(9000, None), port(80, Some(8080)), port(80, Some(8080)), port(5432, Some(5432))]), "8080→80, 5432, 9000");
    }

    #[test]
    fn details_close_when_the_container_goes() {
        let mut app = demo::app(Backend::Null);
        let id = app.docker.containers[0].id.clone();
        show(&mut app, &id, Tab::Details);
        assert_eq!(app.pages.containers.open.as_deref(), Some(id.as_str()));
        app.apply(innovate_core::Event::Containers(Vec::new()));
        assert_eq!(app.pages.containers.open, None);
    }
}
