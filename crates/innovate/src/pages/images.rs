//! Every local image: table, pull and prune flows, and an inspector with layers and config.

use std::borrow::Cow;
use std::cmp::Ordering;

use innovate_core::docker::{Container, Image, ImageDetails, ImageLayer, short_id};
use innovate_core::{DockerCommand, OpId, format};
use rune::{Align, El, PointerPress, TextEdit, Tx, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, Callout, Cell, ControlSize, Dialog, Field, Kit, Link, MenuItem, SegmentedControl, SortDir, Table, TableColumn,
    TableState, TextInput, context_menu, natural_cmp,
};

use crate::app::{App, Route, Watches};
use crate::icons;
use crate::pages::containers;
use crate::theme::{self, Tone};
use crate::ui::dialogs::Confirm;
use crate::ui::widgets::{self, Inspector};
use crate::ui::{PageView, Ui};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    InUse,
    Unused,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Details,
    Layers,
    Config,
    Json,
}

impl Tab {
    const ALL: [Tab; 4] = [Self::Details, Self::Layers, Self::Config, Self::Json];
}

pub struct PullDialog {
    pub open: bool,
    pub reference: TextEdit,
    pub error: Option<String>,
    pub op: Option<OpId>,
}

impl Default for PullDialog {
    fn default() -> Self {
        Self { open: false, reference: TextEdit::new(""), error: None, op: None }
    }
}

pub struct TagDialog {
    pub open: bool,
    pub id: String,
    pub current: String,
    pub reference: TextEdit,
    pub error: Option<String>,
}

impl Default for TagDialog {
    fn default() -> Self {
        Self { open: false, id: String::new(), current: String::new(), reference: TextEdit::new(""), error: None }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PruneDialog {
    pub open: bool,
    /// False prunes dangling images only; true prunes every unused image.
    pub all: bool,
}

pub struct State {
    pub table: TableState,
    pub query: TextEdit,
    pub filter: Filter,
    pub tab: Tab,
    /// The image ID whose inspector is open.
    pub open: Option<String>,
    pub pull: PullDialog,
    pub tag: TagDialog,
    pub prune: PruneDialog,
    menu: Option<(String, PointerPress)>,
    /// Indexes into `docker.images`, filtered and sorted.
    rows: Vec<usize>,
}

impl Default for State {
    fn default() -> Self {
        let mut table = TableState::new();
        table.set_sort("repository", SortDir::Ascending);
        Self {
            table,
            query: TextEdit::new(""),
            filter: Filter::All,
            tab: Tab::Details,
            open: None,
            pull: PullDialog::default(),
            tag: TagDialog::default(),
            prune: PruneDialog::default(),
            menu: None,
            rows: Vec::new(),
        }
    }
}

pub fn sync(app: &mut App) {
    let page = &mut app.pages.images;
    let docker = &app.docker;
    let query = page.query.text.trim().to_lowercase();
    page.rows = (0..docker.images.len())
        .filter(|&i| {
            let img = &docker.images[i];
            let shown = match page.filter {
                Filter::All => true,
                Filter::InUse => img.containers > 0,
                Filter::Unused => img.containers == 0,
            };
            shown && (query.is_empty() || matches_query(img, &query))
        })
        .collect();
    if let Some((column, dir)) = page.table.sort() {
        page.rows.sort_by(|&a, &b| {
            let (a, b) = (&docker.images[a], &docker.images[b]);
            dir.apply(compare(a, b, column))
                .then_with(|| natural_cmp(repository(a), repository(b)))
                .then_with(|| natural_cmp(tag_label(a), tag_label(b)))
                .then_with(|| a.id.cmp(&b.id))
        });
    }
    if page.open.as_ref().is_some_and(|id| docker.loaded && image_by_id(docker, id).is_none()) {
        page.open = None;
    }
}

pub fn watches(app: &App, want: &mut Watches) {
    if let Some(id) = app.pages.images.open.as_deref()
        && image_by_id(&app.docker, id).is_some()
    {
        want.image_details = Some(id.to_owned());
    }
}

/// Opens an image's details from anywhere in the app.
pub fn show(app: &mut App, id: &str) {
    let resolved = app
        .docker
        .images
        .iter()
        .find(|img| img.id == id || short_id(&img.id) == id || img.tags.iter().any(|t| t == id))
        .map_or_else(|| id.to_owned(), |img| img.id.clone());
    let page = &mut app.pages.images;
    page.open = Some(resolved.clone());
    page.tab = Tab::Details;
    page.filter = Filter::All;
    page.query.replace_text_recorded("");
    page.table.select(resolved);
    app.navigate(Route::Images);
}

/// Handles completion of a pull started from the Pull dialog.
pub fn finished(app: &mut App, op: OpId, result: &Result<Option<String>, String>) -> bool {
    let pull = &mut app.pages.images.pull;
    if pull.op != Some(op) {
        return false;
    }
    pull.op = None;
    if !pull.open {
        return false;
    }
    match result {
        Ok(_) => {
            pull.open = false;
            false
        }
        Err(error) => {
            pull.error = Some(error.clone());
            true
        }
    }
}

/// Opens the Containers run dialog pre-filled with `reference`.
///
/// Replace this body with `containers::open_run(app, Some(reference))` once `containers::open_run`
/// is merged onto `main`; for now it copies the image reference to the clipboard.
pub fn open_run_from_image(app: &mut App, reference: String, tx: &mut Tx) {
    app.copy(reference, "image reference", tx);
}

pub fn open_pull(app: &mut App) {
    let pull = &mut app.pages.images.pull;
    if pull.op.is_none() {
        pull.reference.replace_text_recorded("");
        pull.error = None;
    }
    pull.open = true;
    app.changed();
}

pub fn open_prune(app: &mut App) {
    app.pages.images.prune = PruneDialog { open: true, all: false };
    app.changed();
}

fn open_tag(app: &mut App, img: &Image) {
    let current = img.display_name().to_owned();
    let initial = img.tags.first().cloned().unwrap_or_default();
    app.pages.images.tag = TagDialog { open: true, id: img.id.clone(), current, reference: TextEdit::new(&initial), error: None };
    app.changed();
}

fn image_by_id<'a>(docker: &'a crate::app::Docker, id: &str) -> Option<&'a Image> {
    docker.images.iter().find(|img| img.id == id)
}

