//! Every container: a live table, bulk actions, run/rename dialogs, and a 5-tab inspector.

mod details;
pub mod dialogs;
pub mod inspect;
pub mod logs;
pub mod terminal;

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::BTreeSet;

use innovate_core::docker::{Container, ContainerState, Owner, PortMapping, StatsSample};
use innovate_core::{DockerCommand, OpId, format};
use rune::{Align, El, PointerPress, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Cell, Checkbox, ControlSize, Kit, MenuItem, SegmentedControl, SortDir, Table, TableColumn, TableState,
    context_menu, natural_cmp,
};

use self::dialogs::{RenameState, RunState};
use crate::app::{App, Route, Watches};
use crate::icons;
use crate::pages::resources;
use crate::theme;
use crate::ui::chart::{self, Chart};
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
    Inspect,
    Terminal,
    Stats,
}

impl Tab {
    const ALL: [Tab; 5] = [Self::Details, Self::Logs, Self::Inspect, Self::Terminal, Self::Stats];
    const LABELS: [&'static str; 5] = ["Details", "Logs", "Inspect", "Terminal", "Stats"];
}

pub struct State {
    pub table: TableState,
    pub query: TextEdit,
    pub filter: Filter,
    pub tab: Tab,
    /// The container whose details show.
    pub open: Option<String>,
    /// Container IDs checked for bulk actions.
    pub checked: BTreeSet<String>,
    pub logs: logs::LogsState,
    pub inspect: inspect::InspectState,
    pub terminal: terminal::TerminalState,
    pub run: Option<RunState>,
    pub rename: Option<RenameState>,
    /// Where the pointer is across the usage charts. They all show that moment.
    stats_hover: Option<f32>,
    /// The row menu's container, and where it was asked for.
    menu: Option<(String, PointerPress)>,
    /// Indexes into `docker.containers`, filtered and sorted.
    rows: Vec<usize>,
}

impl Default for State {
    fn default() -> Self {
        let mut table = TableState::new().multi_select(true);
        table.set_sort("name", SortDir::Ascending);
        Self {
            table,
            query: TextEdit::new(""),
            filter: Filter::All,
            tab: Tab::Details,
            open: None,
            checked: BTreeSet::new(),
            logs: logs::LogsState::default(),
            inspect: inspect::InspectState::default(),
            terminal: terminal::TerminalState::default(),
            run: None,
            rename: None,
            stats_hover: None,
            menu: None,
            rows: Vec::new(),
        }
    }
}

pub fn sync(app: &mut App) {
    {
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
        if docker.loaded {
            if page.open.as_ref().is_some_and(|id| docker.container(id).is_none()) {
                page.open = None;
            }
            page.checked.retain(|id| docker.container(id).is_some());
            page.terminal.prune(docker);
        }
        inspect::sync(&mut page.inspect, page.open.as_deref(), docker);
    }
    logs::sync(app);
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

/// Opens the Run container dialog, optionally prefilling `image` (used by the Images page).
pub fn open_run(app: &mut App, image: Option<String>) {
    app.pages.containers.run = Some(RunState::new(image));
    app.navigate(Route::Containers);
}

/// Opens the Rename dialog for container `id`.
pub fn open_rename(app: &mut App, id: &str) {
    let Some(c) = app.docker.container(id) else { return };
    app.pages.containers.rename = Some(RenameState::new(c.id.clone(), c.name.clone()));
}

pub fn exec_output(app: &mut App, op: OpId, text: &str, stderr: bool) {
    terminal::exec_output(app, op, text, stderr);
}

pub fn finished(app: &mut App, op: OpId, result: &Result<Option<String>, String>) -> bool {
    terminal::finished(app, op, result) || dialogs::run_finished(app, op, result)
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
    Kill,
    Remove,
}

impl Action {
    fn for_inspector(state: ContainerState) -> &'static [Action] {
        match state {
            ContainerState::Running | ContainerState::Restarting => &[Self::Stop, Self::Restart, Self::Pause, Self::Remove],
            ContainerState::Paused => &[Self::Unpause, Self::Stop, Self::Remove],
            ContainerState::Created | ContainerState::Exited => &[Self::Start, Self::Remove],
            ContainerState::Dead => &[Self::Remove],
            ContainerState::Removing => &[],
        }
    }

    fn for_menu(state: ContainerState) -> &'static [Action] {
        match state {
            ContainerState::Running | ContainerState::Restarting => &[Self::Stop, Self::Restart, Self::Pause, Self::Kill, Self::Remove],
            ContainerState::Paused => &[Self::Unpause, Self::Stop, Self::Kill, Self::Remove],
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
            Self::Kill => "Kill",
            Self::Remove => "Remove",
        }
    }

    fn icon(self) -> &'static rune::Icon {
        match self {
            Self::Start | Self::Unpause => &icons::PLAY,
            Self::Stop => &icons::STOP,
            Self::Restart => &icons::RESTART,
            Self::Pause => &icons::PAUSE,
            Self::Kill => &icons::ZAP,
            Self::Remove => &icons::TRASH,
        }
    }

    fn is_danger(self) -> bool {
        matches!(self, Self::Kill | Self::Remove)
    }
}

