//! Resources of the selected AppHost: nested table, interactive dependency graph, and inspector.

pub mod graph;
mod inspector;
pub mod layout;

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};

use innovate_core::aspire::{Condition, Relationship, Resource, ResourceCommand, ResourceHealth};
use innovate_core::{AspireCommand, format};
use rune::{Align, El, Icon, PointerPress, TextEdit, Tx, el, icon, row, text};
use rune_kit::{
    Cell, Kit, Link, MenuItem, SegmentedControl, Select, SelectAppearance, SelectOption, SelectState, SortDir, Switch, Table, TableColumn,
    TableRowNesting, TableState, context_menu, natural_cmp,
};

use crate::app::{App, Route};
use crate::icons;
use crate::pages::{console, containers, logs, metrics, traces};
use crate::ui::dialogs::Confirm;
use crate::ui::{PageView, Ui, widgets};

use layout::{Camera, GraphLayout};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Table,
    Graph,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StateFilter {
    #[default]
    All,
    Healthy,
    Issues,
    Pending,
    Idle,
}

impl StateFilter {
    pub fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Healthy => "healthy",
            Self::Issues => "issues",
            Self::Pending => "pending",
            Self::Idle => "idle",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "healthy" => Self::Healthy,
            "issues" => Self::Issues,
            "pending" => Self::Pending,
            "idle" => Self::Idle,
            _ => Self::All,
        }
    }

    fn matches(self, c: Condition) -> bool {
        match self {
            Self::All => true,
            Self::Healthy => c == Condition::Healthy,
            Self::Issues => matches!(c, Condition::Failed | Condition::Degraded),
            Self::Pending => c == Condition::Pending,
            Self::Idle => c == Condition::Idle,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableRowEntry {
    /// Index into `app.aspire.resources`.
    pub index: usize,
    pub depth: u32,
    /// `None` for leaf rows, `Some(open)` for rows with visible children.
    pub open: Option<bool>,
}

/// A resource's name, display name and relationships: all that the graph's layout depends on.
type GraphInput = (String, String, Vec<Relationship>);

pub struct State {
    pub mode: Mode,
    pub table: TableState,
    pub query: TextEdit,
    pub state_filter: StateFilter,
    pub state_select: SelectState,
    /// Empty string means "All types".
    pub kind_filter: String,
    pub kind_select: SelectState,
    /// Resource names whose children are collapsed in the table.
    pub collapsed: HashSet<String>,
    /// Selected resource (`Resource::name`) shown in the inspector.
    pub open: Option<String>,
    /// Resource hovered in the graph view.
    pub hovered: Option<String>,
    /// Context menu target `(resource name, press position)`.
    menu: Option<(String, PointerPress)>,
    /// Flattened tree rows for the table.
    pub rows: Vec<TableRowEntry>,
    /// Cached layered layout for the filtered graph, and what it was built from.
    pub graph_layout: GraphLayout,
    graph_inputs: Vec<GraphInput>,
    pub graph_camera: Camera,
    pub graph_auto_fit: bool,
    pub graph_viewport: [f32; 2],
    pub graph_panning: bool,
}

impl Default for State {
    fn default() -> Self {
        let mut table = TableState::new();
        table.set_sort("name", SortDir::Ascending);
        Self {
            mode: Mode::Table,
            table,
            query: TextEdit::new(""),
            state_filter: StateFilter::All,
            state_select: SelectState::default(),
            kind_filter: String::new(),
            kind_select: SelectState::default(),
            collapsed: HashSet::new(),
            open: None,
            hovered: None,
            menu: None,
            rows: Vec::new(),
            graph_layout: GraphLayout::default(),
            graph_inputs: Vec::new(),
            graph_camera: Camera::default(),
            graph_auto_fit: true,
            graph_viewport: [0.0, 0.0],
            graph_panning: false,
        }
    }
}

/// Opens a resource's details from anywhere in the app.
pub fn show(app: &mut App, name: &str) {
    let resolved = resolve_resource(&app.aspire.resources, name);
    let target_name = resolved.map_or_else(|| name.to_owned(), |r| r.name.clone());
    if let Some((hidden, parameter)) = resolved.filter(|r| !app.settings.shows(r)).map(|r| (r.hidden, r.is_parameter())) {
        app.update_settings(|s| {
            s.show_hidden_resources |= hidden;
            s.show_parameters |= parameter;
        });
    }
    let page = &mut app.pages.resources;
    page.state_filter = StateFilter::All;
    page.kind_filter.clear();
    page.query.replace_text_recorded("");
    page.open = Some(target_name.clone());
    page.table.select(target_name);
    app.navigate(Route::Resources);
}

pub fn sync(app: &mut App) {
    let settings = &app.settings;
    let resources = &app.aspire.resources;
    let page = &mut app.pages.resources;

    if !page.kind_filter.is_empty() && !resources.iter().any(|r| r.kind == page.kind_filter && settings.shows(r)) {
        page.kind_filter.clear();
    }

    let query = page.query.text.trim().to_lowercase();
    let matching: Vec<usize> = (0..resources.len())
        .filter(|&i| {
            let r = &resources[i];
            if !settings.shows(r) {
                return false;
            }
            if !page.state_filter.matches(r.condition()) {
                return false;
            }
            if !page.kind_filter.is_empty() && r.kind != page.kind_filter {
                return false;
            }
            query.is_empty() || matches_query(r, &query)
        })
        .collect();

    let sort = page.table.sort().map(|(col, dir)| (col.to_owned(), dir));
    page.rows = build_nested_rows(resources, &matching, &page.collapsed, sort.as_ref().map(|(c, d)| (c.as_str(), *d)));

    let graph_resources: Vec<&Resource> = matching.iter().map(|&i| &resources[i]).collect();
    // Laying out is far dearer than comparing, and this runs on every tick.
    let inputs = graph_resources.iter().map(|r| (r.name.clone(), r.display_name.clone(), r.relationships.clone())).collect();
    if page.graph_inputs != inputs {
        page.graph_layout = graph::build_layout_for_resources(&graph_resources);
        page.graph_inputs = inputs;
        if page.graph_auto_fit && page.graph_viewport[0] > 0.0 && page.graph_viewport[1] > 0.0 {
            page.graph_camera =
                layout::fit_camera(page.graph_layout.width, page.graph_layout.height, page.graph_viewport[0], page.graph_viewport[1], 32.0);
        }
    }

    if page.open.as_ref().is_some_and(|name| app.aspire.resource(name).is_none()) {
        page.open = None;
    }
    if page.hovered.as_ref().is_some_and(|name| app.aspire.resource(name).is_none()) {
        page.hovered = None;
    }
}

/// Resolves a relationship target against `Resource::name`, falling back to `display_name`.
pub fn resolve_resource<'a>(resources: &'a [Resource], target: &str) -> Option<&'a Resource> {
    resources
        .iter()
        .find(|r| r.name == target)
        .or_else(|| resources.iter().find(|r| r.display_name == target))
        .or_else(|| resources.iter().find(|r| r.name.eq_ignore_ascii_case(target) || r.display_name.eq_ignore_ascii_case(target)))
}