fn image_details<'a>(docker: &'a crate::app::Docker, id: &str) -> Option<&'a ImageDetails> {
    docker.image_details.as_deref().filter(|d| d.id == id)
}

fn containers_using<'a>(docker: &'a crate::app::Docker, img: &Image) -> Vec<&'a Container> {
    // A tag moves when a newer image is pulled, so it only counts when the ID is missing.
    docker.containers.iter().filter(|c| c.image_id == img.id || (c.image_id.is_empty() && img.tags.contains(&c.image))).collect()
}

fn repository(img: &Image) -> &str {
    img.tags.first().map_or("<none>", |t| Image::split_tag(t).0)
}

fn tag_label(img: &Image) -> &str {
    img.tags.first().map_or("<none>", |t| Image::split_tag(t).1)
}

fn matches_query(img: &Image, query: &str) -> bool {
    if img.id.to_lowercase().contains(query) || short_id(&img.id).to_lowercase().contains(query) {
        return true;
    }
    if img.is_dangling() && ("dangling".contains(query) || "<none>".contains(query)) {
        return true;
    }
    img.tags.iter().any(|t| t.to_lowercase().contains(query)) || img.digests.iter().any(|d| d.to_lowercase().contains(query))
}

fn compare(a: &Image, b: &Image, column: &str) -> Ordering {
    match column {
        "repository" => a.is_dangling().cmp(&b.is_dangling()).then_with(|| natural_cmp(repository(a), repository(b))),
        "tag" => a.is_dangling().cmp(&b.is_dangling()).then_with(|| natural_cmp(tag_label(a), tag_label(b))),
        "id" => short_id(&a.id).cmp(short_id(&b.id)),
        "size" => a.size.cmp(&b.size),
        "created" => b.created.cmp(&a.created),
        "in_use" => a.containers.cmp(&b.containers),
        _ => natural_cmp(repository(a), repository(b)),
    }
}

/// Validates a Docker image reference for `pull` (`allow_digest = true`) or `tag` (`false`).
pub fn validate_image_reference(input: &str, allow_digest: bool) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Enter an image name, such as postgres:17.".into());
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Spaces aren't allowed in an image reference.".into());
    }
    let (name_and_tag, digest) = match trimmed.split_once('@') {
        Some((before, digest)) => {
            if !allow_digest {
                return Err("A tag can't include an @digest.".into());
            }
            (before, Some(digest))
        }
        None => (trimmed, None),
    };
    if let Some(digest) = digest {
        let Some((algo, hex)) = digest.split_once(':') else {
            return Err("Digest must look like sha256:<hex>.".into());
        };
        if algo.is_empty() || !algo.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '.' | '_' | '-')) {
            return Err("Digest algorithm must be lowercase letters or digits (for example sha256).".into());
        }
        if hex.len() < 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Digest must be at least 32 hex characters.".into());
        }
    }
    if name_and_tag.is_empty() {
        return Err("Include a repository name before @digest.".into());
    }
    let (repo, tag) = match name_and_tag.rsplit_once(':') {
        Some((repo, tag)) if !tag.contains('/') => (repo, Some(tag)),
        _ => (name_and_tag, None),
    };
    if repo.is_empty() {
        return Err("Include a repository name before the tag.".into());
    }
    let segments: Vec<&str> = repo.split('/').collect();
    if segments.iter().any(|s| s.is_empty()) {
        return Err("Repository path can't have empty segments.".into());
    }
    let has_registry = segments.len() > 1 && (segments[0].contains('.') || segments[0].contains(':') || segments[0] == "localhost");
    let path_segments = if has_registry {
        let host = segments[0];
        if !host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':')) {
            return Err("Registry hostname contains an invalid character.".into());
        }
        if let Some((_, port)) = host.rsplit_once(':')
            && (port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err("Registry port must be digits only.".into());
        }
        &segments[1..]
    } else {
        &segments[..]
    };
    for seg in path_segments {
        if seg.chars().any(|c| c.is_ascii_uppercase()) {
            return Err("Repository names must be lowercase.".into());
        }
        if !seg.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-')) {
            return Err("Repository names can use lowercase letters, digits, '.', '_' and '-'.".into());
        }
        if seg.starts_with(['.', '_', '-']) || seg.ends_with(['.', '_', '-']) {
            return Err("Repository path segments must start and end with a letter or digit.".into());
        }
    }
    if let Some(tag) = tag {
        if tag.is_empty() {
            return Err("Enter a tag after ':', or remove the trailing ':'.".into());
        }
        if tag.len() > 128 {
            return Err("Tags can be at most 128 characters.".into());
        }
        if tag.starts_with(['.', '-']) {
            return Err("Tags can't start with '.' or '-'.".into());
        }
        if !tag.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')) {
            return Err("Tags can use letters, digits, '_', '.' and '-'.".into());
        }
    }
    Ok(trimmed.to_owned())
}