fn aspire_owner_name(app: &App, c: &Container) -> Option<String> {
    if let Some(r) = app.aspire.resource_for_container(&c.id) {
        let name = if r.display_name.is_empty() { r.name.clone() } else { r.display_name.clone() };
        return Some(name);
    }
    match &c.owner {
        Owner::Aspire { resource } => Some(resource.clone()),
        _ => None,
    }
}

pub fn act(app: &mut App, id: &str, action: Action) {
    let Some(container) = app.docker.container(id) else { return };
    let (name, id, active) = (container.name.clone(), id.to_owned(), container.state.is_active());
    let aspire = aspire_owner_name(app, container);

    if action == Action::Kill {
        let body = match aspire {
            Some(ref res) => {
                format!("Aspire created this container for {res}. Killing it sends SIGKILL immediately without letting it save state.")
            }
            None => "Sends SIGKILL immediately. The container won't get a chance to save its state.".into(),
        };
        let confirm = Confirm::new(format!("Kill {name}?"), body, "Kill", move |s, _| {
            let id = id.clone();
            s.start(id.clone(), format!("Killing {name}"), |op| DockerCommand::Kill { op, id });
        });
        return app.ask(confirm);
    }

    if action == Action::Remove {
        let base = if active {
            "It's running, so it will be stopped first. Anything written inside the container is lost."
        } else {
            "Anything written inside the container is lost."
        };
        let body = match aspire {
            Some(ref res) => {
                format!("Aspire created this container for {res}. Removing it may break the running AppHost until it restarts. {base}")
            }
            None => base.into(),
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
        Action::Kill => "Killing",
        Action::Remove => "Removing",
    };
    app.start(id.clone(), format!("{verb} {name}"), |op| match action {
        Action::Start => DockerCommand::Start { op, id },
        Action::Stop => DockerCommand::Stop { op, id },
        Action::Restart => DockerCommand::Restart { op, id },
        Action::Pause => DockerCommand::Pause { op, id },
        Action::Unpause => DockerCommand::Unpause { op, id },
        Action::Kill => DockerCommand::Kill { op, id },
        Action::Remove => DockerCommand::RemoveContainer { op, id, force: active, volumes: false },
    });
}

/// Effective bulk-selected container IDs: checked checkboxes take priority; otherwise table multi-select (> 1 row).
pub fn selected_ids(app: &App) -> Vec<String> {
    let page = &app.pages.containers;
    if !page.checked.is_empty() {
        return page.checked.iter().filter(|id| app.docker.container(id).is_some()).cloned().collect();
    }
    if page.table.selected_len() > 1 {
        return page.table.selected().filter(|id| app.docker.container(id).is_some()).map(str::to_owned).collect();
    }
    Vec::new()
}

pub fn bulk_start(app: &mut App) {
    let ids: Vec<(String, String)> = selected_ids(app)
        .into_iter()
        .filter_map(|id| {
            let c = app.docker.container(&id)?;
            matches!(c.state, ContainerState::Created | ContainerState::Exited).then(|| (c.id.clone(), c.name.clone()))
        })
        .collect();
    for (id, name) in ids {
        app.start(id.clone(), format!("Starting {name}"), |op| DockerCommand::Start { op, id });
    }
}

pub fn bulk_stop(app: &mut App) {
    let ids: Vec<(String, String)> = selected_ids(app)
        .into_iter()
        .filter_map(|id| {
            let c = app.docker.container(&id)?;
            c.state.is_active().then(|| (c.id.clone(), c.name.clone()))
        })
        .collect();
    for (id, name) in ids {
        app.start(id.clone(), format!("Stopping {name}"), |op| DockerCommand::Stop { op, id });
    }
}

pub fn bulk_remove(app: &mut App) {
    let targets: Vec<(String, String, bool, bool)> = selected_ids(app)
        .into_iter()
        .filter_map(|id| {
            let c = app.docker.container(&id)?;
            Some((c.id.clone(), c.name.clone(), c.state.is_active(), aspire_owner_name(app, c).is_some()))
        })
        .collect();
    if targets.is_empty() {
        return;
    }
    let total = targets.len();
    let running = targets.iter().filter(|t| t.2).count();
    let aspire = targets.iter().filter(|t| t.3).count();

    let mut parts = Vec::new();
    if aspire > 0 {
        parts.push(if aspire == 1 {
            "1 of them was created by Aspire and removing it may break the running AppHost.".to_owned()
        } else {
            format!("{aspire} of them were created by Aspire and removing them may break the running AppHost.")
        });
    }
    if running > 0 {
        parts.push(format!("{} will be stopped first.", format::count(running, "running container")));
    }
    parts.push("Anything written inside these containers is lost.".to_owned());

    let confirm = Confirm::new(format!("Remove {}?", format::count(total, "container")), parts.join(" "), "Remove", move |s, volumes| {
        s.pages.containers.checked.clear();
        s.pages.containers.table.clear_selection();
        for (id, name, active, _) in &targets {
            let id = id.clone();
            let active = *active;
            s.start(id.clone(), format!("Removing {name}"), |op| DockerCommand::RemoveContainer { op, id, force: active, volumes });
        }
    });
    app.ask(confirm.option("Also remove their anonymous volumes", false));
}

pub fn stopped_count(app: &App) -> usize {
    app.docker.containers.iter().filter(|c| !c.state.is_active() && c.state != ContainerState::Removing).count()
}

pub fn remove_stopped(app: &mut App) {
    let stopped: Vec<&Container> =
        app.docker.containers.iter().filter(|c| !c.state.is_active() && c.state != ContainerState::Removing).collect();
    let count = stopped.len();
    if count == 0 {
        return;
    }
    let aspire = stopped.iter().filter(|c| aspire_owner_name(app, c).is_some()).count();
    let mut body = String::new();
    if aspire > 0 {
        body.push_str(&format!(
            "{} created by Aspire. ",
            if aspire == 1 { "1 of them was".to_owned() } else { format!("{aspire} of them were") }
        ));
    }
    body.push_str("Anything written inside these containers is lost.");
    let label = format::count(count, "stopped container");
    let confirm = Confirm::new(format!("Remove {label}?"), body, "Remove", move |s, _| {
        s.start("prune-containers", format!("Removing {label}"), |op| DockerCommand::PruneContainers { op });
    });
    app.ask(confirm);
}

// View

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let page = &app.pages.containers;
    let running = app.docker.running();
    let stopped = stopped_count(app);
    let pruning = app.busy("prune-containers").is_some();
    let room = ui.room(app, page.open.is_some());

    let selected = selected_ids(app);
    let filters = if !selected.is_empty() {
        bulk_bar(app, &selected, room, k)
    } else if room < 520.0 {
        let search = rune_kit::TextInput::new(&page.query)
            .label("Filter containers")
            .placeholder("Filter containers")
            .leading_icon(&icons::SEARCH)
            .width(None)
            .on_edit(|s: &mut App| &mut s.pages.containers.query)
            .on_change(|s: &mut App, _| s.changed())
            .build(k)
            .key("search");
        if room < 260.0 {
            search
        } else {
            let seg = SegmentedControl::new(&["All", "Running", "Stopped"], Some(page.filter as usize))
                .label("Show")
                .width(None)
                .on_pick(|s: &mut App, i, _| {
                    s.pages.containers.filter = [Filter::All, Filter::Running, Filter::Stopped][i];
                    s.changed();
                })
                .build(k);
            col().w_full().gap(6.0).child(search).child(seg)
        }
    } else {
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(widgets::search(k, &page.query, "Filter containers", |s| &mut s.pages.containers.query))
            .child(
                SegmentedControl::new(&["All", "Running", "Stopped"], Some(page.filter as usize))
                    .label("Show")
                    .on_pick(|s: &mut App, i, _| {
                        s.pages.containers.filter = [Filter::All, Filter::Running, Filter::Stopped][i];
                        s.changed();
                    })
                    .build(k),
            )
    };

    let body = widgets::docker_gate(app, k).unwrap_or_else(|| {
        if app.docker.containers.is_empty() {
            let run_btn = widgets::primary(k, "Run container", &icons::PLUS, |s: &mut App| open_run(s, None));
            widgets::empty(
                k,
                &icons::CONTAINERS,
                "No containers yet",
                "Run an image or start an Aspire or Compose stack to see containers here.",
                Some(run_btn),
            )
        } else if page.rows.is_empty() {
            widgets::empty(k, &icons::SEARCH, "Nothing matches", "Try another name, image or ID.", None)
        } else {
            table(app, ui)
        }
    });

    dialogs::render(app, ui);

    let mut pv = PageView::new(Route::Containers.title(), body).inspector(inspector(app, k));
    if room >= 340.0 {
        pv = pv.subtitle(format!("{running} running of {}", app.docker.containers.len()));
    }
    if app.docker.engine.is_connected() && app.docker.loaded {
        pv = pv.filters(filters);
        let prune_help = if stopped == 0 {
            "No stopped containers to remove".to_owned()
        } else {
            format!("Remove {}", format::count(stopped, "stopped container"))
        };
        let prune_btn = if room >= 480.0 {
            Button::new("Remove stopped")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Regular)
                .disabled(stopped == 0 || pruning)
                .leading_with(|ink| icon(&icons::BROOM, 14.0).color(ink))
                .help(prune_help)
                .on_press(|s: &mut App| remove_stopped(s))
                .build(k)
                .key("remove-stopped")
        } else {
            rune_kit::IconButton::new(&icons::BROOM)
                .variant(rune_kit::IconButtonVariant::GhostMuted)
                .label("Remove stopped")
                .help(prune_help)
                .disabled(stopped == 0 || pruning)
                .on_press(|s: &mut App| remove_stopped(s))
                .build(k)
                .key("remove-stopped")
        };
        let run_btn = widgets::primary(k, "Run", &icons::PLUS, |s: &mut App| open_run(s, None)).key("run-container-btn");
        pv = pv.action(prune_btn).action(run_btn);
    }

    pv
}

