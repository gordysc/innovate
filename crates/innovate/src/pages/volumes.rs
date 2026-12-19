//! Every Docker volume: table, create and prune flows, and an inspector with mounts and options.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use innovate_core::docker::{Container, Volume, short_id};
use innovate_core::{DockerCommand, format};
use rune::{Align, El, PointerPress, TextEdit, Tx, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, Callout, Cell, Checkbox, ControlSize, Dialog, Field, Kit, Link, MenuItem, SortDir, Switch, Table, TableColumn,
    TableState, TextInput, context_menu, natural_cmp,
};

use crate::app::{App, Route};
use crate::icons;
use crate::pages::containers;
use crate::theme::{self, Tone};
use crate::ui::dialogs::Confirm;
use crate::ui::widgets::{self, Inspector};
use crate::ui::{PageView, Ui};

pub struct LabelEntry {
    pub key: TextEdit,
    pub value: TextEdit,
}

impl Default for LabelEntry {
    fn default() -> Self {
        Self { key: TextEdit::new(""), value: TextEdit::new("") }
    }
}

pub struct CreateDialog {
    pub open: bool,
    pub name: TextEdit,
    pub driver: TextEdit,
    pub labels: Vec<LabelEntry>,
    pub name_error: Option<String>,
    pub labels_error: Option<String>,
    /// Returned only if a stale index were ever addressed after a row removal.
    fallback: TextEdit,
}

impl Default for CreateDialog {
    fn default() -> Self {
        Self {
            open: false,
            name: TextEdit::new(""),
            driver: TextEdit::new("local"),
            labels: Vec::new(),
            name_error: None,
            labels_error: None,
            fallback: TextEdit::new(""),
        }
    }
}

impl CreateDialog {
    fn reset(&mut self) {
        self.name.replace_text_recorded("");
        self.driver.replace_text_recorded("local");
        self.labels.clear();
        self.name_error = None;
        self.labels_error = None;
    }

    fn key_edit(&mut self, index: usize) -> &mut TextEdit {
        self.labels.get_mut(index).map_or(&mut self.fallback, |entry| &mut entry.key)
    }

    fn value_edit(&mut self, index: usize) -> &mut TextEdit {
        self.labels.get_mut(index).map_or(&mut self.fallback, |entry| &mut entry.value)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PruneDialog {
    pub open: bool,
    /// Defaults to false (anonymous volumes only). Named volumes carry permanent data.
    pub include_named: bool,
}

/// How long to wait for sizes before the user can ask again.
const MEASURE_WAIT: Duration = Duration::from_secs(30);

pub struct State {
    pub table: TableState,
    pub query: TextEdit,
    /// The volume name whose inspector is open.
    pub open: Option<String>,
    pub create: CreateDialog,
    pub prune: PruneDialog,
    /// When the user asked to measure sizes, until every size arrives.
    pub measuring: Option<Instant>,
    menu: Option<(String, PointerPress)>,
    /// Indexes into `docker.volumes`, filtered and sorted.
    rows: Vec<usize>,
}

impl Default for State {
    fn default() -> Self {
        let mut table = TableState::new();
        table.set_sort("name", SortDir::Ascending);
        Self {
            table,
            query: TextEdit::new(""),
            open: None,
            create: CreateDialog::default(),
            prune: PruneDialog::default(),
            measuring: None,
            menu: None,
            rows: Vec::new(),
        }
    }
}

pub fn sync(app: &mut App) {
    let show_anon = app.settings.show_anonymous_volumes;
    let docker = &app.docker;
    let page = &mut app.pages.volumes;
    // A failed measurement says nothing here, and some volumes never get a size, so waiting ends by itself.
    let gave_up = page.measuring.is_some_and(|since| since.elapsed() > MEASURE_WAIT);
    if gave_up || docker.volumes.iter().all(|v| v.size.is_some()) {
        page.measuring = None;
    }
    let query = page.query.text.trim().to_lowercase();
    page.rows = (0..docker.volumes.len())
        .filter(|&i| {
            let v = &docker.volumes[i];
            if !show_anon && v.is_anonymous() {
                return false;
            }
            query.is_empty() || matches_query(docker, v, &query)
        })
        .collect();
    if let Some((column, dir)) = page.table.sort() {
        page.rows.sort_by(|&a, &b| {
            let (a, b) = (&docker.volumes[a], &docker.volumes[b]);
            let ord = if column == "size" { compare_size(a.size, b.size, dir) } else { dir.apply(compare(docker, a, b, column)) };
            ord.then_with(|| natural_cmp(a.display_name(), b.display_name())).then_with(|| a.name.cmp(&b.name))
        });
    }
    if page.open.as_ref().is_some_and(|name| docker.loaded && volume_by_name(docker, name).is_none()) {
        page.open = None;
    }
}

/// Opens a volume's details from anywhere in the app.
pub fn show(app: &mut App, name: &str) {
    let is_anon = app.docker.volumes.iter().find(|v| v.name == name).is_some_and(Volume::is_anonymous);
    if is_anon && !app.settings.show_anonymous_volumes {
        app.update_settings(|s| s.show_anonymous_volumes = true);
    }
    let page = &mut app.pages.volumes;
    page.open = Some(name.to_owned());
    page.query.replace_text_recorded("");
    page.table.select(name.to_owned());
    app.navigate(Route::Volumes);
}

pub fn open_create(app: &mut App) {
    app.pages.volumes.create.reset();
    app.pages.volumes.create.open = true;
    app.changed();
}

pub fn open_prune(app: &mut App) {
    // Always reset to anonymous-only so a prior session never leaves named pruning armed.
    app.pages.volumes.prune = PruneDialog { open: true, include_named: false };
    app.changed();
}

fn measure_sizes(app: &mut App) {
    app.pages.volumes.measuring = Some(Instant::now());
    app.send(DockerCommand::MeasureDisk);
    app.changed();
}

fn volume_by_name<'a>(docker: &'a crate::app::Docker, name: &str) -> Option<&'a Volume> {
    docker.volumes.iter().find(|v| v.name == name)
}