/// Strips Docker / BuildKit shell wrapper noise from a layer's `created_by` string and splits off
/// the Dockerfile instruction when present.
pub fn clean_layer_command(raw: &str) -> (Option<&'static str>, String) {
    let mut s = raw.trim();
    if let Some(rest) = s.strip_suffix("# buildkit") {
        s = rest.trim_end();
    }
    // Strip leading `RUN ` when BuildKit wraps build-arg exports right after it.
    let had_run = if let Some(rest) = s.strip_prefix("RUN ") {
        s = rest.trim_start();
        true
    } else {
        false
    };
    // Strip BuildKit / legacy build-arg prelude `|N KEY=VAL ... /bin/sh -c ...`.
    if s.starts_with('|')
        && let Some(pos) = s.find("/bin/sh -c ")
    {
        s = s[pos + "/bin/sh -c ".len()..].trim_start();
        let cleaned = collapse_spaces(s);
        return (Some("RUN"), cleaned);
    }
    if let Some(rest) = s.strip_prefix("/bin/sh -c #(nop)") {
        s = rest.trim_start();
    } else if let Some(rest) = s.strip_prefix("/bin/sh -c ") {
        return (Some("RUN"), collapse_spaces(rest.trim()));
    } else if had_run {
        return (Some("RUN"), collapse_spaces(s));
    }

    const INSTRUCTIONS: &[&str] = &[
        "ADD",
        "ARG",
        "CMD",
        "COPY",
        "ENTRYPOINT",
        "ENV",
        "EXPOSE",
        "HEALTHCHECK",
        "LABEL",
        "ONBUILD",
        "RUN",
        "SHELL",
        "STOPSIGNAL",
        "USER",
        "VOLUME",
        "WORKDIR",
    ];
    for &instr in INSTRUCTIONS {
        if let Some(rest) = s.strip_prefix(instr)
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            return (Some(instr), collapse_spaces(rest.trim()));
        }
    }
    (None, collapse_spaces(s))
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out.trim().to_owned()
}

/// Images removed by `PruneImages { all }`, and the bytes they would free.
pub fn prune_preview(app: &App, all: bool) -> (Vec<&Image>, u64) {
    let matching: Vec<&Image> = app.docker.images.iter().filter(|img| img.containers == 0 && (all || img.is_dangling())).collect();
    let summed: u64 = matching.iter().map(|img| img.size).sum();
    let reclaimable = if all { app.docker.disk.map_or(summed, |d| d.images.reclaimable) } else { summed };
    (matching, reclaimable)
}

fn ask_remove(app: &mut App, id: &str) {
    let Some(img) = image_by_id(&app.docker, id) else { return };
    let name = img.display_name().to_owned();
    let img_id = img.id.clone();
    let users = containers_using(&app.docker, img);
    let in_use = img.containers > 0 || !users.is_empty();
    let multi_tag = img.tags.len() > 1;

    if in_use || multi_tag {
        let mut reasons = Vec::new();
        if in_use {
            let count = img.containers.max(users.len());
            let names: Vec<&str> = users.iter().take(3).map(|c| c.name.as_str()).collect();
            let list = if names.is_empty() {
                String::new()
            } else if users.len() > 3 {
                format!(" ({}, and {} more)", names.join(", "), users.len() - 3)
            } else {
                format!(" ({})", names.join(", "))
            };
            reasons.push(format!(
                "Used by {}{list}. Docker won't remove an image that containers still reference unless you force it.",
                format::count(count, "container")
            ));
        }
        if multi_tag {
            reasons.push(format!("This image has {} tags. Removing it by ID requires forcing removal of all tags.", img.tags.len()));
        }
        let body = reasons.join(" ");
        let confirm = Confirm::new(format!("Remove {name}?"), body, "Remove", move |s, force| {
            let id = img_id.clone();
            s.start(id.clone(), format!("Removing {name}"), |op| DockerCommand::RemoveImage { op, id, force });
        })
        .option("Force remove anyway", false);
        app.ask(confirm);
    } else {
        let confirm = Confirm::new(
            format!("Remove {name}?"),
            "The image will be deleted from this machine. You can pull it again later.",
            "Remove",
            move |s, _| {
                let id = img_id.clone();
                s.start(id.clone(), format!("Removing {name}"), |op| DockerCommand::RemoveImage { op, id, force: false });
            },
        );
        app.ask(confirm);
    }
}

fn submit_pull(app: &mut App) {
    if !app.pages.images.pull.open || app.pages.images.pull.op.is_some() {
        return;
    }
    match validate_image_reference(&app.pages.images.pull.reference.text, true) {
        Ok(reference) => {
            app.pages.images.pull.error = None;
            let op_id =
                app.start(reference.clone(), format!("Pulling {reference}"), |op| DockerCommand::Pull { op, reference: reference.clone() });
            app.pages.images.pull.op = Some(op_id);
        }
        Err(err) => {
            app.pages.images.pull.error = Some(err);
        }
    }
}

fn submit_tag(app: &mut App) {
    if !app.pages.images.tag.open {
        return;
    }
    match validate_image_reference(&app.pages.images.tag.reference.text, false) {
        Ok(reference) => {
            let id = app.pages.images.tag.id.clone();
            app.pages.images.tag.open = false;
            app.pages.images.tag.error = None;
            let label = short_id(&id).to_owned();
            app.start(id.clone(), format!("Tagging {label}"), |op| DockerCommand::TagImage { op, id, reference });
        }
        Err(err) => {
            app.pages.images.tag.error = Some(err);
        }
    }
}