pub fn resolve_resource_index(resources: &[&Resource], target: &str) -> Option<usize> {
    resources
        .iter()
        .position(|r| r.name == target)
        .or_else(|| resources.iter().position(|r| r.display_name == target))
        .or_else(|| resources.iter().position(|r| r.name.eq_ignore_ascii_case(target) || r.display_name.eq_ignore_ascii_case(target)))
}

fn matches_query(r: &Resource, query: &str) -> bool {
    [r.name.as_str(), r.display_name.as_str(), r.kind.as_str(), r.source.as_str(), r.state.as_str()]
        .iter()
        .any(|f| f.to_lowercase().contains(query))
        || r.urls.iter().any(|u| u.url.to_lowercase().contains(query))
}

/// Builds flattened tree rows respecting `Parent` relationships while preventing cycles.
pub fn build_nested_rows(
    resources: &[Resource],
    matching: &[usize],
    collapsed: &HashSet<String>,
    sort: Option<(&str, SortDir)>,
) -> Vec<TableRowEntry> {
    let allowed: HashSet<usize> = matching.iter().copied().collect();
    let mut parent_of: Vec<Option<usize>> = vec![None; resources.len()];
    for &i in matching {
        let r = &resources[i];
        if let Some(rel) = r.relationships.iter().find(|rel| rel.kind.eq_ignore_ascii_case("Parent"))
            && let Some(p_idx) = resources
                .iter()
                .position(|cand| cand.name == rel.resource)
                .or_else(|| resources.iter().position(|cand| cand.display_name == rel.resource))
            && p_idx != i
            && allowed.contains(&p_idx)
        {
            parent_of[i] = Some(p_idx);
        }
    }

    // Break any accidental parent cycle so every matching resource still appears.
    for &i in matching {
        let mut cursor = parent_of[i];
        let mut seen = HashSet::from([i]);
        while let Some(p) = cursor {
            if !seen.insert(p) {
                parent_of[i] = None;
                break;
            }
            cursor = parent_of[p];
        }
    }

    let mut children: Vec<Vec<usize>> = vec![Vec::new(); resources.len()];
    let mut roots: Vec<usize> = Vec::new();
    for &i in matching {
        match parent_of[i] {
            Some(p) => children[p].push(i),
            None => roots.push(i),
        }
    }

    let sort_slice = |slice: &mut [usize]| {
        if let Some((col, dir)) = sort {
            slice.sort_by(|&a, &b| {
                let (ra, rb) = (&resources[a], &resources[b]);
                dir.apply(compare_resources(ra, rb, col))
                    .then_with(|| natural_cmp(&ra.display_name, &rb.display_name))
                    .then_with(|| natural_cmp(&ra.name, &rb.name))
            });
        } else {
            slice.sort_by(|&a, &b| natural_cmp(&resources[a].display_name, &resources[b].display_name));
        }
    };

    sort_slice(&mut roots);
    for kids in &mut children {
        sort_slice(kids);
    }

    let mut out = Vec::with_capacity(matching.len());
    fn visit(
        idx: usize,
        depth: u32,
        resources: &[Resource],
        children: &[Vec<usize>],
        collapsed: &HashSet<String>,
        out: &mut Vec<TableRowEntry>,
    ) {
        let has_kids = !children[idx].is_empty();
        let open = has_kids.then(|| !collapsed.contains(&resources[idx].name));
        out.push(TableRowEntry { index: idx, depth, open });
        if open == Some(true) {
            for &kid in &children[idx] {
                visit(kid, depth + 1, resources, children, collapsed, out);
            }
        }
    }
    for root in roots {
        visit(root, 0, resources, &children, collapsed, &mut out);
    }
    out
}