/// Resolves a `Volume::used_by` entry (container ID or name) to its live container when known.
fn resolve_container<'a>(docker: &'a crate::app::Docker, entry: &str) -> Option<&'a Container> {
    docker.containers.iter().find(|c| c.id == entry || c.name == entry)
}

fn used_by_names(docker: &crate::app::Docker, v: &Volume) -> Vec<String> {
    v.used_by
        .iter()
        .map(|entry| {
            resolve_container(docker, entry).map_or_else(
                || {
                    if entry.len() == 64 && entry.bytes().all(|b| b.is_ascii_hexdigit()) {
                        short_id(entry).to_owned()
                    } else {
                        entry.clone()
                    }
                },
                |c| c.name.clone(),
            )
        })
        .collect()
}

fn matches_query(docker: &crate::app::Docker, v: &Volume, query: &str) -> bool {
    if v.name.to_lowercase().contains(query) || v.driver.to_lowercase().contains(query) || v.mountpoint.to_lowercase().contains(query) {
        return true;
    }
    if v.is_anonymous() && "anonymous".contains(query) {
        return true;
    }
    used_by_names(docker, v).iter().any(|name| name.to_lowercase().contains(query))
}

/// Known sizes sort by size; unknown (`None`) always sinks to the bottom regardless of direction.
fn compare_size(a: Option<u64>, b: Option<u64>, dir: SortDir) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => dir.apply(a.cmp(&b)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn compare(docker: &crate::app::Docker, a: &Volume, b: &Volume, column: &str) -> Ordering {
    match column {
        "driver" => natural_cmp(&a.driver, &b.driver),
        "created" => b.created.cmp(&a.created),
        "used_by" => a.used_by.len().cmp(&b.used_by.len()).then_with(|| {
            let first_a = used_by_names(docker, a).into_iter().next().unwrap_or_default();
            let first_b = used_by_names(docker, b).into_iter().next().unwrap_or_default();
            natural_cmp(&first_a, &first_b)
        }),
        _ => a.is_anonymous().cmp(&b.is_anonymous()).then_with(|| natural_cmp(a.display_name(), b.display_name())),
    }
}

/// Validates a new Docker volume name.
pub fn validate_volume_name(input: &str, existing: &[Volume]) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Enter a volume name, such as app-data.".into());
    }
    let Some(first) = trimmed.chars().next() else {
        return Err("Enter a volume name.".into());
    };
    if !first.is_ascii_alphanumeric() {
        return Err("Volume names must start with a letter or digit.".into());
    }
    if !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')) {
        return Err("Volume names can use letters, digits, '_', '.' and '-'.".into());
    }
    if existing.iter().any(|v| v.name == trimmed) {
        return Err(format!("A volume named '{trimmed}' already exists."));
    }
    Ok(trimmed.to_owned())
}

/// Validates label key/value rows, ignoring completely blank rows.
pub fn validate_labels(entries: &[LabelEntry]) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for entry in entries {
        let key = entry.key.text.trim();
        let val = entry.value.text.trim();
        if key.is_empty() && val.is_empty() {
            continue;
        }
        if key.is_empty() {
            return Err("Every label with a value needs a key.".into());
        }
        if key.chars().any(char::is_whitespace) {
            return Err("Label keys can't contain spaces.".into());
        }
        if out.iter().any(|(existing, _): &(String, String)| existing == key) {
            return Err(format!("Duplicate label key '{key}'."));
        }
        out.push((key.to_owned(), val.to_owned()));
    }
    Ok(out)
}

/// Volumes that `PruneVolumes { all: include_named }` would remove.
pub fn prunable_volumes(volumes: &[Volume], include_named: bool) -> Vec<&Volume> {
    volumes.iter().filter(|v| v.used_by.is_empty() && (include_named || v.is_anonymous())).collect()
}