// View

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let page = &app.pages.images;
    let connected = app.docker.engine.is_connected() && app.docker.loaded;
    let room = ui.room(app, page.open.is_some());
    let total_size: u64 = app.docker.images.iter().map(|i| i.size).sum();
    let subtitle = if app.docker.images.is_empty() {
        "0 images".to_owned()
    } else {
        format!("{} · {}", format::count(app.docker.images.len(), "image"), format::bytes(total_size))
    };

    let mode_filter =
        SegmentedControl::new(&["All", "In use", "Unused"], Some(page.filter as usize)).label("Show").on_pick(|s: &mut App, i, _| {
            s.pages.images.filter = [Filter::All, Filter::InUse, Filter::Unused][i];
            s.changed();
        });
    let filters = if room < 480.0 {
        col()
            .w_full()
            .gap(6.0)
            .child(narrow_search(k, &page.query, "Filter images", |s| &mut s.pages.images.query))
            .child(mode_filter.width(None).build(k))
    } else {
        row()
            .gap(8.0)
            .center_y()
            .child(widgets::search(k, &page.query, "Filter images", |s| &mut s.pages.images.query))
            .child(mode_filter.build(k))
    };

    let body = widgets::docker_gate(app, k).unwrap_or_else(|| {
        if app.docker.images.is_empty() {
            let pull = widgets::primary(k, "Pull image", &icons::DOWNLOAD, open_pull);
            widgets::empty(
                k,
                &icons::IMAGES,
                "No images yet",
                "Pull an image from a registry or build one locally to see it here.",
                Some(pull),
            )
        } else if page.rows.is_empty() {
            widgets::empty(k, &icons::SEARCH, "Nothing matches", "Try another repository, tag or ID, or switch filters.", None)
        } else {
            table(app, ui)
        }
    });

    pull_dialog(app, ui);
    tag_dialog(app, ui);
    prune_dialog(app, ui);

    let mut view = PageView::new(Route::Images.title(), body).inspector(inspector(app, k));
    if connected {
        view = view.filters(filters);
        if room >= 420.0 {
            view = view.subtitle(subtitle);
        }
        if room < 360.0 {
            if !app.docker.images.is_empty() {
                view = view.action(widgets::icon_button(k, &icons::BROOM, "Prune unused images", open_prune).key("images-prune"));
            }
            view = view.action(widgets::icon_button(k, &icons::DOWNLOAD, "Pull image", open_pull).key("images-pull"));
        } else {
            if !app.docker.images.is_empty() {
                view = view.action(widgets::secondary(k, "Prune…", &icons::BROOM, open_prune).key("images-prune"));
            }
            view = view.action(widgets::primary(k, "Pull image", &icons::DOWNLOAD, open_pull).key("images-pull"));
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
    let room = ui.room(app, app.pages.images.open.is_some());
    let table = Table::new(
        |s: &App| &s.pages.images.table,
        |s: &mut App| &mut s.pages.images.table,
        |s: &App| s.pages.images.rows.len(),
        |s: &App, i| Cow::Borrowed(at(s, i).map_or("", |img| img.id.as_str())),
    )
    .name("Images")
    .column(TableColumn::new("repository", "Repository").flex(2.2).min(120.0).sortable());
    let table = if room >= 380.0 { table.column(TableColumn::new("tag", "Tag").width(132.0).min(80.0).sortable()) } else { table };
    let table = if room >= 780.0 { table.column(TableColumn::new("id", "ID").width(124.0).min(112.0).sortable()) } else { table };
    let table = if room >= 270.0 {
        table.column(TableColumn::new("size", "Size").width(88.0).min(70.0).align(Align::End).sortable())
    } else {
        table
    };
    let table = if room >= 640.0 {
        table.column(TableColumn::new("created", "Created").width(88.0).min(68.0).align(Align::End).sortable())
    } else {
        table
    };
    let table = if room >= 490.0 { table.column(TableColumn::new("in_use", "In use").width(114.0).min(82.0).sortable()) } else { table };
    let table = table
        .cell(move |s: &App, i, column| at(s, i).map_or_else(|| Cell::text(""), |img| cell(s, img, column, &cells)))
        .row(|s: &App, i, el| {
            let Some(id) = at(s, i).map(|img| img.id.clone()) else { return el };
            el.on_secondary_press(move |s: &mut App, press, _| {
                s.pages.images.table.select(id.clone());
                s.pages.images.menu = Some((id.clone(), press));
            })
        })
        .on_sort(|s: &mut App, _, _, _| s.changed())
        .on_select(|s: &mut App, id, _| {
            s.pages.images.open = Some(id.to_owned());
            s.changed();
        })
        .build(app, k);
    row_menu(app, ui, table)
}

fn at(app: &App, row: usize) -> Option<&Image> {
    app.docker.images.get(*app.pages.images.rows.get(row)?)
}

fn cell(app: &App, img: &Image, column: &str, k: &Kit) -> Cell {
    match column {
        "repository" => {
            if img.is_dangling() {
                Cell::el(
                    row()
                        .gap(6.0)
                        .center_y()
                        .min_w(0.0)
                        .child(text("<none>").font(k.ty.text_small).color(k.c.text_muted).truncate().shrink().min_w(0.0))
                        .child(widgets::badge(k, "Dangling")),
                )
            } else {
                let mut name = row()
                    .gap(6.0)
                    .center_y()
                    .min_w(0.0)
                    .child(text(repository(img)).font(k.ty.text_small_medium).color(k.c.text_base).truncate().shrink().min_w(0.0));
                if img.tags.len() > 1 {
                    name = name.child(widgets::badge(k, format!("+{}", img.tags.len() - 1)));
                }
                Cell::el(name)
            }
        }
        "tag" => {
            if img.is_dangling() {
                Cell::text("<none>").muted()
            } else {
                Cell::text(tag_label(img)).mono()
            }
        }
        "id" => Cell::text(short_id(&img.id)).mono().muted(),
        "size" => Cell::text(format::bytes(img.size)).mono(),
        "created" => Cell::text(img.created.map_or_else(String::new, |at| format::ago(at, app.now))).muted(),
        _ => Cell::el(match app.busy(&img.id) {
            Some(op) => widgets::busy(k, op.op.title.split(' ').next().unwrap_or_default()),
            None if img.containers > 0 => widgets::status(k, Tone::Good, format::count(img.containers, "container")),
            None => widgets::status(k, Tone::Idle, "Unused"),
        }),
    }
}

fn row_menu(app: &App, ui: &mut Ui, table: El) -> El {
    let target = app.pages.images.menu.as_ref();
    let img = target.and_then(|(id, _)| image_by_id(&app.docker, id));
    let mut menu = context_menu("image-menu", table, target.map(|(_, press)| *press)).on_close(|s: &mut App| s.pages.images.menu = None);
    if let Some(img) = img {
        let reference = img.display_name().to_owned();
        let id = img.id.clone();
        let run_ref = reference.clone();
        menu = menu
            .item(MenuItem::new("Run container…").icon(&icons::PLAY).on_select_tx(move |s: &mut App, tx| {
                s.pages.images.menu = None;
                open_run_from_image(s, run_ref.clone(), tx);
            }))
            .item(MenuItem::new("Tag…").icon(&icons::TAG).on_select({
                let img = img.clone();
                move |s: &mut App| {
                    s.pages.images.menu = None;
                    open_tag(s, &img);
                }
            }))
            .separator()
            .item(MenuItem::new("Copy reference").icon(&icons::COPY).on_select_tx(move |s: &mut App, tx| {
                s.pages.images.menu = None;
                s.copy(reference.clone(), "image reference", tx);
            }))
            .item(MenuItem::new("Copy ID").icon(&icons::COPY).on_select_tx({
                let id = id.clone();
                move |s: &mut App, tx| {
                    s.pages.images.menu = None;
                    s.copy(id.clone(), "image ID", tx);
                }
            }))
            .separator()
            .item(MenuItem::new("Remove…").icon(&icons::TRASH).danger(true).on_select(move |s: &mut App| {
                s.pages.images.menu = None;
                ask_remove(s, &id);
            }));
    }
    menu.build(ui.k, &mut ui.layer)
}

// Inspector

fn inspector(app: &App, k: &Kit) -> Option<El> {
    let page = &app.pages.images;
    let img = image_by_id(&app.docker, page.open.as_deref()?)?;
    let title = if img.is_dangling() { "Dangling image".to_owned() } else { repository(img).to_owned() };
    let subtitle = if img.is_dangling() {
        short_id(&img.id).to_owned()
    } else {
        format!("{}:{} · {}", repository(img), tag_label(img), short_id(&img.id))
    };
    let status = match app.busy(&img.id) {
        Some(op) => widgets::busy(k, op.op.title.clone()),
        None if img.containers > 0 => widgets::status(k, Tone::Good, format::count(img.containers, "container")),
        None if img.is_dangling() => widgets::status(k, Tone::Warn, "Dangling"),
        None => widgets::status(k, Tone::Idle, "Unused"),
    };

    let run_ref = img.display_name().to_owned();
    let copy_ref = img.display_name().to_owned();
    let tag_img = img.clone();
    let remove_id = img.id.clone();
    let actions = vec![
        widgets::icon_button(k, &icons::PLAY, "Run container", move |s: &mut App, tx: &mut Tx| {
            open_run_from_image(s, run_ref.clone(), tx);
        })
        .key("image-run"),
        widgets::icon_button(k, &icons::TAG, "Add tag", move |s: &mut App| open_tag(s, &tag_img)).key("image-tag"),
        widgets::icon_button(k, &icons::COPY, "Copy reference", move |s: &mut App, tx: &mut Tx| {
            s.copy(copy_ref.clone(), "image reference", tx);
        })
        .key("image-copy"),
        widgets::icon_button(k, &icons::TRASH, "Remove image", move |s: &mut App| ask_remove(s, &remove_id)).key("image-remove"),
    ];

    let tabs = SegmentedControl::new(&["Details", "Layers", "Config", "JSON"], Tab::ALL.iter().position(|t| *t == page.tab))
        .label("Image details")
        .as_tabs()
        .width(None)
        .on_pick(|s: &mut App, i, _| {
            s.pages.images.tab = Tab::ALL[i];
            s.changed();
        })
        .build(k);

    let body = match page.tab {
        Tab::Details => details_tab(app, img, k),
        Tab::Layers => layers_tab(app, img, k),
        Tab::Config => config_tab(app, img, k),
        Tab::Json => json_tab(app, img, k),
    };

    let inspector = Inspector { title, subtitle, status, actions, tabs: Some(tabs), body };
    Some(inspector.build(k, |s: &mut App, _: &mut Tx| {
        s.pages.images.open = None;
        s.changed();
    }))
}

fn details_tab(app: &App, img: &Image, k: &Kit) -> El {
    let d = image_details(&app.docker, &img.id);
    let platform = d
        .map(|d| match (d.os.is_empty(), d.arch.is_empty()) {
            (false, false) => format!("{}/{}", d.os, d.arch),
            (false, true) => d.os.clone(),
            (true, false) => d.arch.clone(),
            (true, true) => String::new(),
        })
        .unwrap_or_default();

    let mut sections = vec![widgets::section(
        k,
        "Image",
        widgets::facts(
            k,
            [
                ("ID", short_id(&img.id).to_owned()),
                ("Size", format::bytes(img.size)),
                ("Created", img.created.map(|at| format::ago(at, app.now)).unwrap_or_default()),
                ("Platform", platform),
                ("Author", d.map(|d| d.author.clone()).unwrap_or_default()),
            ],
        ),
    )];

    if !img.tags.is_empty() {
        let list = img.tags.iter().fold(col().w_full().gap(6.0), |list, t| {
            let copy_val = t.clone();
            list.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(text(t.clone()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true).grow(1.0).min_w(0.0))
                    .child(widgets::icon_button(k, &icons::COPY, "Copy tag", move |s: &mut App, tx: &mut Tx| {
                        s.copy(copy_val.clone(), "tag", tx);
                    })),
            )
        });
        sections.push(widgets::section(k, "Tags", list));
    }

    let users = containers_using(&app.docker, img);
    let container_list = if users.is_empty() {
        widgets::muted(k, "No containers use this image.")
    } else {
        users.into_iter().fold(col().w_full().gap(6.0), |list, c| {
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
        })
    };
    sections.push(widgets::section(k, "Containers", container_list));

    if !img.digests.is_empty() {
        let list = img.digests.iter().fold(col().w_full().gap(6.0), |list, digest| {
            list.child(text(digest.clone()).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().selectable(true))
        });
        sections.push(widgets::section(k, "Digests", list));
    }

    if !img.labels.is_empty() {
        sections.push(widgets::section(k, "Labels", kv_list(k, &img.labels)));
    }

    widgets::inspector_body(k, "image-details", sections)
}

