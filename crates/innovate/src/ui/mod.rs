//! The window: sidebar, toolbar, page and inspector, with dialogs and toasts above them.

pub mod chart;
pub mod dialogs;
pub mod palette;
pub mod toasts;
pub mod widgets;

use innovate_core::aspire::AppHostState;
use innovate_core::docker::EngineStatus;
use innovate_core::{AspireCommand, DockerCommand};
use rune::{Cx, El, KeyEvent, Tx, col, el, icon, row, text};
use rune_kit::shell::{self, Sidebar, SidebarRow, SidebarSection, SidebarToggle, SplitView, Toolbar};
use rune_kit::{Kit, Menu, MenuItem};

use crate::app::{App, Route, app_host_name};
use crate::theme::{self, Tone};
use crate::{icons, pages};

/// What a page needs to draw itself.
pub struct Ui<'a> {
    pub k: &'a Kit,
    /// Overlays, drawn above the page: menus and dialogs push theirs here.
    pub layer: Vec<El>,
    /// The window's width in points.
    pub width: f32,
}

impl Ui<'_> {
    /// How wide the page's panel is, for choosing which columns to show. `inspected` says whether
    /// the page is also showing its inspector.
    pub fn room(&self, app: &App, inspected: bool) -> f32 {
        let pane = |state: &shell::PaneState| if state.is_open() { state.width() } else { 0.0 };
        self.width - pane(&app.sidebar) - if inspected { pane(&app.inspector) } else { 0.0 } - 16.0
    }
}

/// What a page gives the shell to lay out.
pub struct PageView {
    pub title: String,
    /// A short, muted line beside the title: a count, or the AppHost being shown.
    pub subtitle: Option<String>,
    /// Buttons at the toolbar's end, the primary one last.
    pub actions: Vec<El>,
    /// Search and filters, in a band under the toolbar.
    pub filters: Option<El>,
    /// Fills the rest of the panel, and scrolls itself.
    pub body: El,
    /// Details of whatever is selected, in a resizable pane on the right.
    pub inspector: Option<El>,
}

impl PageView {
    pub fn new(title: impl Into<String>, body: El) -> Self {
        Self { title: title.into(), subtitle: None, actions: Vec::new(), filters: None, body, inspector: None }
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn action(mut self, action: El) -> Self {
        self.actions.push(action);
        self
    }

    pub fn filters(mut self, filters: El) -> Self {
        self.filters = Some(filters);
        self
    }

    pub fn inspector(mut self, inspector: Option<El>) -> Self {
        self.inspector = inspector;
        self
    }
}

/// A fixed column of icons keeps every sidebar label on one line.
const ROW_HEIGHT: f32 = 30.0;

pub fn view(app: &App, cx: &mut Cx<App>) -> El {
    let k = theme::kit(cx.system_dark());
    let mut ui = Ui { k: &k, layer: Vec::new(), width: cx.window_size().0 };
    let page = pages::view(app, &mut ui);
    let sidebar = sidebar(app, &mut ui);
    dialogs::confirm(app, &mut ui);
    dialogs::export_telemetry(app, &mut ui);
    palette::view(app, &mut ui);
    toasts::view(app, &mut ui);

    let mut title =
        row().gap(8.0).center_y().min_w(0.0).child(text(page.title).key("page-title").font(k.ty.ui_medium).color(k.c.text_base));
    if let Some(subtitle) = page.subtitle {
        title = title.child(text(subtitle).key("page-subtitle").font(k.ty.ui).color(k.c.text_muted).truncate().shrink().min_w(0.0));
    }
    let toolbar = page.actions.into_iter().fold(Toolbar::new().leading(title), Toolbar::trailing);

    let mut main = col().key("page").w_full().h_full().min_h(0.0);
    if let Some(filters) = page.filters {
        main = main.child(
            row()
                .key("filters")
                .w_full()
                .px(12.0)
                .py(8.0)
                .gap(8.0)
                .center_y()
                .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
                .child(filters),
        );
    }
    main = main.child(page.body.grow(1.0).min_h(0.0).w_full());

    let mut split = SplitView::new(main)
        .sidebar(&app.sidebar, |s: &mut App| &mut s.sidebar, sidebar)
        .toolbar(toolbar)
        .titlebar_inset(cx.titlebar_inset())
        .frame_inset(8.0)
        .toolbar_in_panel()
        .sidebar_padding(12.0, 10.0)
        .sidebar_toggle(SidebarToggle::new().edge(16.0).past_lights(12.0))
        .reduced_motion(cx.is_reduced_motion());
    if let Some(inspector) = page.inspector {
        split = split.inspector(&app.inspector, |s: &mut App| &mut s.inspector, inspector);
    }
    let body = split.build(&k);
    rune_kit::root(body, ui.layer)
}

fn sidebar(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let nav = |route: Route, icon: &'static rune::Icon| {
        SidebarRow::new(route.title()).icon(icon).height(ROW_HEIGHT).selected(app.route == route).on_select(move |s: &mut App, _| {
            // Arrow keys select too, so only a real change moves.
            if s.route != route {
                s.navigate(route);
            }
        })
    };
    let counted = |row: SidebarRow, n: usize| if n == 0 { row } else { row.detail(innovate_core::format::thousands(n)) };
    let failed = |row: SidebarRow, n: usize| if n == 0 { row } else { row.trailing(widgets::count_pill(k, n, Tone::Bad)) };
    let build = |row: SidebarRow, route: Route| row.build(k).key(format!("nav-{route:?}"));