fn ask_remove(app: &mut App, name: &str) {
    let Some(v) = volume_by_name(&app.docker, name) else { return };
    let display = v.display_name().to_owned();
    let vol_name = v.name.clone();
    let users = used_by_names(&app.docker, v);

    if !users.is_empty() {
        let list = if users.len() > 3 { format!("{} and {} more", users[..3].join(", "), users.len() - 3) } else { users.join(", ") };
        let body = format!(
            "Mounted by {list}. Docker won't remove a volume that a container still uses unless you remove those containers first or force it. All data in the volume will be permanently lost."
        );
        let confirm = Confirm::new(format!("Remove volume {display}?"), body, "Remove volume", move |s, force| {
            let name = vol_name.clone();
            s.start(name.clone(), format!("Removing {display}"), |op| DockerCommand::RemoveVolume { op, name, force });
        })
        .option("Force remove anyway", false);
        app.ask(confirm);
    } else {
        let confirm = Confirm::new(
            format!("Remove volume {display}?"),
            "All data stored in this volume will be permanently deleted and cannot be recovered.",
            "Remove volume",
            move |s, _| {
                let name = vol_name.clone();
                s.start(name.clone(), format!("Removing {display}"), |op| DockerCommand::RemoveVolume { op, name, force: false });
            },
        );
        app.ask(confirm);
    }
}

fn submit_create(app: &mut App) {
    if !app.pages.volumes.create.open {
        return;
    }
    let name_result = validate_volume_name(&app.pages.volumes.create.name.text, &app.docker.volumes);
    let labels_result = validate_labels(&app.pages.volumes.create.labels);
    match (name_result, labels_result) {
        (Ok(name), Ok(labels)) => {
            let driver = app.pages.volumes.create.driver.text.trim();
            let driver = if driver.is_empty() { "local".to_owned() } else { driver.to_owned() };
            app.pages.volumes.create.open = false;
            app.pages.volumes.create.name_error = None;
            app.pages.volumes.create.labels_error = None;
            app.start(name.clone(), format!("Creating volume {name}"), |op| DockerCommand::CreateVolume { op, name, driver, labels });
        }
        (name_res, labels_res) => {
            app.pages.volumes.create.name_error = name_res.err();
            app.pages.volumes.create.labels_error = labels_res.err();
        }
    }
}

// View

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let page = &app.pages.volumes;
    let connected = app.docker.engine.is_connected() && app.docker.loaded;
    let room = ui.room(app, page.open.is_some());
    let total_count = app.docker.volumes.len();
    let hidden_anon = if app.settings.show_anonymous_volumes { 0 } else { app.docker.volumes.iter().filter(|v| v.is_anonymous()).count() };
    let all_measured = !app.docker.volumes.is_empty() && app.docker.volumes.iter().all(|v| v.size.is_some());
    let has_unmeasured = app.docker.volumes.iter().any(|v| v.size.is_none());

    let subtitle = if total_count == 0 {
        "0 volumes".to_owned()
    } else if all_measured {
        let total_size: u64 = app.docker.volumes.iter().filter_map(|v| v.size).sum();
        if hidden_anon > 0 {
            format!("{} · {} ({hidden_anon} anonymous hidden)", format::count(total_count, "volume"), format::bytes(total_size))
        } else {
            format!("{} · {}", format::count(total_count, "volume"), format::bytes(total_size))
        }
    } else if hidden_anon > 0 {
        format!("{} ({hidden_anon} anonymous hidden)", format::count(total_count, "volume"))
    } else {
        format::count(total_count, "volume")
    };

    let anon_toggle = row().gap(8.0).center_y().child(text("Anonymous volumes").font(k.ty.text_small).color(k.c.text_muted)).child(
        Switch::new(app.settings.show_anonymous_volumes)
            .label("Show anonymous volumes")
            .hide_label()
            .on_toggle(|s: &mut App| s.update_settings(|cfg| cfg.show_anonymous_volumes = !cfg.show_anonymous_volumes))
            .build(k)
            .key("volumes-show-anonymous"),
    );

    let filters = if room < 460.0 {
        col().w_full().gap(6.0).child(narrow_search(k, &page.query, "Filter volumes", |s| &mut s.pages.volumes.query)).child(anon_toggle)
    } else {
        row()
            .w_full()
            .gap(12.0)
            .center_y()
            .child(widgets::search(k, &page.query, "Filter volumes", |s| &mut s.pages.volumes.query))
            .child(anon_toggle)
    };

    let body = widgets::docker_gate(app, k).unwrap_or_else(|| {
        if app.docker.volumes.is_empty() {
            let create = widgets::primary(k, "Create volume", &icons::PLUS, open_create);
            widgets::empty(
                k,
                &icons::VOLUMES,
                "No volumes yet",
                "Volumes keep database and app data across container restarts.",
                Some(create),
            )
        } else if page.rows.is_empty() {
            if page.query.text.trim().is_empty() && hidden_anon > 0 {
                let show_btn = widgets::secondary(k, "Show anonymous volumes", &icons::EYE, |s: &mut App| {
                    s.update_settings(|cfg| cfg.show_anonymous_volumes = true);
                });
                widgets::empty(
                    k,
                    &icons::VOLUMES,
                    "Only anonymous volumes exist",
                    &format!("{} hidden by the anonymous volumes switch.", format::count(hidden_anon, "anonymous volume")),
                    Some(show_btn),
                )
            } else {
                widgets::empty(k, &icons::SEARCH, "Nothing matches", "Try another volume name, driver or container.", None)
            }
        } else {
            table(app, ui)
        }
    });

    create_dialog(app, ui);
    prune_dialog(app, ui);

    let mut view = PageView::new(Route::Volumes.title(), body).inspector(inspector(app, k));
    if connected {
        view = view.filters(filters);
        if room >= 420.0 {
            view = view.subtitle(subtitle);
        }
        if room < 360.0 {
            if has_unmeasured {
                view = view.action(widgets::icon_button(k, &icons::DISK, "Measure volume sizes", measure_sizes).key("volumes-measure"));
            }
            if !app.docker.volumes.is_empty() {
                view = view.action(widgets::icon_button(k, &icons::BROOM, "Prune unused volumes", open_prune).key("volumes-prune"));
            }
            view = view.action(widgets::icon_button(k, &icons::PLUS, "Create volume", open_create).key("volumes-create"));
        } else {
            if has_unmeasured {
                let measure = Button::new(if page.measuring.is_some() { "Measuring…" } else { "Measure sizes" })
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Regular)
                    .disabled(page.measuring.is_some())
                    .on_press(measure_sizes)
                    .build(k)
                    .key("volumes-measure");
                view = view.action(measure);
            }
            if !app.docker.volumes.is_empty() {
                view = view.action(widgets::secondary(k, "Prune…", &icons::BROOM, open_prune).key("volumes-prune"));
            }
            view = view.action(widgets::primary(k, "Create volume", &icons::PLUS, open_create).key("volumes-create"));
        }
    }
    view
}