fn compare_resources(a: &Resource, b: &Resource, column: &str) -> Ordering {
    match column {
        "state" => a.condition().cmp(&b.condition()).then_with(|| natural_cmp(&a.state, &b.state)),
        "started" => b.started.cmp(&a.started),
        "source" => natural_cmp(&a.source, &b.source),
        _ => natural_cmp(&a.display_name, &b.display_name),
    }
}

pub fn condition_label(r: &Resource) -> String {
    match (r.state.as_str(), r.health, r.exit_code) {
        ("Running" | "Active", Some(ResourceHealth::Unhealthy), _) => "Unhealthy".to_owned(),
        ("Running" | "Active", Some(ResourceHealth::Degraded), _) => "Degraded".to_owned(),
        ("Exited" | "Finished" | "Stopped", _, Some(code)) if code != 0 => format!("Exited ({code})"),
        ("", _, _) => "Not started".to_owned(),
        ("ValueMissing", _, _) => "Needs a value".to_owned(),
        (state, _, _) => state.to_owned(),
    }
}

pub fn resource_icon(r: &Resource) -> &'static Icon {
    let kind = r.kind.to_ascii_lowercase();
    if kind.contains("container") {
        &icons::CONTAINERS
    } else if kind.contains("database") || kind.contains("postgres") || kind.contains("redis") || kind.contains("sql") {
        &icons::VOLUMES
    } else if kind.contains("executable") {
        &icons::CONSOLE
    } else if kind.contains("parameter") {
        &icons::KEY
    } else {
        &icons::RESOURCES
    }
}

pub fn command_icon(name: &str) -> &'static Icon {
    let lower = name.to_ascii_lowercase();
    if lower.contains("start") && !lower.contains("restart") {
        &icons::PLAY
    } else if lower.contains("stop") || lower.contains("kill") {
        &icons::STOP
    } else if lower.contains("restart") || lower.contains("reload") {
        &icons::RESTART
    } else if lower.contains("delete")
        || lower.contains("remove")
        || lower.contains("clear")
        || lower.contains("reset")
        || lower.contains("purge")
    {
        &icons::TRASH
    } else {
        &icons::ARROW_RIGHT
    }
}