fn layers_tab(app: &App, img: &Image, k: &Kit) -> El {
    let Some(d) = image_details(&app.docker, &img.id) else {
        return widgets::loading(k, "Loading layers…");
    };
    if d.layers.is_empty() {
        return widgets::empty(k, &icons::LAYERS, "No layer history", "Docker didn't return layer history for this image.", None);
    }
    let layer_total: u64 = d.layers.iter().map(|l| l.size).sum();
    let denom = layer_total.max(img.size).max(1) as f32;
    let summary = row()
        .key("layers-summary")
        .w_full()
        .center_y()
        .child(widgets::muted(k, format::count(d.layers.len(), "layer")))
        .child(el().grow(1.0))
        .child(text(format::bytes(layer_total.max(img.size))).font(k.ty.mono).color(k.c.text_base));

    let list = d
        .layers
        .iter()
        .enumerate()
        .fold(col().key("layers-list").w_full().gap(8.0), |list, (idx, layer)| list.child(layer_card(idx, layer, denom, app.now, k)));
    widgets::inspector_body(k, "image-layers", [summary, list])
}

fn layer_card(index: usize, layer: &ImageLayer, total_bytes: f32, now: jiff::Timestamp, k: &Kit) -> El {
    let (instr, command) = clean_layer_command(&layer.created_by);
    let share = (layer.size as f32 / total_bytes).clamp(0.0, 1.0);
    let pct = f64::from(share) * 100.0;

    let mut head = row().w_full().gap(6.0).center_y().child(text(format!("#{}", index + 1)).font(k.ty.mono).color(k.c.text_muted));
    if let Some(instr) = instr {
        head = head.child(widgets::badge(k, instr));
    }
    if let Some(at) = layer.created {
        head = head.child(text(format::ago(at, now)).font(k.ty.small).color(k.c.text_muted).truncate());
    }
    head = head.child(el().grow(1.0));
    if layer.size > 0 {
        head = head
            .child(text(format::percent(pct)).font(k.ty.small).color(k.c.text_muted))
            .child(text(format::bytes(layer.size)).font(k.ty.mono).color(k.c.text_base));
    } else {
        head = head.child(text("0 B").font(k.ty.mono).color(k.c.text_muted));
    }

    let mut card = widgets::card(k).key(format!("layer-{index}")).w_full().padding(10.0).gap(6.0).child(head);
    if !command.is_empty() {
        card = card.child(text(command).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true));
    } else if !layer.comment.is_empty() {
        card = card.child(text(layer.comment.clone()).font(k.ty.small).color(k.c.text_muted).wrap());
    }
    if layer.size > 0 {
        card = card.child(widgets::meter(k, share, theme::tokens(k).docker));
    }
    card
}