fn narrow_search(
    k: &Kit,
    edit: &TextEdit,
    placeholder: &str,
    access: impl for<'a> Fn(&'a mut App) -> &'a mut TextEdit + Copy + 'static,
) -> El {
    let field = TextInput::new(edit);
    let field = if edit.text.is_empty() { field } else { field.clear_button() };
    field
        .label(placeholder)
        .placeholder(placeholder)
        .leading_icon(&icons::SEARCH)
        .width(None)
        .on_edit(access)
        .on_change(|s: &mut App, _| s.changed())
        .on_key(move |s: &mut App, event, _| {
            let clear = event.key == rune::Key::Escape && !access(s).text.is_empty();
            if clear {
                access(s).replace_text_recorded("");
                s.changed();
            }
            clear
        })
        .build(k)
        .key("search")
}

fn table(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let cells = k.clone();
    let room = ui.room(app, app.pages.volumes.open.is_some());
    let table = Table::new(
        |s: &App| &s.pages.volumes.table,
        |s: &mut App| &mut s.pages.volumes.table,
        |s: &App| s.pages.volumes.rows.len(),
        |s: &App, i| Cow::Borrowed(at(s, i).map_or("", |v| v.name.as_str())),
    )
    .name("Volumes")
    .column(TableColumn::new("name", "Name").flex(2.2).min(120.0).sortable());
    let table = if room >= 560.0 { table.column(TableColumn::new("driver", "Driver").width(88.0).min(68.0).sortable()) } else { table };
    let table = if room >= 280.0 {
        table.column(TableColumn::new("size", "Size").width(90.0).min(70.0).align(Align::End).sortable())
    } else {
        table
    };
    let table = if room >= 700.0 {
        table.column(TableColumn::new("created", "Created").width(88.0).min(68.0).align(Align::End).sortable())
    } else {
        table
    };
    let table = if room >= 440.0 { table.column(TableColumn::new("used_by", "Used by").flex(1.4).min(110.0).sortable()) } else { table };
    let table = table
        .cell(move |s: &App, i, column| at(s, i).map_or_else(|| Cell::text(""), |v| cell(s, v, column, &cells)))
        .row(|s: &App, i, el| {
            let Some(name) = at(s, i).map(|v| v.name.clone()) else { return el };
            el.on_secondary_press(move |s: &mut App, press, _| {
                s.pages.volumes.table.select(name.clone());
                s.pages.volumes.menu = Some((name.clone(), press));
            })
        })
        .on_sort(|s: &mut App, _, _, _| s.changed())
        .on_select(|s: &mut App, name, _| {
            s.pages.volumes.open = Some(name.to_owned());
            s.changed();
        })
        .build(app, k);
    row_menu(app, ui, table)
}

fn at(app: &App, row: usize) -> Option<&Volume> {
    app.docker.volumes.get(*app.pages.volumes.rows.get(row)?)
}