/// Identifies destructive resource commands that must confirm before running.
pub fn is_destructive_command(cmd: &ResourceCommand) -> bool {
    let hay = format!("{} {} {}", cmd.name, cmd.display_name, cmd.description).to_ascii_lowercase();
    ["delete", "remove", "destroy", "drop", "purge", "reset", "clear", "wipe", "kill", "erase", "truncate"]
        .iter()
        .any(|word| hay.contains(word))
}

pub fn run_command(app: &mut App, resource_name: &str, cmd: &ResourceCommand) {
    if !cmd.enabled || app.busy(resource_name).is_some() {
        return;
    }
    let Some(path) = app.aspire.selected.clone() else { return };
    let display = app.aspire.resource(resource_name).map_or_else(|| resource_name.to_owned(), |r| r.display_name.clone());
    let res_owned = resource_name.to_owned();
    let cmd_name = cmd.name.clone();
    let cmd_title = cmd.display_name.clone();

    if is_destructive_command(cmd) {
        let body = if cmd.description.trim().is_empty() {
            format!("Run \"{cmd_title}\" on {display}? This may erase data or interrupt active work.")
        } else {
            cmd.description.clone()
        };
        let confirm = Confirm::new(format!("{cmd_title} {display}?"), body, "Run", move |s, _| {
            let path = path.clone();
            let resource = res_owned.clone();
            let command = cmd_name.clone();
            s.start(resource.clone(), format!("{cmd_title} {display}"), |op| AspireCommand::Resource { op, path, resource, command });
        });
        return app.ask(confirm);
    }

    app.start(res_owned.clone(), format!("{cmd_title} {display}"), |op| AspireCommand::Resource {
        op,
        path,
        resource: res_owned,
        command: cmd_name,
    });
}

// View

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let page = &app.pages.resources;

    let room = ui.room(app, page.open.is_some());
    let mode_toggle = if room >= 300.0 {
        SegmentedControl::new(&["Table", "Graph"], Some(page.mode as usize))
            .label("View")
            .on_pick(|s: &mut App, i, _| {
                s.pages.resources.mode = if i == 1 { Mode::Graph } else { Mode::Table };
                s.changed();
            })
            .build(k)
            .key("resources-mode")
    } else {
        let (glyph, help, next) = match page.mode {
            Mode::Table => (&icons::GRAPH, "Switch to graph view", Mode::Graph),
            Mode::Graph => (&icons::TABLE, "Switch to table view", Mode::Table),
        };
        widgets::icon_button(k, glyph, help, move |s: &mut App| {
            s.pages.resources.mode = next;
            s.changed();
        })
        .key("resources-mode")
    };
    let subtitle = if room >= 340.0 { page_subtitle(app) } else { String::new() };
    let gated = widgets::aspire_gate(app, k);

    if let Some(gate) = gated {
        let mut page_view = PageView::new(Route::Resources.title(), gate).action(mode_toggle);
        if !subtitle.is_empty() {
            page_view = page_view.subtitle(subtitle);
        }
        return page_view;
    }

    let filters = filter_bar(app, ui);
    let visible_total = app.aspire.resources.iter().filter(|r| app.settings.shows(r)).count();
    let body = if visible_total == 0 {
        widgets::empty(k, &icons::RESOURCES, "No resources yet", "Resources appear here as soon as the AppHost starts them.", None)
    } else if page.rows.is_empty() {
        widgets::empty(k, &icons::SEARCH, "Nothing matches", "Try clearing a filter or searching for another resource.", None)
    } else {
        match page.mode {
            Mode::Table => table_view(app, ui),
            Mode::Graph => graph::view(app, ui),
        }
    };

    let mut page_view =
        PageView::new(Route::Resources.title(), body).action(mode_toggle).filters(filters).inspector(inspector::view(app, k));
    if !subtitle.is_empty() {
        page_view = page_view.subtitle(subtitle);
    }
    page_view
}

fn page_subtitle(app: &App) -> String {
    let Some(host) = app.aspire.selected_host() else { return String::new() };
    let visible = app.aspire.resources.iter().filter(|r| app.settings.shows(r)).count();
    let healthy = app.aspire.resources.iter().filter(|r| app.settings.shows(r) && r.condition() == Condition::Healthy).count();
    if visible == 0 { host.name().to_owned() } else { format!("{} · {healthy} healthy of {visible}", host.name()) }
}