fn config_tab(app: &App, img: &Image, k: &Kit) -> El {
    let Some(d) = image_details(&app.docker, &img.id) else {
        return widgets::loading(k, "Loading configuration…");
    };
    let runtime = [
        ("Entrypoint", d.entrypoint.join(" ")),
        ("Command", d.cmd.join(" ")),
        ("Working folder", d.working_dir.clone()),
        ("User", d.user.clone()),
    ];
    let mut sections = Vec::new();
    if runtime.iter().any(|(_, v)| !v.is_empty()) {
        sections.push(widgets::section(k, "Runtime", widgets::facts(k, runtime)));
    }
    if !d.exposed_ports.is_empty() {
        let ports = d.exposed_ports.iter().fold(row().w_full().gap(6.0).wrap(), |r, p| r.child(widgets::badge(k, p.clone())));
        sections.push(widgets::section(k, "Exposed ports", ports));
    }
    if !d.env.is_empty() {
        let list = d.env.iter().fold(col().w_full().gap(8.0), |list, (key, val)| {
            list.child(
                col()
                    .w_full()
                    .gap(2.0)
                    .child(text(key.clone()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true))
                    .child(text(val.clone()).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().selectable(true)),
            )
        });
        sections.push(widgets::section(k, "Environment", list));
    }
    if sections.is_empty() {
        return widgets::empty(k, &icons::SETTINGS, "No configuration", "This image doesn't set runtime options.", None);
    }
    widgets::inspector_body(k, "image-config", sections)
}