fn bulk_bar(app: &App, selected: &[String], room: f32, k: &Kit) -> El {
    let startable = selected
        .iter()
        .filter_map(|id| app.docker.container(id))
        .filter(|c| matches!(c.state, ContainerState::Created | ContainerState::Exited))
        .count();
    let stoppable = selected.iter().filter_map(|id| app.docker.container(id)).filter(|c| c.state.is_active()).count();

    let actions = row()
        .gap(6.0)
        .center_y()
        .child(
            Button::new("Start")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .disabled(startable == 0)
                .leading_with(|ink| icon(&icons::PLAY, 13.0).color(ink))
                .on_press(|s: &mut App| bulk_start(s))
                .build(k)
                .key("bulk-start"),
        )
        .child(
            Button::new("Stop")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .disabled(stoppable == 0)
                .leading_with(|ink| icon(&icons::STOP, 13.0).color(ink))
                .on_press(|s: &mut App| bulk_stop(s))
                .build(k)
                .key("bulk-stop"),
        )
        .child(
            Button::new("Remove")
                .variant(ButtonVariant::Danger)
                .control_size(ControlSize::Small)
                .leading_with(|ink| icon(&icons::TRASH, 13.0).color(ink))
                .on_press(|s: &mut App| bulk_remove(s))
                .build(k)
                .key("bulk-remove"),
        );

    let clear = Button::new(if room < 480.0 { "Clear" } else { "Clear selection" })
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut App| {
            s.pages.containers.checked.clear();
            s.pages.containers.table.clear_selection();
        })
        .build(k)
        .key("bulk-clear");

    if room < 420.0 {
        col()
            .key("bulk-bar")
            .w_full()
            .gap(6.0)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .child(text(format!("{} selected", selected.len())).font(k.ty.ui_medium).color(k.c.text_base))
                    .child(el().grow(1.0))
                    .child(clear),
            )
            .child(actions)
    } else {
        row()
            .key("bulk-bar")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(text(format!("{} selected", selected.len())).font(k.ty.ui_medium).color(k.c.text_base))
            .child(actions)
            .child(el().grow(1.0))
            .child(clear)
    }
}