fn cell(app: &App, v: &Volume, column: &str, k: &Kit) -> Cell {
    match column {
        "name" => {
            let mut line = row().gap(6.0).center_y().min_w(0.0);
            if v.is_anonymous() {
                line = line
                    .child(text(v.display_name()).font(k.ty.mono).color(k.c.text_base).truncate().shrink().min_w(0.0))
                    .child(widgets::badge(k, "Anonymous"));
            } else {
                line = line.child(text(v.name.clone()).font(k.ty.text_small_medium).color(k.c.text_base).truncate().shrink().min_w(0.0));
            }
            Cell::el(line)
        }
        "driver" => Cell::text(v.driver.clone()).muted(),
        "size" => match v.size {
            Some(bytes) => Cell::text(format::bytes(bytes)).mono(),
            None => Cell::text("—").muted(),
        },
        "created" => Cell::text(v.created.map_or_else(String::new, |at| format::ago(at, app.now))).muted(),
        _ => Cell::el(match app.busy(&v.name) {
            Some(op) => widgets::busy(k, op.op.title.split(' ').next().unwrap_or_default()),
            None => {
                let users = used_by_names(&app.docker, v);
                if users.is_empty() {
                    widgets::status(k, Tone::Idle, "Unused")
                } else {
                    let label = if users.len() == 1 { users[0].clone() } else { format!("{} (+{})", users[0], users.len() - 1) };
                    widgets::status(k, Tone::Good, label)
                }
            }
        }),
    }
}

fn row_menu(app: &App, ui: &mut Ui, table: El) -> El {
    let target = app.pages.volumes.menu.as_ref();
    let vol = target.and_then(|(name, _)| volume_by_name(&app.docker, name));
    let mut menu = context_menu("volume-menu", table, target.map(|(_, press)| *press)).on_close(|s: &mut App| s.pages.volumes.menu = None);
    if let Some(v) = vol {
        let name = v.name.clone();
        let mountpoint = v.mountpoint.clone();
        menu = menu
            .item(MenuItem::new("Copy name").icon(&icons::COPY).on_select_tx({
                let name = name.clone();
                move |s: &mut App, tx| {
                    s.pages.volumes.menu = None;
                    s.copy(name.clone(), "volume name", tx);
                }
            }))
            .item(MenuItem::new("Copy mount point").icon(&icons::COPY).on_select_tx(move |s: &mut App, tx| {
                s.pages.volumes.menu = None;
                s.copy(mountpoint.clone(), "mount point", tx);
            }))
            .separator()
            .item(MenuItem::new("Remove…").icon(&icons::TRASH).danger(true).on_select(move |s: &mut App| {
                s.pages.volumes.menu = None;
                ask_remove(s, &name);
            }));
    }
    menu.build(ui.k, &mut ui.layer)
}

// Inspector

fn inspector(app: &App, k: &Kit) -> Option<El> {
    let page = &app.pages.volumes;
    let v = volume_by_name(&app.docker, page.open.as_deref()?)?;
    let title = v.display_name().to_owned();
    let subtitle = if v.is_anonymous() {
        format!("Anonymous volume · {} driver", v.driver)
    } else {
        format!("{} driver · {} scope", v.driver, v.scope)
    };
    let status = match app.busy(&v.name) {
        Some(op) => widgets::busy(k, op.op.title.clone()),
        None if !v.used_by.is_empty() => widgets::status(k, Tone::Good, format!("Used by {}", format::count(v.used_by.len(), "container"))),
        None => widgets::status(k, Tone::Idle, "Unused"),
    };

    let copy_name = v.name.clone();
    let remove_name = v.name.clone();
    let actions = vec![
        widgets::icon_button(k, &icons::COPY, "Copy volume name", move |s: &mut App, tx: &mut Tx| {
            s.copy(copy_name.clone(), "volume name", tx);
        })
        .key("volume-copy"),
        widgets::icon_button(k, &icons::TRASH, "Remove volume", move |s: &mut App| ask_remove(s, &remove_name)).key("volume-remove"),
    ];

    let body = inspector_details(app, v, k);
    let inspector = Inspector { title, subtitle, status, actions, tabs: None, body };
    Some(inspector.build(k, |s: &mut App, _: &mut Tx| {
        s.pages.volumes.open = None;
        s.changed();
    }))
}