fn json_tab(app: &App, img: &Image, k: &Kit) -> El {
    let Some(d) = image_details(&app.docker, &img.id) else {
        return widgets::loading(k, "Loading image JSON…");
    };
    if d.raw_json.is_empty() {
        return widgets::empty(k, &icons::CONSOLE, "No raw JSON", "Docker didn't return raw inspection JSON for this image.", None);
    }
    let raw = d.raw_json.clone();
    let header = row().w_full().center_y().child(widgets::heading(k, "docker inspect")).child(el().grow(1.0)).child(widgets::secondary(
        k,
        "Copy JSON",
        &icons::COPY,
        move |s: &mut App, tx: &mut Tx| {
            s.copy(raw.clone(), "image JSON", tx);
        },
    ));
    widgets::inspector_body(k, "image-json", [header, widgets::code_block(k, d.raw_json.clone())])
}

fn kv_list(k: &Kit, map: &std::collections::BTreeMap<String, String>) -> El {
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

fn pull_dialog(app: &App, ui: &mut Ui) {
    let dialog = &app.pages.images.pull;
    if !dialog.open {
        return;
    }
    let k = ui.k;
    let running = dialog.op.and_then(|id| app.ops.get(&id));
    let busy = running.is_some();

    let input = TextInput::new(&dialog.reference)
        .label("Image reference")
        .placeholder("e.g. postgres:17 or ghcr.io/org/app:v1")
        .width(None)
        .disabled(busy)
        .invalid(dialog.error.is_some() && !busy)
        .on_edit(|s: &mut App| &mut s.pages.images.pull.reference)
        .on_change(|s: &mut App, _| s.pages.images.pull.error = None)
        .on_submit(|s: &mut App, _| submit_pull(s))
        .build(k);

    let field = Field::new()
        .label("Image reference")
        .suffix("Defaults to the latest tag on Docker Hub when no registry or tag is given.")
        .error_opt(if busy { None } else { dialog.error.as_deref() })
        .control(input)
        .build(k);

    let mut content = col().w_full().gap(12.0).child(field);
    if let Some(running) = running {
        let mut box_el =
            widgets::card(k).w_full().padding(12.0).gap(8.0).child(
                row().w_full().gap(8.0).center_y().child(widgets::spinner(k)).child(
                    text(running.op.title.clone()).font(k.ty.text_small_medium).color(k.c.text_base).truncate().grow(1.0).min_w(0.0),
                ),
            );
        if !running.message.is_empty() {
            box_el = box_el.child(text(running.message.clone()).font(k.ty.small).color(k.c.text_muted).wrap());
        }
        if let Some(fraction) = running.fraction {
            box_el = box_el.child(widgets::meter(k, fraction, k.c.text_accent));
        }
        content = content.child(box_el);
    }

    let cancel_label = if busy { "Hide" } else { "Cancel" };
    let cancel = Button::new(cancel_label)
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut App| s.pages.images.pull.open = false)
        .build(k)
        .key("pull-cancel");
    let submit = Button::new(if busy { "Pulling…" } else { "Pull" })
        .variant(ButtonVariant::Contrast)
        .disabled(busy || dialog.reference.text.trim().is_empty())
        .on_press(submit_pull)
        .build(k)
        .key("pull-submit");

    Dialog::new("pull-image", "Pull image")
        .description("Download an image from a container registry.")
        .width(460.0)
        .fit()
        .body_padded(true)
        .open(true)
        .on_close(|s: &mut App| s.pages.images.pull.open = false)
        .child(content)
        .footer(row().w_full().gap(8.0).justify_end().child(cancel).child(submit))
        .build(k, &mut ui.layer);
}

fn tag_dialog(app: &App, ui: &mut Ui) {
    let dialog = &app.pages.images.tag;
    if !dialog.open {
        return;
    }
    let k = ui.k;
    let input = TextInput::new(&dialog.reference)
        .label("New tag")
        .placeholder("e.g. myapp:dev or localhost:5000/myapp:v1")
        .width(None)
        .invalid(dialog.error.is_some())
        .on_edit(|s: &mut App| &mut s.pages.images.tag.reference)
        .on_change(|s: &mut App, _| s.pages.images.tag.error = None)
        .on_submit(|s: &mut App, _| submit_tag(s))
        .build(k);

    let field = Field::new()
        .label("Repository and tag")
        .suffix("Adds another name pointing at the same image without copying layers.")
        .error_opt(dialog.error.as_deref())
        .control(input)
        .build(k);

    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut App| s.pages.images.tag.open = false)
        .build(k)
        .key("tag-cancel");
    let submit = Button::new("Add tag")
        .variant(ButtonVariant::Contrast)
        .disabled(dialog.reference.text.trim().is_empty())
        .on_press(submit_tag)
        .build(k)
        .key("tag-submit");

    Dialog::new("tag-image", format!("Tag {}", dialog.current))
        .description(format!("Image {}", short_id(&dialog.id)))
        .width(440.0)
        .fit()
        .body_padded(true)
        .open(true)
        .on_close(|s: &mut App| s.pages.images.tag.open = false)
        .child(field)
        .footer(row().w_full().gap(8.0).justify_end().child(cancel).child(submit))
        .build(k, &mut ui.layer);
}