fn filter_bar(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let page = &app.pages.resources;
    let room = ui.room(app, page.open.is_some());
    let search_w = if room < 560.0 {
        160.0
    } else if room < 720.0 {
        200.0
    } else {
        240.0
    };

    let search = rune_kit::TextInput::new(&page.query)
        .label("Filter resources")
        .placeholder("Filter resources")
        .leading_icon(&icons::SEARCH)
        .width(Some(search_w))
        .on_edit(|s: &mut App| &mut s.pages.resources.query)
        .on_change(|s: &mut App, _| s.changed())
        .on_key(|s: &mut App, event, _| {
            let clear = event.key == rune::Key::Escape && !s.pages.resources.query.text.is_empty();
            if clear {
                s.pages.resources.query.replace_text_recorded("");
                s.changed();
            }
            clear
        })
        .build(k)
        .key("resources-search");

    let state_options = [
        SelectOption::new("all", "All states"),
        SelectOption::new("healthy", "Healthy"),
        SelectOption::new("issues", "Issues"),
        SelectOption::new("pending", "Pending"),
        SelectOption::new("idle", "Idle"),
    ];
    let state_picker = Select::options("resources-state", state_options)
        .label("Filter by state")
        .appearance(SelectAppearance::Field)
        .width(108.0)
        .current(Some(page.state_filter.id()))
        .open_state(&page.state_select, |s: &mut App| &mut s.pages.resources.state_select)
        .on_choose(|s: &mut App, id, _| {
            s.pages.resources.state_filter = StateFilter::from_id(id);
            s.changed();
        })
        .build(k, &mut ui.layer)
        .key("filter-state");

    let mut kinds: BTreeSet<&str> = BTreeSet::new();
    for r in app.aspire.resources.iter().filter(|r| app.settings.shows(r)) {
        if !r.kind.is_empty() {
            kinds.insert(r.kind.as_str());
        }
    }
    let mut kind_options = vec![SelectOption::new("", "All types")];
    for kind in kinds {
        let label = kind.strip_suffix("Resource").unwrap_or(kind);
        kind_options.push(SelectOption::new(kind, label));
    }
    let kind_picker = Select::options("resources-kind", kind_options)
        .label("Filter by type")
        .appearance(SelectAppearance::Field)
        .width(116.0)
        .current(Some(page.kind_filter.as_str()))
        .open_state(&page.kind_select, |s: &mut App| &mut s.pages.resources.kind_select)
        .on_choose(|s: &mut App, id, _| {
            s.pages.resources.kind_filter = id.to_owned();
            s.changed();
        })
        .build(k, &mut ui.layer)
        .key("filter-kind");

    let hidden_count = app.aspire.resources.iter().filter(|r| r.hidden).count();
    let hidden_label = if hidden_count > 0 { format!("Hidden ({hidden_count})") } else { "Hidden".to_owned() };
    let hidden_switch = Switch::new(app.settings.show_hidden_resources)
        .key("filter-hidden")
        .label(hidden_label)
        .on_toggle(|s: &mut App| s.update_settings(|cfg| cfg.show_hidden_resources = !cfg.show_hidden_resources))
        .build(k);

    let parameters = app.aspire.resources.iter().filter(|r| r.is_parameter() && !r.hidden).count();
    let parameter_switch = (parameters > 0).then(|| {
        Switch::new(app.settings.show_parameters)
            .key("filter-parameters")
            .label(format!("Parameters ({parameters})"))
            .on_toggle(|s: &mut App| s.update_settings(|cfg| cfg.show_parameters = !cfg.show_parameters))
            .build(k)
    });

    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(search)
        .child(state_picker)
        .child(kind_picker)
        .child(el().grow(1.0))
        .child(row().gap(16.0).center_y().children(parameter_switch).child(hidden_switch))
}