fn inspector_details(app: &App, v: &Volume, k: &Kit) -> El {
    let size_text = v.size.map_or_else(|| "— (not measured)".to_owned(), format::bytes);
    let mut facts_col = col().w_full().gap(8.0).child(widgets::facts(
        k,
        [
            ("Name", if v.is_anonymous() { v.name.clone() } else { String::new() }),
            ("Driver", v.driver.clone()),
            ("Scope", v.scope.clone()),
            ("Size", size_text),
            ("Created", v.created.map(|at| format::ago(at, app.now)).unwrap_or_default()),
        ],
    ));
    if v.size.is_none() {
        let measuring = app.pages.volumes.measuring.is_some();
        facts_col = facts_col.child(
            row().child(
                Button::new(if measuring { "Measuring…" } else { "Measure disk usage" })
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .disabled(measuring)
                    .on_press(measure_sizes)
                    .build(k),
            ),
        );
    }

    let mount_path = v.mountpoint.clone();
    let mount_section = col()
        .key("Mount point")
        .w_full()
        .gap(8.0)
        .child(row().w_full().center_y().child(widgets::heading(k, "Mount point")).child(el().grow(1.0)).child(widgets::icon_button(
            k,
            &icons::COPY,
            "Copy mount point",
            move |s: &mut App, tx: &mut Tx| s.copy(mount_path.clone(), "mount point", tx),
        )))
        .child(if v.mountpoint.is_empty() {
            widgets::muted(k, "No mount point reported.")
        } else {
            widgets::code_block(k, v.mountpoint.clone())
        });

    let used_by_body = if v.used_by.is_empty() {
        widgets::muted(k, "No containers mount this volume.")
    } else {
        v.used_by.iter().fold(col().w_full().gap(6.0), |list, entry| {
            if let Some(c) = resolve_container(&app.docker, entry) {
                let cid = c.id.clone();
                list.child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(widgets::dot(k, theme::container_tone(c)))
                        .child(
                            Link::new(c.name.clone())
                                .font(k.ty.text_small_medium)
                                .truncate()
                                .on_press(move |s: &mut App| containers::show(s, &cid, containers::Tab::Details))
                                .build(k)
                                .shrink()
                                .min_w(0.0),
                        )
                        .child(el().grow(1.0))
                        .child(widgets::muted(k, theme::container_label(c))),
                )
            } else {
                list.child(text(entry.clone()).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().selectable(true))
            }
        })
    };

    let labels_body = if v.labels.is_empty() { widgets::muted(k, "No labels.") } else { kv_list(k, &v.labels) };
    let options_body = if v.options.is_empty() { widgets::muted(k, "Default driver options.") } else { kv_list(k, &v.options) };

    widgets::inspector_body(
        k,
        "volume-details",
        [
            widgets::section(k, "Volume", facts_col),
            mount_section,
            widgets::section(k, "Used by", used_by_body),
            widgets::section(k, "Labels", labels_body),
            widgets::section(k, "Driver options", options_body),
        ],
    )
}

fn kv_list(k: &Kit, map: &BTreeMap<String, String>) -> El {
    map.iter().fold(col().w_full().gap(8.0), |list, (key, val)| {
        list.child(
            col()
                .w_full()
                .gap(2.0)
                .child(text(key.clone()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true))
                .child(text(val.clone()).font(k.ty.text_small).color(k.c.text_muted).wrap_anywhere().selectable(true)),
        )
    })
}

// Dialogs

fn create_dialog(app: &App, ui: &mut Ui) {
    let dialog = &app.pages.volumes.create;
    if !dialog.open {
        return;
    }
    let k = ui.k;

    let name_field = Field::new()
        .label("Name")
        .error_opt(dialog.name_error.as_deref())
        .control(
            TextInput::new(&dialog.name)
                .label("Volume name")
                .placeholder("e.g. app-data")
                .width(None)
                .invalid(dialog.name_error.is_some())
                .on_edit(|s: &mut App| &mut s.pages.volumes.create.name)
                .on_change(|s: &mut App, _| s.pages.volumes.create.name_error = None)
                .on_submit(|s: &mut App, _| submit_create(s))
                .build(k),
        )
        .build(k);

    let driver_field = Field::new()
        .label("Driver")
        .suffix("Usually 'local'. Change this only if you use a volume plugin.")
        .control(
            TextInput::new(&dialog.driver)
                .label("Volume driver")
                .placeholder("local")
                .width(None)
                .on_edit(|s: &mut App| &mut s.pages.volumes.create.driver)
                .on_submit(|s: &mut App, _| submit_create(s))
                .build(k),
        )
        .build(k);

    let mut labels_col = col().w_full().gap(8.0).child(
        row().w_full().center_y().child(text("Labels").font(k.ty.ui_medium).color(k.c.text_base)).child(el().grow(1.0)).child(
            Button::new("Add label")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .leading_with(|c| rune::icon(&icons::PLUS, 12.0).color(c))
                .on_press(|s: &mut App| {
                    s.pages.volumes.create.labels.push(LabelEntry::default());
                    s.pages.volumes.create.labels_error = None;
                })
                .build(k)
                .key("volume-add-label"),
        ),
    );
    if dialog.labels.is_empty() {
        labels_col = labels_col.child(widgets::muted(k, "Optional metadata stored on the volume."));
    } else {
        for (idx, entry) in dialog.labels.iter().enumerate() {
            let key_input = TextInput::new(&entry.key)
                .label(format!("Label {} key", idx + 1))
                .placeholder("key")
                .width(None)
                .on_edit(move |s: &mut App| s.pages.volumes.create.key_edit(idx))
                .on_change(|s: &mut App, _| s.pages.volumes.create.labels_error = None)
                .build(k)
                .grow(1.0)
                .min_w(0.0);
            let val_input = TextInput::new(&entry.value)
                .label(format!("Label {} value", idx + 1))
                .placeholder("value")
                .width(None)
                .on_edit(move |s: &mut App| s.pages.volumes.create.value_edit(idx))
                .on_change(|s: &mut App, _| s.pages.volumes.create.labels_error = None)
                .build(k)
                .grow(1.0)
                .min_w(0.0);
            let remove = widgets::icon_button(k, &icons::CLOSE, "Remove label", move |s: &mut App| {
                if idx < s.pages.volumes.create.labels.len() {
                    s.pages.volumes.create.labels.remove(idx);
                    s.pages.volumes.create.labels_error = None;
                }
            });
            labels_col = labels_col
                .child(row().key(format!("vol-label-{idx}")).w_full().gap(6.0).center_y().child(key_input).child(val_input).child(remove));
        }
    }
    if let Some(err) = &dialog.labels_error {
        labels_col = labels_col.child(text(err.clone()).font(k.ty.small_medium).color(k.c.danger.fg).wrap());
    }

    let body = col().w_full().gap(14.0).child(name_field).child(driver_field).child(labels_col);

    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut App| s.pages.volumes.create.open = false)
        .build(k)
        .key("create-vol-cancel");
    let submit = Button::new("Create volume")
        .variant(ButtonVariant::Contrast)
        .disabled(dialog.name.text.trim().is_empty())
        .on_press(submit_create)
        .build(k)
        .key("create-vol-submit");

    Dialog::new("create-volume", "Create volume")
        .description("Create a named volume to persist container data.")
        .width(460.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .open(true)
        .on_close(|s: &mut App| s.pages.volumes.create.open = false)
        .child(body)
        .footer(row().w_full().gap(8.0).justify_end().child(cancel).child(submit))
        .build(k, &mut ui.layer);
}