fn table(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let cells = k.clone();
    let page = &app.pages.containers;
    let room = ui.room(app, page.open.is_some());
    let show_status = room >= 300.0;

    let visible_ids: Vec<String> = page.rows.iter().filter_map(|&i| app.docker.containers.get(i).map(|c| c.id.clone())).collect();
    let checked_visible = visible_ids.iter().filter(|id| page.checked.contains(*id)).count();
    let all_checked = !visible_ids.is_empty() && checked_visible == visible_ids.len();
    let some_checked = checked_visible > 0 && !all_checked;
    let header_check = row().w_full().center().child(
        Checkbox::new(all_checked)
            .indeterminate(some_checked)
            .label("Select all containers")
            .hide_label()
            .on_toggle(move |s: &mut App| {
                let page = &mut s.pages.containers;
                if all_checked {
                    for id in &visible_ids {
                        page.checked.remove(id);
                    }
                } else {
                    for id in &visible_ids {
                        page.checked.insert(id.clone());
                    }
                }
            })
            .build(k)
            .key("select-all-containers"),
    );

    let mut table = Table::new(
        |s: &App| &s.pages.containers.table,
        |s: &mut App| &mut s.pages.containers.table,
        |s: &App| s.pages.containers.rows.len(),
        |s: &App, i| Cow::Borrowed(at(s, i).map_or("", |c| c.id.as_str())),
    )
    .name("Containers");
    if room >= 300.0 || !page.checked.is_empty() {
        table = table
            .column(TableColumn::new("select", "").label("Select").width(34.0).min(34.0).max(34.0).resizable(false))
            .header_el("select", header_check);
    }
    table = table.column(TableColumn::new("name", "Name").flex(2.0).min(120.0).sortable());
    if show_status {
        table = table.column(TableColumn::new("state", "Status").width(114.0).min(88.0).sortable());
    }
    if room >= 560.0 {
        table = table.column(TableColumn::new("image", "Image").flex(1.5).min(110.0).sortable());
    }
    if room >= 840.0 {
        table = table.column(TableColumn::new("ports", "Ports").flex(1.2).min(110.0));
    }
    if room >= 440.0 {
        table = table
            .column(TableColumn::new("cpu", "CPU").width(114.0).min(64.0).align(Align::End).sortable())
            .column(TableColumn::new("memory", "Memory").width(80.0).min(64.0).align(Align::End).sortable());
    }
    if room >= 740.0 {
        table = table.column(TableColumn::new("age", "Created").width(82.0).min(64.0).align(Align::End).sortable());
    }
    let table = table
        .cell(move |s: &App, i, column| at(s, i).map_or_else(|| Cell::text(""), |c| cell(s, c, column, show_status, &cells)))
        .row(|s: &App, i, el| {
            let Some(id) = at(s, i).map(|c| c.id.clone()) else { return el };
            el.on_secondary_press(move |s: &mut App, press, _| {
                if !s.pages.containers.table.is_selected(&id) {
                    s.pages.containers.table.select(id.clone());
                }
                s.pages.containers.menu = Some((id.clone(), press));
            })
        })
        .on_sort(|s: &mut App, _, _, _| s.changed())
        .on_select(|s: &mut App, id, _| {
            if s.pages.containers.table.selected_len() <= 1 {
                s.pages.containers.open = Some(id.to_owned());
            }
            s.changed();
        })
        .build(app, k);
    row_menu(app, ui, table)
}