fn table_view(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let cells = k.clone();
    let room = ui.room(app, app.pages.resources.open.is_some());

    let table = Table::new(
        |s: &App| &s.pages.resources.table,
        |s: &mut App| &mut s.pages.resources.table,
        |s: &App| s.pages.resources.rows.len(),
        |s: &App, i| Cow::Borrowed(at(s, i).map_or("", |r| r.name.as_str())),
    )
    .name("Resources")
    .column(TableColumn::new("name", "Name").flex(1.9).min(108.0).sortable())
    .column(TableColumn::new("state", "State").width(114.0).min(88.0).sortable());

    let table = if room >= 520.0 {
        table.column(TableColumn::new("started", "Started").width(86.0).min(68.0).align(Align::End).sortable())
    } else {
        table
    };
    let table = if room >= 740.0 { table.column(TableColumn::new("source", "Source").flex(1.3).min(110.0).sortable()) } else { table };
    let table = if room >= 630.0 { table.column(TableColumn::new("urls", "URLs").flex(1.5).min(140.0)) } else { table };
    let table =
        if room >= 380.0 { table.column(TableColumn::new("actions", "Actions").width(114.0).min(96.0).align(Align::End)) } else { table };
    let table = table
        .row_nesting(|s: &App, i| {
            s.pages
                .resources
                .rows
                .get(i)
                .map_or_else(|| TableRowNesting::new(0, None), |entry| TableRowNesting::new(entry.depth, entry.open))
        })
        .tree_column("name")
        .on_toggle(|s: &mut App, id, open, _| {
            if open {
                s.pages.resources.collapsed.remove(id);
            } else {
                s.pages.resources.collapsed.insert(id.to_owned());
            }
            s.changed();
        })
        .cell(move |s: &App, i, column| at(s, i).map_or_else(|| Cell::text(""), |r| cell(s, r, column, &cells)))
        .row(|s: &App, i, el| {
            let Some(name) = at(s, i).map(|r| r.name.clone()) else { return el };
            el.on_secondary_press(move |s: &mut App, press, _| {
                s.pages.resources.table.select(name.clone());
                s.pages.resources.menu = Some((name.clone(), press));
            })
        })
        .on_sort(|s: &mut App, _, _, _| s.changed())
        .on_select(|s: &mut App, id, _| {
            s.pages.resources.open = Some(id.to_owned());
            s.changed();
        })
        .build(app, k);

    row_menu(app, ui, table)
}

fn at(app: &App, row_idx: usize) -> Option<&Resource> {
    let entry = app.pages.resources.rows.get(row_idx)?;
    app.aspire.resources.get(entry.index)
}

fn cell(app: &App, r: &Resource, column: &str, k: &Kit) -> Cell {
    match column {
        "name" => {
            let mut line = row()
                .gap(7.0)
                .center_y()
                .min_w(0.0)
                .child(icon(resource_icon(r), 13.0).color(k.c.icon_muted))
                .child(text(r.display_name.clone()).font(k.ty.text_small_medium).color(k.c.text_base).truncate().shrink().min_w(0.0));
            if r.hidden {
                line = line.child(widgets::badge(k, "Hidden"));
            }
            Cell::el(line)
        }
        "state" => Cell::el(match app.busy(&r.name) {
            Some(op) => widgets::busy(k, op.op.title.split(' ').next().unwrap_or_default()),
            None => widgets::status(k, r.condition().into(), condition_label(r)),
        }),
        "started" => Cell::text(r.started.map_or_else(|| "—".to_owned(), |at| format::ago(at, app.now))).muted(),
        "source" => {
            if r.source.is_empty() {
                Cell::text("—").muted()
            } else {
                Cell::text(r.source.clone()).muted()
            }
        }
        "urls" => url_cell(r, k),
        _ => actions_cell(app, r, k),
    }
}

fn url_cell(r: &Resource, k: &Kit) -> Cell {
    let Some(primary) = r.urls.iter().find(|u| u.is_web()).or_else(|| r.urls.first()) else {
        return Cell::text("—").muted();
    };
    let extra = r.urls.len().saturating_sub(1);
    let main = if primary.is_web() {
        let target = primary.url.clone();
        let short = primary.url.strip_prefix("https://").or_else(|| primary.url.strip_prefix("http://")).unwrap_or(&primary.url);
        Link::new(short.to_owned())
            .font(k.ty.mono)
            .truncate()
            .on_press(move |s: &mut App, tx: &mut Tx| s.open_url(&target, tx))
            .build(k)
            .shrink()
            .min_w(0.0)
    } else {
        text(primary.url.clone()).font(k.ty.mono).color(k.c.text_muted).truncate().shrink().min_w(0.0)
    };
    let mut cell_row = row().gap(6.0).pr(6.0).center_y().min_w(0.0).child(main);
    if extra > 0 {
        cell_row = cell_row.child(widgets::badge(k, format!("+{extra}")));
    }
    Cell::el(cell_row)
}