fn prune_dialog(app: &App, ui: &mut Ui) {
    let dialog = app.pages.volumes.prune;
    if !dialog.open {
        return;
    }
    let k = ui.k;
    let targets = prunable_volumes(&app.docker.volumes, dialog.include_named);
    let named_targets = targets.iter().filter(|v| !v.is_anonymous()).count();
    let anon_targets = targets.len() - named_targets;
    let known_bytes: u64 = targets.iter().filter_map(|v| v.size).sum();
    let any_unknown = targets.iter().any(|v| v.size.is_none());

    let warning = if dialog.include_named {
        Callout::danger()
            .title("This deletes data permanently")
            .description("Databases and files in unused named volumes are deleted for good. Unlike images, they can't be pulled again.")
            .build(k)
    } else {
        Callout::info()
            .title("Anonymous volumes only")
            .description(
                "Named volumes stay untouched. Only unused anonymous volumes (Docker's auto-generated 64-character volumes) will be removed.",
            )
            .build(k)
    };

    let include_named_toggle = Checkbox::new(dialog.include_named)
        .label("Also delete unused named volumes")
        .on_toggle(|s: &mut App| s.pages.volumes.prune.include_named = !s.pages.volumes.prune.include_named)
        .build(k)
        .key("prune-volumes-include-named");

    let mut content = col().w_full().gap(12.0).child(warning).child(include_named_toggle);

    if targets.is_empty() {
        let msg = if dialog.include_named {
            "Every volume is currently mounted by a container."
        } else {
            "There are no unused anonymous volumes to remove."
        };
        content = content.child(widgets::card(k).w_full().padding(12.0).child(widgets::muted(k, msg)));
    } else {
        let summary = if named_targets > 0 && anon_targets > 0 {
            format!("{} will be deleted ({named_targets} named, {anon_targets} anonymous)", format::count(targets.len(), "volume"))
        } else if named_targets > 0 {
            format!("{} will be deleted", format::count(named_targets, "named volume"))
        } else {
            format!("{} will be deleted", format::count(anon_targets, "anonymous volume"))
        };
        let space = if any_unknown && known_bytes == 0 {
            "Sizes not measured yet".to_owned()
        } else if any_unknown {
            format!("At least {} freed (some sizes unmeasured)", format::bytes(known_bytes))
        } else {
            format!("Frees {}", format::bytes(known_bytes))
        };

        let mut list = col().w_full().gap(6.0).child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(text(summary).font(k.ty.small_medium).color(k.c.text_base).grow(1.0).min_w(0.0).wrap())
                .child(text(space).font(k.ty.small).color(k.c.text_muted)),
        );
        for v in &targets {
            let mut label = row().gap(6.0).center_y().grow(1.0).min_w(0.0);
            if v.is_anonymous() {
                label = label
                    .child(text(v.display_name()).font(k.ty.mono).color(k.c.text_base).truncate().shrink().min_w(0.0))
                    .child(widgets::badge(k, "Anonymous"));
            } else {
                label = label
                    .child(text(v.name.clone()).font(k.ty.mono).color(k.c.danger.fg).truncate().shrink().min_w(0.0))
                    .child(widgets::badge(k, "Named"));
            }
            let size = v.size.map_or_else(|| "—".to_owned(), format::bytes);
            list = list.child(row().w_full().gap(8.0).center_y().child(label).child(text(size).font(k.ty.mono).color(k.c.text_muted)));
        }
        content = content.child(widgets::card(k).w_full().padding(10.0).child(list));
    }

    let all = dialog.include_named;
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut App| s.pages.volumes.prune.open = false)
        .build(k)
        .key("prune-volumes-cancel");
    let verb = if all { "Permanently delete volumes" } else { "Prune anonymous volumes" };
    let act = Button::new(verb)
        .variant(ButtonVariant::Danger)
        .control_size(ControlSize::Regular)
        .disabled(targets.is_empty())
        .on_press(move |s: &mut App| {
            s.pages.volumes.prune.open = false;
            s.start("prune-volumes", "Pruning volumes", |op| DockerCommand::PruneVolumes { op, all });
        })
        .build(k)
        .key("prune-volumes-yes");

    Dialog::alert("prune-volumes", "Prune volumes")
        .width(480.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .open(true)
        .on_close(|s: &mut App| s.pages.volumes.prune.open = false)
        .child(content)
        .footer(row().w_full().gap(8.0).justify_end().child(cancel).child(act))
        .build(k, &mut ui.layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Backend;
    use crate::demo;

    #[test]
    fn anonymous_switch_hides_and_shows_anonymous_volumes() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Volumes);
        let total = app.docker.volumes.len();
        assert_eq!(app.pages.volumes.rows.len(), total);

        app.update_settings(|s| s.show_anonymous_volumes = false);
        assert!(app.pages.volumes.rows.len() < total);
        assert!(app.pages.volumes.rows.iter().all(|&i| !app.docker.volumes[i].is_anonymous()));
    }

    #[test]
    fn size_sorting_keeps_unknown_sizes_last_in_both_directions() {
        let mut app = demo::app(Backend::Null);
        app.docker.volumes[0].size = None;
        app.navigate(Route::Volumes);

        for dir in [SortDir::Ascending, SortDir::Descending] {
            app.pages.volumes.table.set_sort("size", dir);
            app.changed();
            let sizes: Vec<Option<u64>> = (0..app.pages.volumes.rows.len()).filter_map(|i| at(&app, i)).map(|v| v.size).collect();
            assert_eq!(sizes.last().copied().flatten(), None, "unknown size must be last for {dir:?}");
            let known: Vec<u64> = sizes.into_iter().flatten().collect();
            if dir == SortDir::Ascending {
                assert!(known.is_sorted_by(|a, b| a <= b));
            } else {
                assert!(known.is_sorted_by(|a, b| a >= b));
            }
        }
    }

    #[test]
    fn prune_defaults_to_anonymous_only_and_lists_named_when_opted_in() {
        let app = demo::app(Backend::Null);
        let anon_only = prunable_volumes(&app.docker.volumes, false);
        let all = prunable_volumes(&app.docker.volumes, true);
        assert_eq!(anon_only.len(), 1);
        assert!(anon_only[0].is_anonymous());
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|v| v.name == "nuget-cache"));
    }

    #[test]
    fn validates_volume_names_and_labels() {
        let existing = vec![Volume { name: "taken".into(), ..Volume::default() }];
        assert!(validate_volume_name("app-data_1.0", &existing).is_ok());
        assert!(validate_volume_name("", &existing).is_err());
        assert!(validate_volume_name("-bad", &existing).is_err());
        assert!(validate_volume_name("has space", &existing).is_err());
        assert!(validate_volume_name("taken", &existing).is_err());

        let entry = |k: &str, v: &str| LabelEntry { key: TextEdit::new(k), value: TextEdit::new(v) };
        assert_eq!(validate_labels(&[entry("", ""), entry("env", "dev")]).expect("valid"), vec![("env".into(), "dev".into())]);
        assert!(validate_labels(&[entry("", "orphan")]).is_err());
        assert!(validate_labels(&[entry("a b", "1")]).is_err());
        assert!(validate_labels(&[entry("dup", "1"), entry("dup", "2")]).is_err());
    }

    #[test]
    fn show_reveals_hidden_anonymous_volume() {
        let mut app = demo::app(Backend::Null);
        let anon_name = app.docker.volumes.iter().find(|v| v.is_anonymous()).expect("demo has anonymous volume").name.clone();
        app.update_settings(|s| s.show_anonymous_volumes = false);
        show(&mut app, &anon_name);
        assert!(app.settings.show_anonymous_volumes);
        assert_eq!(app.route, Route::Volumes);
        assert_eq!(app.pages.volumes.open.as_deref(), Some(anon_name.as_str()));
    }
}