fn at(app: &App, row: usize) -> Option<&Container> {
    app.docker.containers.get(*app.pages.containers.rows.get(row)?)
}

fn cell(app: &App, c: &Container, column: &str, show_status: bool, k: &Kit) -> Cell {
    let stats = app.docker.latest_stats(&c.id);
    match column {
        "select" => {
            let checked = app.pages.containers.checked.contains(&c.id);
            let id = c.id.clone();
            let label = format!("Select {}", c.name);
            Cell::el(
                row().w_full().center().child(
                    Checkbox::new(checked)
                        .label(label)
                        .hide_label()
                        .on_toggle(move |s: &mut App| {
                            let set = &mut s.pages.containers.checked;
                            if !set.remove(&id) {
                                set.insert(id.clone());
                            }
                        })
                        .build(k)
                        .key(format!("check-{}", c.id)),
                ),
            )
        }
        "name" => {
            let mut name = row().w_full().gap(7.0).center_y().min_w(0.0);
            if !show_status {
                name = name.child(widgets::dot(k, theme::container_tone(c)));
            }
            name = name.child(text(c.name.clone()).font(k.ty.text_small_medium).color(k.c.text_base).truncate().shrink().min_w(0.0));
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
        "ports" => ports_cell(c, k),
        "cpu" => match (stats, app.docker.stats.get(&c.id)) {
            (Some(now), Some(history)) => {
                let timeline = app.docker.timeline;
                let values = chart::steady(&timeline.values(history, |s| s.cpu_percent));
                Cell::el(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(chart::sparkline(timeline, &values, 0.0, theme::tokens(k).docker).size(44.0, 16.0))
                        .child(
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

/// Unique published TCP ports (for clickable links) plus any remaining port labels.
fn ports_cell(c: &Container, k: &Kit) -> Cell {
    let entries = port_entries(&c.ports);
    if entries.is_empty() {
        return Cell::text("").muted();
    }
    let has_links = entries.iter().any(|e| e.url.is_some());
    if !has_links {
        return Cell::text(ports(&c.ports)).mono().muted();
    }
    let mut line = row().w_full().gap(5.0).center_y().min_w(0.0).clip_x();
    if let Some(entry) = entries.first() {
        if let Some(url) = &entry.url {
            let open_url = url.clone();
            let chip = row()
                .key(format!("port-{}-{}", c.id, entry.label))
                .px(5.0)
                .py(1.0)
                .gap(3.0)
                .center_y()
                .radius(k.radius.sm)
                .fill(k.c.layer_02)
                .hover_fill(k.c.hover)
                .role("link")
                .label(format!("Open {url}"))
                .help(format!("Open {url}"))
                .on_press(move |s: &mut App, tx: &mut Tx| s.open_url(&open_url, tx))
                .child(text(entry.label.clone()).font(k.ty.mono).color(k.c.text_accent))
                .child(icon(&icons::EXTERNAL, 10.0).color(k.c.text_accent));
            line = line.child(chip);
        } else {
            line = line.child(text(entry.label.clone()).font(k.ty.mono).color(k.c.text_muted).truncate());
        }
    }
    if entries.len() > 1 {
        line = line.child(text(format!("+{}", entries.len() - 1)).font(k.ty.small).color(k.c.text_muted));
    }
    Cell::el(line)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PortEntry {
    label: String,
    url: Option<String>,
}

fn port_entries(ports: &[PortMapping]) -> Vec<PortEntry> {
    let mut shown: Vec<PortEntry> = Vec::new();
    for port in ports.iter().filter(|p| p.host_port.is_some()).chain(ports.iter().filter(|p| p.host_port.is_none())) {
        let label = match port.host_port {
            Some(host) if host != port.container_port => format!("{host}→{}", port.container_port),
            _ => port.container_port.to_string(),
        };
        let url = port.host_port.filter(|_| port.protocol == "tcp").map(|host| format!("http://localhost:{host}"));
        // The same numbers can be bound for TCP and UDP, and only TCP has a link to keep.
        match shown.iter_mut().find(|e| e.label == label) {
            Some(entry) => entry.url = entry.url.take().or(url),
            None => shown.push(PortEntry { label, url }),
        }
    }
    shown
}

/// `8080→80, 5432`: published ports first, each once however many addresses it's bound to.
pub fn ports(ports: &[PortMapping]) -> String {
    port_entries(ports).into_iter().map(|e| e.label).collect::<Vec<_>>().join(", ")
}

fn row_menu(app: &App, ui: &mut Ui, table: El) -> El {
    let target = app.pages.containers.menu.as_ref();
    let container = target.and_then(|(id, _)| app.docker.container(id));
    let mut menu =
        context_menu("container-menu", table, target.map(|(_, press)| *press)).on_close(|s: &mut App| s.pages.containers.menu = None);
    if let Some(c) = container {
        let mut danger_started = false;
        for &action in Action::for_menu(c.state) {
            let id = c.id.clone();
            if action.is_danger() && !danger_started {
                menu = menu.separator();
                danger_started = true;
            }
            menu = menu.item(MenuItem::new(action.label()).icon(action.icon()).danger(action.is_danger()).on_select(move |s: &mut App| {
                s.pages.containers.menu = None;
                act(s, &id, action);
            }));
        }
        menu = menu.separator();
        let rename_id = c.id.clone();
        menu = menu.item(MenuItem::new("Rename…").icon(&icons::PENCIL).on_select(move |s: &mut App| {
            s.pages.containers.menu = None;
            open_rename(s, &rename_id);
        }));
        for entry in port_entries(&c.ports).into_iter().filter(|e| e.url.is_some()) {
            if let Some(url) = entry.url {
                let label = format!("Open {}", url.trim_start_matches("http://"));
                menu = menu.item(MenuItem::new(label).icon(&icons::EXTERNAL).on_select_tx(move |s: &mut App, tx| {
                    s.pages.containers.menu = None;
                    s.open_url(&url, tx);
                }));
            }
        }
        if let Some(resource) = app.aspire.resource_for_container(&c.id) {
            let name = if resource.display_name.is_empty() { resource.name.clone() } else { resource.display_name.clone() };
            let resource_name = resource.name.clone();
            menu = menu.item(MenuItem::new(format!("Open {name} in Aspire")).icon(&icons::RESOURCES).on_select(move |s: &mut App| {
                s.pages.containers.menu = None;
                resources::show(s, &resource_name);
            }));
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
    let mut actions: Vec<El> = Action::for_inspector(c.state)
        .iter()
        .map(|&action| {
            let id = c.id.clone();
            widgets::icon_button(k, action.icon(), action.label(), move |s: &mut App| act(s, &id, action)).key(action.label())
        })
        .collect();
    let rename_id = c.id.clone();
    actions.insert(
        actions.len().saturating_sub(1),
        widgets::icon_button(k, &icons::PENCIL, "Rename", move |s: &mut App| open_rename(s, &rename_id)).key("Rename"),
    );

    let tabs = SegmentedControl::new(&Tab::LABELS, Tab::ALL.iter().position(|t| *t == page.tab))
        .label("Container details")
        .as_tabs()
        .width(None)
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
        Tab::Details => details::view(app, c, k),
        Tab::Logs => logs::view(app, c, k),
        Tab::Inspect => inspect::view(app, c, k),
        Tab::Terminal => terminal::view(app, c, k),
        Tab::Stats => stats(app, c, k),
    };
    let inspector = Inspector { title: c.name.clone(), subtitle: c.image.clone(), status, actions, tabs: Some(tabs), body };
    Some(inspector.build(k, |s: &mut App, _: &mut Tx| {
        s.pages.containers.open = None;
        s.changed();
    }))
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
    let timeline = app.docker.timeline;
    let latest = history.back().copied().unwrap_or_default();
    let bytes = |v: f64| format::bytes(v.max(0.0) as u64);
    type Value = fn(&StatsSample) -> f64;
    // `least` keeps an idle container's line flat at the bottom, not climbing an axis of single bytes.
    let chart = |key, name: &str, value: String, least: f32, show: fn(f64) -> String, lines: &[(&str, Value)]| {
        let chart = Chart::live(key, name, timeline, &app.glide)
            .least(least)
            .format(show)
            .hovered(app.pages.containers.stats_hover)
            .on_hover(|s: &mut App, at| s.pages.containers.stats_hover = at);
        let chart = lines.iter().zip(theme::tokens(k).series).fold(chart, |chart, ((line, value), colour)| {
            let values = timeline.values(history, value);
            // Memory doesn't flicker, and what it was is worth reading exactly.
            chart.line(*line, if key == "container-memory" { values } else { chart::steady(&values) }, colour)
        });
        // More than one line reads out in the chart's own legend.
        let value = match chart.readout() {
            Some((time, values)) if lines.len() == 1 => format!("{} at {time}", values.concat()),
            _ => value,
        };
        let value = text(value).font(k.ty.mono).color(k.c.text_base);
        let head = row().w_full().child(widgets::heading(k, name)).child(el().grow(1.0)).child(value);
        col().key(name).w_full().gap(12.0).child(head).child(chart.build(k))
    };
    widgets::inspector_body(
        k,
        "container-stats",
        [
            chart("container-cpu", "CPU", format::percent(latest.cpu_percent), 5.0, format::percent_axis, &[("CPU", |s| s.cpu_percent)]),
            chart(
                "container-memory",
                "Memory",
                format!("{} of {}", format::bytes(latest.memory), format::bytes(latest.memory_limit)),
                1000.0,
                bytes,
                &[("Memory", |s| s.memory as f64)],
            ),
            chart(
                "container-network",
                "Network",
                format!("↓ {}  ↑ {}", format::rate(latest.net_rx_rate), format::rate(latest.net_tx_rate)),
                1000.0,
                format::rate,
                &[("Received", |s| s.net_rx_rate), ("Sent", |s| s.net_tx_rate)],
            ),
            chart(
                "container-disk",
                "Disk",
                format!("R {}  W {}", format::rate(latest.block_read_rate), format::rate(latest.block_write_rate)),
                1000.0,
                format::rate,
                &[("Read", |s| s.block_read_rate), ("Written", |s| s.block_write_rate)],
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use innovate_core::{Command, Event, LogLine, LogSource};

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
        app.apply(Event::Containers(Vec::new()));
        assert_eq!(app.pages.containers.open, None);
    }

    #[test]
    fn inspect_env_reveal_individual_and_all() {
        let mut state = inspect::InspectState::default();
        assert!(!state.is_revealed("SECRET"));
        state.toggle_key("SECRET");
        assert!(state.is_revealed("SECRET"));
        assert!(!state.is_revealed("OTHER"));
        state.toggle_all();
        assert!(state.is_revealed("OTHER"));
        state.toggle_all();
        assert!(!state.is_revealed("SECRET"));
        assert!(!state.is_revealed("OTHER"));
    }

    #[test]
    fn terminal_streams_output_navigates_history_and_suppresses_toast() {
        let (tx, rx) = channel();
        let mut app = demo::app(Backend::Channel(tx));
        let id = app.docker.containers.iter().find(|c| c.state == ContainerState::Running).expect("running").id.clone();
        show(&mut app, &id, Tab::Terminal);
        while rx.try_recv().is_ok() {}

        {
            let sess = app.pages.containers.terminal.ensure(&id);
            sess.input.replace_text_recorded("ls -la");
        }
        terminal::run_command(&mut app, &id);
        let op = match rx.try_recv().expect("exec sent") {
            Command::Docker(DockerCommand::Exec { op, command, .. }) => {
                assert_eq!(command, "ls -la");
                op.id
            }
            other => panic!("expected Exec, got {other:?}"),
        };

        app.apply(Event::ExecOutput { op, text: "total 4\n".into(), stderr: false });
        app.apply(Event::OpFinished { op, result: Err("exited with code 2".into()) });
        assert!(app.toasts.is_empty(), "terminal failure should not show a toast");
        let out = app.pages.containers.terminal.sessions[&id].log.plain_text();
        assert!(out.contains("$ ls -la"));
        assert!(out.contains("total 4"));
        assert!(out.contains("exited with code 2"));

        // History navigation restores previous command and draft
        let sess = app.pages.containers.terminal.ensure(&id);
        sess.input.replace_text_recorded("ec");
        assert!(sess.history_up());
        assert_eq!(sess.input.text, "ls -la");
        assert!(sess.history_down());
        assert_eq!(sess.input.text, "ec");
    }

    #[test]
    fn terminal_refuses_stopped_container_without_sending_exec() {
        let (tx, rx) = channel();
        let mut app = demo::app(Backend::Channel(tx));
        let id = app.docker.containers.iter().find(|c| c.state == ContainerState::Exited).expect("exited").id.clone();
        show(&mut app, &id, Tab::Terminal);
        while rx.try_recv().is_ok() {}

        app.pages.containers.terminal.ensure(&id).input.replace_text_recorded("whoami");
        terminal::run_command(&mut app, &id);
        assert!(rx.try_recv().is_err(), "no Exec sent for stopped container");
        let out = app.pages.containers.terminal.sessions[&id].log.plain_text();
        assert!(out.contains("Start it first"));
    }

    #[test]
    fn logs_search_and_follow_behavior() {
        let mut app = demo::app(Backend::Null);
        let id = app.docker.containers[0].id.clone();
        show(&mut app, &id, Tab::Logs);
        app.apply(Event::ConsoleLines {
            source: LogSource::Container(id.clone()),
            reset: true,
            lines: vec![
                LogLine { text: "alpha ready".into(), ..LogLine::default() },
                LogLine { text: "beta info".into(), ..LogLine::default() },
                LogLine { text: "alpha again".into(), ..LogLine::default() },
            ],
        });

        app.pages.containers.logs.query.replace_text_recorded("alpha");
        app.changed();
        assert_eq!(app.pages.containers.logs.matches.len(), 2);
        assert_eq!(app.pages.containers.logs.active, Some(0));

        let log = app.consoles.get(&LogSource::Container(id)).expect("console").log().clone();
        assert!(app.pages.containers.logs.step_match(true, &log).is_some());
        assert_eq!(app.pages.containers.logs.active, Some(1));
        assert!(!app.pages.containers.logs.follow, "stepping to match pauses follow");

        app.pages.containers.logs.follow = true;
        app.pages.containers.logs.on_at_bottom(false);
        assert!(!app.pages.containers.logs.follow, "scrolling up pauses follow");
    }

    #[test]
    fn run_dialog_validates_and_builds_spec() {
        let mut run = RunState::new(None);
        assert!(run.build_spec().is_err(), "empty image fails validation");

        run.image.replace_text_recorded("redis:8.2");
        run.name.replace_text_recorded("-bad");
        assert!(run.validate().name.is_some());

        run.name.replace_text_recorded("my-redis");
        run.command.replace_text_recorded(r#"redis-server --appendonly "yes please""#);
        run.add_port();
        run.ports[0].host.replace_text_recorded("6380");
        run.ports[0].container.replace_text_recorded("6379");
        run.add_env();
        run.env[0].key.replace_text_recorded("MODE");
        run.env[0].value.replace_text_recorded("fast");
        run.add_mount();
        run.mounts[0].source.replace_text_recorded("redis_data");
        run.mounts[0].target.replace_text_recorded("/data");
        run.mounts[0].read_only = true;
        run.restart_policy = "always".into();
        run.auto_remove = true;
        assert!(run.validate().restart.is_some(), "auto-remove conflicts with restart policy");

        run.restart_policy = "no".into();
        let spec = run.build_spec().expect("valid spec");
        assert_eq!(spec.image, "redis:8.2");
        assert_eq!(spec.name, "my-redis");
        assert_eq!(spec.command, vec!["redis-server", "--appendonly", "yes please"]);
        assert_eq!(spec.ports.len(), 1);
        assert_eq!(spec.ports[0].host_port, Some(6380));
        assert_eq!(spec.ports[0].container_port, 6379);
        assert_eq!(spec.env, vec![("MODE".into(), "fast".into())]);
        assert_eq!(spec.mounts[0].target, "/data");
        assert!(spec.mounts[0].read_only);
        assert!(spec.auto_remove);
    }

    #[test]
    fn remove_aspire_container_warns_and_remove_stopped_names_count() {
        let mut app = demo::app(Backend::Null);
        let aspire_id = app.docker.containers.iter().find(|c| matches!(c.owner, Owner::Aspire { .. })).expect("aspire").id.clone();
        act(&mut app, &aspire_id, Action::Remove);
        let confirm = app.confirm.as_ref().expect("confirmation shown");
        assert!(confirm.body.contains("Aspire"), "confirmation warns that Aspire made it");

        app.confirm = None;
        let expected_stopped = stopped_count(&app);
        assert!(expected_stopped > 0);
        remove_stopped(&mut app);
        let confirm = app.confirm.as_ref().expect("confirmation shown");
        assert!(confirm.title.contains(&expected_stopped.to_string()), "names how many stopped containers");
    }

    #[test]
    fn bulk_actions_operate_on_checked_containers() {
        let (tx, rx) = channel();
        let mut app = demo::app(Backend::Channel(tx));
        while rx.try_recv().is_ok() {}
        let running_id = app.docker.containers.iter().find(|c| c.state == ContainerState::Running).expect("running").id.clone();
        let exited_id = app.docker.containers.iter().find(|c| c.state == ContainerState::Exited).expect("exited").id.clone();
        app.pages.containers.checked.insert(running_id.clone());
        app.pages.containers.checked.insert(exited_id.clone());

        bulk_start(&mut app);
        assert!(matches!(rx.try_recv(), Ok(Command::Docker(DockerCommand::Start { id, .. })) if id == exited_id));
        assert!(rx.try_recv().is_err());

        bulk_stop(&mut app);
        assert!(matches!(rx.try_recv(), Ok(Command::Docker(DockerCommand::Stop { id, .. })) if id == running_id));
        assert!(rx.try_recv().is_err());

        bulk_remove(&mut app);
        let confirm = app.confirm.as_ref().expect("bulk remove asks");
        assert!(confirm.title.contains("2 containers"));
    }

    #[test]
    fn rename_dialog_validates_and_sends_command() {
        let (tx, rx) = channel();
        let mut app = demo::app(Backend::Channel(tx));
        while rx.try_recv().is_ok() {}
        let id = app.docker.containers[0].id.clone();
        open_rename(&mut app, &id);
        // Same name should error
        dialogs::submit_rename(&mut app);
        assert!(app.pages.containers.rename.is_some());
        assert!(rx.try_recv().is_err());

        // Valid new name submits
        app.pages.containers.rename.as_mut().expect("open").name.replace_text_recorded("renamed-cache");
        dialogs::submit_rename(&mut app);
        assert!(app.pages.containers.rename.is_none());
        assert!(matches!(rx.try_recv(), Ok(Command::Docker(DockerCommand::Rename { name, .. })) if name == "renamed-cache"));
    }
}