    let aspire = &app.aspire;
    let visible = aspire.resources.iter().filter(|r| app.settings.shows(r)).count();
    let resources = if aspire.failing() > 0 {
        failed(nav(Route::Resources, &icons::RESOURCES), aspire.failing())
    } else {
        counted(nav(Route::Resources, &icons::RESOURCES), visible)
    };
    let aspire_rows = [
        host_picker(app, ui),
        build(resources, Route::Resources),
        build(nav(Route::Console, &icons::CONSOLE), Route::Console),
        build(failed(nav(Route::Logs, &icons::LOGS), aspire.error_count()), Route::Logs),
        build(nav(Route::Traces, &icons::TRACES), Route::Traces),
        build(nav(Route::Metrics, &icons::METRICS), Route::Metrics),
    ];
    let docker = &app.docker;
    let docker_rows = [
        build(counted(nav(Route::Containers, &icons::CONTAINERS), docker.running()), Route::Containers),
        build(counted(nav(Route::Compose, &icons::COMPOSE), docker.projects.len()), Route::Compose),
        build(counted(nav(Route::Images, &icons::IMAGES), docker.images.len()), Route::Images),
        build(counted(nav(Route::Volumes, &icons::VOLUMES), docker.volumes.len()), Route::Volumes),
        build(counted(nav(Route::Networks, &icons::NETWORKS), docker.networks.len()), Route::Networks),
    ];

    Sidebar::new()
        .label("Innovate")
        .inset(0.0)
        .header_padding(0.0, 12.0)
        .row_gap(1.0)
        .header(search_row(k))
        .header(build(nav(Route::Overview, &icons::OVERVIEW), Route::Overview))
        .header(build(counted(nav(Route::Projects, &icons::PROJECTS), aspire.app_hosts.len()), Route::Projects))
        .section(aspire_rows.into_iter().fold(SidebarSection::new("Aspire"), SidebarSection::row))
        .section(docker_rows.into_iter().fold(SidebarSection::new("Docker"), SidebarSection::row))
        .footer(activity(app, k))
        .footer(engine(app, k))
        .footer(build(nav(Route::Settings, &icons::SETTINGS), Route::Settings))
        .build(k)
}

fn search_row(k: &Kit) -> El {
    SidebarRow::new("Search")
        .icon(&icons::SEARCH)
        .detail(if cfg!(target_os = "macos") { "⌘K" } else { "Ctrl K" })
        .height(ROW_HEIGHT)
        .on_select(|s: &mut App, tx| s.palette.open(tx))
        .build(k)
        .key("nav-search")
}