fn actions_cell(app: &App, r: &Resource, k: &Kit) -> Cell {
    let is_busy = app.busy(&r.name).is_some();
    let mut group = row().gap(2.0).center_y().justify_end();

    // Primary toggle: Start when stopped, Stop when running.
    if let Some(cmd) = r.commands.iter().find(|c| c.enabled && matches!(c.name.as_str(), "start" | "stop")) {
        let res_name = r.name.clone();
        let command = cmd.clone();
        let btn = rune_kit::IconButton::new(command_icon(&cmd.name))
            .variant(rune_kit::IconButtonVariant::GhostMuted)
            .label(cmd.display_name.clone())
            .help(cmd.display_name.clone())
            .disabled(is_busy)
            .on_press(move |s: &mut App| run_command(s, &res_name, &command))
            .build(k);
        group = group.child(btn);
    }

    if let Some(cmd) = r.commands.iter().find(|c| c.enabled && c.name == "restart") {
        let res_name = r.name.clone();
        let command = cmd.clone();
        let btn = rune_kit::IconButton::new(&icons::RESTART)
            .variant(rune_kit::IconButtonVariant::GhostMuted)
            .label("Restart")
            .help("Restart")
            .disabled(is_busy)
            .on_press(move |s: &mut App| run_command(s, &res_name, &command))
            .build(k);
        group = group.child(btn);
    }

    let console_name = r.name.clone();
    group = group.child(widgets::icon_button(k, &icons::CONSOLE, "Open console", move |s: &mut App| {
        console::show_for_resource(s, &console_name);
    }));

    let menu_name = r.name.clone();
    let more = rune_kit::IconButton::new(&icons::MORE)
        .variant(rune_kit::IconButtonVariant::GhostMuted)
        .label("More actions")
        .help("More actions")
        .on_press(move |s: &mut App| {
            s.pages.resources.open = Some(menu_name.clone());
            s.pages.resources.table.select(menu_name.clone());
            s.changed();
        })
        .build(k);
    group = group.child(more);

    Cell::el(group)
}

fn row_menu(app: &App, ui: &mut Ui, table: El) -> El {
    let target = app.pages.resources.menu.as_ref();
    let resource = target.and_then(|(name, _)| app.aspire.resource(name));
    let mut menu =
        context_menu("resource-menu", table, target.map(|(_, press)| *press)).on_close(|s: &mut App| s.pages.resources.menu = None);

    if let Some(r) = resource {
        let is_busy = app.busy(&r.name).is_some();
        for cmd in &r.commands {
            let res_name = r.name.clone();
            let command = cmd.clone();
            let danger = is_destructive_command(cmd);
            let mut item = MenuItem::new(cmd.display_name.clone()).icon(command_icon(&cmd.name)).danger(danger);
            if cmd.enabled && !is_busy {
                item = item.on_select(move |s: &mut App| {
                    s.pages.resources.menu = None;
                    run_command(s, &res_name, &command);
                });
            } else {
                item = item.disabled(true);
            }
            menu = menu.item(item);
        }

        let name_console = r.name.clone();
        let name_logs = r.name.clone();
        let name_traces = r.name.clone();
        let name_metrics = r.name.clone();
        menu = menu
            .separator()
            .item(MenuItem::new("Console").icon(&icons::CONSOLE).on_select(move |s: &mut App| {
                s.pages.resources.menu = None;
                console::show_for_resource(s, &name_console);
            }))
            .item(MenuItem::new("Structured logs").icon(&icons::LOGS).on_select(move |s: &mut App| {
                s.pages.resources.menu = None;
                logs::show_for_resource(s, &name_logs);
            }))
            .item(MenuItem::new("Traces").icon(&icons::TRACES).on_select(move |s: &mut App| {
                s.pages.resources.menu = None;
                traces::show_for_resource(s, &name_traces);
            }))
            .item(MenuItem::new("Metrics").icon(&icons::METRICS).on_select(move |s: &mut App| {
                s.pages.resources.menu = None;
                metrics::show_for_resource(s, &name_metrics);
            }));

        if let Some(cid) = r.container_id().map(ToOwned::to_owned) {
            menu = menu.item(MenuItem::new("View container").icon(&icons::CONTAINERS).on_select(move |s: &mut App| {
                s.pages.resources.menu = None;
                containers::show(s, &cid, containers::Tab::Details);
            }));
        }

        let copy_name = r.name.clone();
        menu = menu.separator().item(MenuItem::new("Copy resource name").icon(&icons::COPY).on_select_tx(move |s: &mut App, tx| {
            s.pages.resources.menu = None;
            s.copy(copy_name.clone(), "resource name", tx);
        }));
    }

    menu.build(ui.k, &mut ui.layer)
}