fn prune_dialog(app: &App, ui: &mut Ui) {
    let dialog = app.pages.images.prune;
    if !dialog.open {
        return;
    }
    let k = ui.k;
    let (matching, reclaimable) = prune_preview(app, dialog.all);
    let count = matching.len();

    let mode = SegmentedControl::new(&["Dangling only", "All unused"], Some(usize::from(dialog.all)))
        .label("Images to prune")
        .width(None)
        .on_pick(|s: &mut App, i, _| {
            s.pages.images.prune.all = i == 1;
        })
        .build(k);

    let summary_text = if count == 0 {
        if dialog.all {
            "Every local image is currently referenced by a container.".to_owned()
        } else {
            "There are no dangling untagged images to remove.".to_owned()
        }
    } else {
        let kind = if dialog.all { "unused image" } else { "dangling image" };
        format!("Removes {} and frees about {}.", format::count(count, kind), format::bytes(reclaimable))
    };

    let callout = Callout::neutral()
        .title(if count == 0 { "Nothing to prune".to_owned() } else { format!("Frees {}", format::bytes(reclaimable)) })
        .description(summary_text)
        .build(k);

    let mut content = col().w_full().gap(12.0).child(mode).child(callout);
    if !matching.is_empty() {
        let mut list = col().w_full().gap(6.0);
        for img in matching.iter().take(6) {
            let name = if img.is_dangling() { format!("<none> ({})", short_id(&img.id)) } else { img.display_name().to_owned() };
            list = list.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(text(name).font(k.ty.mono).color(k.c.text_base).truncate().grow(1.0).min_w(0.0))
                    .child(text(format::bytes(img.size)).font(k.ty.mono).color(k.c.text_muted)),
            );
        }
        if matching.len() > 6 {
            list = list.child(widgets::muted(k, format!("and {} more", matching.len() - 6)));
        }
        content = content.child(widgets::card(k).w_full().padding(10.0).child(list));
    }

    let all = dialog.all;
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut App| s.pages.images.prune.open = false)
        .build(k)
        .key("prune-images-cancel");
    let act = Button::new("Prune images")
        .variant(ButtonVariant::Danger)
        .control_size(ControlSize::Regular)
        .disabled(count == 0)
        .on_press(move |s: &mut App| {
            s.pages.images.prune.open = false;
            s.start("prune-images", "Pruning images", |op| DockerCommand::PruneImages { op, all });
        })
        .build(k)
        .key("prune-images-yes");

    Dialog::alert("prune-images", "Prune images")
        .description("Remove unused images to reclaim disk space. You can pull them again later.")
        .width(460.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .open(true)
        .on_close(|s: &mut App| s.pages.images.prune.open = false)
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
    fn filters_and_sorts_images_by_size() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Images);
        assert_eq!(app.pages.images.rows.len(), app.docker.images.len());

        app.pages.images.filter = Filter::Unused;
        app.changed();
        assert!(!app.pages.images.rows.is_empty());
        assert!(app.pages.images.rows.iter().all(|&i| app.docker.images[i].containers == 0));

        app.pages.images.filter = Filter::InUse;
        app.changed();
        assert!(app.pages.images.rows.iter().all(|&i| app.docker.images[i].containers > 0));

        app.pages.images.filter = Filter::All;
        app.pages.images.table.set_sort("size", SortDir::Descending);
        app.changed();
        let sizes: Vec<u64> = (0..app.pages.images.rows.len()).filter_map(|i| at(&app, i)).map(|img| img.size).collect();
        assert!(sizes.is_sorted_by(|a, b| a >= b));
    }

    #[test]
    fn validates_image_references_for_pull_and_tag() {
        for ok in [
            "postgres",
            "postgres:17.6",
            "docker.io/library/redis:8.2",
            "localhost:5000/my-app/web:v1.2.3",
            "ghcr.io/org/svc:main-ABC_1",
            "mcr.microsoft.com/dotnet/aspnet:11.0",
        ] {
            assert!(validate_image_reference(ok, true).is_ok(), "{ok} should be valid for pull");
            assert!(validate_image_reference(ok, false).is_ok(), "{ok} should be valid for tag");
        }
        let digest = "redis@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assert!(validate_image_reference(digest, true).is_ok());
        assert!(validate_image_reference(digest, false).is_err());

        for bad in ["", "   ", "MyApp:latest", "redis:1 2", "redis:", "redis:-bad", "a//b:1", "localhost:abc/app:1", "redis@sha256:short"] {
            assert!(validate_image_reference(bad, true).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn cleans_layer_commands_and_extracts_instruction() {
        assert_eq!(clean_layer_command("/bin/sh -c #(nop)  ENV PG_MAJOR=17"), (Some("ENV"), "PG_MAJOR=17".into()));
        assert_eq!(
            clean_layer_command("/bin/sh -c apt-get update && apt-get install -y ca-certificates # buildkit"),
            (Some("RUN"), "apt-get update && apt-get install -y ca-certificates".into())
        );
        assert_eq!(
            clean_layer_command("RUN |2 TARGETARCH=amd64 VERSION=11.0 /bin/sh -c set -eux; echo hi # buildkit"),
            (Some("RUN"), "set -eux; echo hi".into())
        );
        assert_eq!(clean_layer_command("COPY ./bin /usr/local/bin # buildkit"), (Some("COPY"), "./bin /usr/local/bin".into()));
    }

    #[test]
    fn prune_preview_distinguishes_dangling_from_all_unused() {
        let app = demo::app(Backend::Null);
        let (dangling, dangling_bytes) = prune_preview(&app, false);
        let (all_unused, all_bytes) = prune_preview(&app, true);
        assert_eq!(dangling.len(), 1);
        assert!(dangling[0].is_dangling());
        assert_eq!(dangling_bytes, 318_000_000);
        assert_eq!(all_unused.len(), 2);
        assert_eq!(all_bytes, 550_000_000);
    }

    #[test]
    fn show_selects_image_and_closes_when_removed() {
        let mut app = demo::app(Backend::Null);
        let id = app.docker.images[0].id.clone();
        show(&mut app, &id);
        assert_eq!(app.route, Route::Images);
        assert_eq!(app.pages.images.open.as_deref(), Some(id.as_str()));
        app.apply(innovate_core::Event::Images(Vec::new()));
        assert_eq!(app.pages.images.open, None);
    }
}