/// The AppHost every Aspire page shows, and a menu to change it.
fn host_picker(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let host = app.aspire.selected_host();
    let label = app.aspire.selected.as_deref().map_or_else(|| "Choose an AppHost".to_owned(), app_host_name);
    let tone = host.map_or(Tone::Idle, |h| h.state.into());
    let trigger = row()
        .key("host-picker")
        .w_full()
        .h(34.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .hover_fill(k.c.hover)
        .role("button")
        .label(format!("AppHost: {label}"))
        .on_press(|s: &mut App| s.host_menu = !s.host_menu)
        .child(row().w(16.0).center().child(widgets::dot(k, tone)))
        .child(text(label).font(k.ty.ui_medium).color(k.c.text_base).truncate().grow(1.0).min_w(0.0))
        .child(icon(&icons::CHEVRONS, 14.0).color(k.c.icon_muted));

    let mut menu = Menu::new("host-menu").trigger(trigger).open(app.host_menu).min_width(220.0).on_close(|s: &mut App| s.host_menu = false);
    for host in &app.aspire.app_hosts {
        let path = host.path.clone();
        let state = if host.state == AppHostState::Running { "Running" } else { "" };
        menu = menu.item(
            MenuItem::new(host.name())
                .key(host.path.clone())
                .badge(state)
                .checked(app.aspire.selected.as_deref() == Some(&host.path))
                .on_select(move |s: &mut App| s.select_app_host(Some(path.clone()))),
        );
    }
    if !app.aspire.app_hosts.is_empty() {
        menu = menu.separator();
    }
    menu.item(MenuItem::new("Manage AppHosts…").key("manage").on_select(|s: &mut App| {
        s.host_menu = false;
        s.navigate(Route::Projects);
    }))
    .build(k, &mut ui.layer)
}

/// The newest running operation, so something slow is visible from every page.
fn activity(app: &App, k: &Kit) -> El {
    let Some(running) = app.ops.values().next_back() else { return el().key("activity") };
    let more = app.ops.len() - 1;
    let title = if more == 0 { running.op.title.clone() } else { format!("{} (+{more})", running.op.title) };
    let mut body = col().key("activity").w_full().px(8.0).py(8.0).gap(6.0).radius(k.radius.md).fill(k.c.layer_01).child(
        row()
            .gap(8.0)
            .center_y()
            .child(widgets::spinner(k))
            .child(text(title).font(k.ty.small_medium).color(k.c.text_base).truncate().grow(1.0).min_w(0.0)),
    );
    if !running.message.is_empty() {
        body = body.child(text(running.message.clone()).font(k.ty.small).color(k.c.text_muted).truncate());
    }
    if let Some(fraction) = running.fraction {
        body = body.child(widgets::meter(k, fraction, k.c.text_accent));
    }
    body
}

fn engine(app: &App, k: &Kit) -> El {
    let (tone, label) = match &app.docker.engine {
        EngineStatus::Connecting => (Tone::Busy, "Connecting to Docker…".to_owned()),
        EngineStatus::Connected(info) => (Tone::Good, format!("Docker {}", info.version)),
        EngineStatus::Unavailable { .. } => (Tone::Bad, "Docker isn't available".to_owned()),
    };
    row()
        .key("engine")
        .w_full()
        .h(26.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .child(row().w(16.0).center().child(widgets::dot(k, tone)))
        .child(text(label).font(k.ty.small).color(k.c.text_muted).truncate())
}

/// Shortcuts that work wherever focus is.
pub fn on_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.is_command('k') {
        app.palette.toggle(tx);
        return true;
    }
    if palette::on_key(app, event, tx) {
        return true;
    }
    if event.is_command('r') {
        app.send(DockerCommand::Refresh);
        app.send(AspireCommand::Refresh);
        return true;
    }
    if event.is_command(',') {
        app.navigate(Route::Settings);
        return true;
    }
    if shell::is_sidebar_toggle(event) {
        app.sidebar.toggle();
        return true;
    }
    if let Some(digit) = ('1'..='9').position(|c| event.is_command(c)) {
        app.navigate(Route::ALL[digit]);
        return true;
    }
    false
}