#[cfg(test)]
mod tests {
    use innovate_core::aspire::Relationship;

    use super::*;
    use crate::backend::Backend;
    use crate::demo;

    #[test]
    fn nests_children_under_parent_and_toggles_collapse() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Resources);

        let rows = &app.pages.resources.rows;
        let pg_pos = rows.iter().position(|r| app.aspire.resources[r.index].display_name == "postgres").expect("postgres row");
        let db_pos = rows.iter().position(|r| app.aspire.resources[r.index].display_name == "shopdb").expect("shopdb row");
        assert_eq!(rows[pg_pos].depth, 0);
        assert_eq!(rows[pg_pos].open, Some(true));
        assert_eq!(db_pos, pg_pos + 1);
        assert_eq!(rows[db_pos].depth, 1);

        let pg_name = app.aspire.resources[rows[pg_pos].index].name.clone();
        app.pages.resources.collapsed.insert(pg_name);
        app.changed();
        assert!(app.pages.resources.rows.iter().all(|r| app.aspire.resources[r.index].display_name != "shopdb"));
    }

    #[test]
    fn filters_by_hidden_state_kind_and_query() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Resources);
        let default_count = app.pages.resources.rows.len();
        assert!(app.pages.resources.rows.iter().all(|r| !app.aspire.resources[r.index].hidden));

        app.settings.show_hidden_resources = true;
        app.changed();
        assert_eq!(app.pages.resources.rows.len(), default_count + 1);

        app.pages.resources.state_filter = StateFilter::Issues;
        app.changed();
        assert!(
            app.pages
                .resources
                .rows
                .iter()
                .all(|r| matches!(app.aspire.resources[r.index].condition(), Condition::Failed | Condition::Degraded))
        );

        app.pages.resources.state_filter = StateFilter::All;
        app.pages.resources.kind_filter = "Container".into();
        app.changed();
        assert!(app.pages.resources.rows.iter().all(|r| app.aspire.resources[r.index].kind == "Container"));
    }

    #[test]
    fn parameters_stay_out_of_the_way_until_asked_for_or_missing_a_value() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Resources);
        let listed = |app: &App, name: &str| app.pages.resources.rows.iter().any(|r| app.aspire.resources[r.index].name == name);
        let without = app.pages.resources.rows.len();
        assert!(!listed(&app, "postgres-password"));

        app.aspire.resources.iter_mut().find(|r| r.name == "postgres-password").expect("parameter").state = "ValueMissing".into();
        app.changed();
        assert!(listed(&app, "postgres-password"), "the AppHost is waiting for it");
        assert_eq!(app.pages.resources.rows.len(), without + 1);

        show(&mut app, "stripe-api-key");
        assert!(app.settings.show_parameters && !app.settings.show_hidden_resources);
        assert!(listed(&app, "stripe-api-key"));
    }

    #[test]
    fn parent_cycles_do_not_drop_rows() {
        let res = vec![
            Resource {
                name: "a".into(),
                display_name: "a".into(),
                relationships: vec![Relationship { kind: "Parent".into(), resource: "b".into() }],
                ..Resource::default()
            },
            Resource {
                name: "b".into(),
                display_name: "b".into(),
                relationships: vec![Relationship { kind: "Parent".into(), resource: "a".into() }],
                ..Resource::default()
            },
        ];
        let rows = build_nested_rows(&res, &[0, 1], &HashSet::new(), None);
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn destructive_commands_ask_before_running() {
        let mut app = demo::app(Backend::Null);
        let cmd = ResourceCommand {
            name: "clear-cache".into(),
            display_name: "Clear cache".into(),
            description: "Removes every key from Redis.".into(),
            enabled: true,
        };
        assert!(is_destructive_command(&cmd));
        run_command(&mut app, "cache-ybrunmvh", &cmd);
        assert!(app.confirm.is_some());

        let safe = ResourceCommand {
            name: "restart".into(),
            display_name: "Restart".into(),
            description: "Restart the resource".into(),
            enabled: true,
        };
        assert!(!is_destructive_command(&safe));
    }

    #[test]
    fn show_opens_target_and_reveals_hidden_resource() {
        let mut app = demo::app(Backend::Null);
        show(&mut app, "aspire-dashboard");
        assert_eq!(app.route, Route::Resources);
        assert!(app.settings.show_hidden_resources);
        assert_eq!(app.pages.resources.open.as_deref(), Some("aspire-dashboard"));
    }
}
