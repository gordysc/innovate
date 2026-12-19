//! Live console output for the selected AppHost: all resources interleaved or one at a time.

use std::collections::{BTreeMap, HashSet};

use innovate_core::{LogSource, NoticeLevel, format};
use rune::{El, Key, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{
    AnsiLog, AnsiMatch, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, LogView, Select, SelectAppearance,
    SelectOption, SelectState, TextInput, natural_cmp,
};

use crate::app::{App, Route};
use crate::console::ConsoleFilter;
use crate::icons;
use crate::theme;
use crate::ui::widgets;
use crate::ui::{PageView, Ui};

const ALL_RESOURCES: &str = "";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SyncKey {
    host: Option<String>,
    line_count: usize,
    first_at: Option<i128>,
    last_at: Option<i128>,
    last_len: usize,
    log_rev: u64,
    resource_count: usize,
    resource: Option<String>,
    timestamps: bool,
    query: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResourceChoice {
    id: String,
    label: String,
    detail: Option<String>,
}

pub struct State {
    /// Selected console resource key (`None` = all resources).
    pub resource: Option<String>,
    pub resource_picker: SelectState,
    pub query: TextEdit,
    pub timestamps: bool,
    pub follow: bool,
    pub matches: Vec<AnsiMatch>,
    pub active_match: Option<usize>,
    choices: Vec<ResourceChoice>,
    sync_key: Option<SyncKey>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            resource: None,
            resource_picker: SelectState::default(),
            query: TextEdit::new(""),
            timestamps: false,
            follow: true,
            matches: Vec::new(),
            active_match: None,
            choices: Vec::new(),
            sync_key: None,
        }
    }
}

/// Opens Console filtered to `name` (accepting either full resource name or display name).
pub fn show_for_resource(app: &mut App, name: &str) {
    let resolved = resolve_console_resource(app, name);
    let page = &mut app.pages.console;
    page.resource = Some(resolved);
    page.query.replace_text_recorded("");
    page.active_match = None;
    page.follow = true;
    page.sync_key = None;
    app.navigate(Route::Console);
}

pub fn sync(app: &mut App) {
    let host = app.aspire.selected.clone();
    let source = host.as_ref().map(|p| LogSource::AppHost(p.clone()));
    let (line_count, first_at, last_at, last_len, log_rev) =
        source.as_ref().and_then(|s| app.consoles.get(s)).map_or((0, None, None, 0, 0), |c| {
            let lines = c.lines();
            (
                lines.len(),
                lines.front().and_then(|l| l.at).map(|t| t.as_nanosecond()),
                lines.back().and_then(|l| l.at).map(|t| t.as_nanosecond()),
                lines.back().map_or(0, |l| l.text.len()),
                c.log().revision(),
            )
        });

    // A resource picked before its first line goes by its full name, which its lines may not.
    if let Some(picked) = app.pages.console.resource.clone()
        && line_count != app.pages.console.sync_key.as_ref().map_or(0, |key| key.line_count)
    {
        app.pages.console.resource = Some(resolve_console_resource(app, &picked));
    }

    let key = SyncKey {
        host: host.clone(),
        line_count,
        first_at,
        last_at,
        last_len,
        log_rev,
        resource_count: app.aspire.resources.len(),
        resource: app.pages.console.resource.clone(),
        timestamps: app.pages.console.timestamps,
        query: app.pages.console.query.text.clone(),
    };
    if app.pages.console.sync_key.as_ref() == Some(&key) {
        return;
    }

    // Build resource choices from known resources plus any resource seen in console lines.
    app.pages.console.choices = build_resource_choices(app, source.as_ref());

    // Keep the Console's rendered AnsiLog in sync with resource and timestamp toggles.
    // Text search highlights in place rather than hiding lines, so `query` stays empty here.
    let filter =
        ConsoleFilter { resource: app.pages.console.resource.clone(), query: String::new(), timestamps: app.pages.console.timestamps };
    let matches = if let Some(src) = source.as_ref()
        && let Some(console) = app.consoles.get_mut(src)
    {
        console.set_filter(filter);
        let q = app.pages.console.query.text.trim();
        if q.is_empty() { Vec::new() } else { console.log().find_matches(q, false) }
    } else {
        Vec::new()
    };

    let page = &mut app.pages.console;
    let query_changed = page.sync_key.as_ref().is_none_or(|prev| prev.query != key.query);
    page.matches = matches;
    page.active_match = if page.matches.is_empty() {
        None
    } else if query_changed {
        Some(0)
    } else {
        Some(page.active_match.unwrap_or(0).min(page.matches.len() - 1))
    };

    // Refresh log_rev in the key after set_filter may have rebuilt the AnsiLog.
    let updated_rev = source.as_ref().and_then(|s| app.consoles.get(s)).map_or(0, |c| c.log().revision());
    page.sync_key = Some(SyncKey { log_rev: updated_rev, ..key });
}

/// Resolves a resource's full name or display name to the string carried on console lines.
pub fn resolve_console_resource(app: &App, name: &str) -> String {
    let source = app.aspire.selected.as_ref().map(|p| LogSource::AppHost(p.clone()));
    let console_has = |candidate: &str| {
        source
            .as_ref()
            .and_then(|s| app.consoles.get(s))
            .is_some_and(|c| c.lines().iter().any(|l| l.resource.as_deref() == Some(candidate)))
    };
    if console_has(name) {
        return name.to_owned();
    }
    if let Some(res) = app.aspire.resources.iter().find(|r| r.name == name || r.display_name == name) {
        if console_has(&res.display_name) {
            return res.display_name.clone();
        }
        return res.name.clone();
    }
    name.to_owned()
}

/// One choice for each name that console lines go by, so that picking any of them finds its lines.
fn build_resource_choices(app: &App, source: Option<&LogSource>) -> Vec<ResourceChoice> {
    let lines = source.and_then(|s| app.consoles.get(s)).map(|c| c.lines());
    let on_lines: HashSet<&str> = lines.into_iter().flatten().filter_map(|l| l.resource.as_deref()).collect();

    let mut choices: BTreeMap<&str, ResourceChoice> = BTreeMap::new();
    // Parameters never write anything.
    for r in app.aspire.resources.iter().filter(|r| !r.hidden && !r.is_parameter()) {
        // Aspire leaves out the generated part of a name when only one resource has that display name.
        let id = if on_lines.contains(r.display_name.as_str()) && !on_lines.contains(r.name.as_str()) { &r.display_name } else { &r.name };
        choices.entry(id).or_insert_with(|| ResourceChoice { id: id.clone(), label: r.display_name.clone(), detail: None });
    }
    for name in on_lines {
        choices.entry(name).or_insert_with(|| {
            let known = app.aspire.resources.iter().find(|r| r.name == name);
            ResourceChoice { id: name.to_owned(), label: known.map_or(name, |r| &r.display_name).to_owned(), detail: None }
        });
    }

    let mut choices: Vec<_> = choices.into_values().collect();
    choices.sort_by(|a, b| natural_cmp(&a.label, &b.label).then_with(|| natural_cmp(&a.id, &b.id)));
    // Replicas share a label, so the full name tells them apart.
    for i in 1..choices.len() {
        if choices[i - 1].label == choices[i].label {
            for choice in &mut choices[i - 1..=i] {
                choice.detail = Some(choice.id.clone());
            }
        }
    }
    choices
}

fn step_match(app: &mut App, forward: bool, tx: &mut Tx) {
    let total = app.pages.console.matches.len();
    if total == 0 {
        return;
    }
    let next = match app.pages.console.active_match {
        Some(i) if forward => (i + 1) % total,
        Some(i) => (i + total - 1) % total,
        None => 0,
    };
    app.pages.console.active_match = Some(next);
    app.pages.console.follow = false;
    reveal_active_match(app, tx);
}

fn reveal_active_match(app: &App, tx: &mut Tx) {
    let Some(idx) = app.pages.console.active_match else { return };
    let Some(m) = app.pages.console.matches.get(idx) else { return };
    let Some(host) = app.aspire.selected.as_ref() else { return };
    let Some(console) = app.consoles.get(&LogSource::AppHost(host.clone())) else { return };
    if let Some(row_key) = console.log().row_key(m.line) {
        tx.scroll_center_in("console-log", row_key);
    }
}

fn save_console(app: &mut App, tx: &mut Tx) {
    let Some(host) = app.aspire.selected.clone() else { return };
    let source = LogSource::AppHost(host.clone());
    let text = app.consoles.get(&source).map(|c| c.log().plain_text()).unwrap_or_default();
    if text.is_empty() {
        app.notify(NoticeLevel::Info, "Nothing to save", Some("There are no console lines to write.".into()));
        return;
    }
    let host_name = crate::app::app_host_name(&host);
    let suffix = app.pages.console.resource.as_deref().map_or("all", |r| r);
    let file_name = format!("{host_name}-{suffix}.log").replace(['/', '\\', ' '], "-");
    app.save_log(text, "console output", file_name, tx);
}

// View

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let page = &app.pages.console;
    let source = app.aspire.selected.as_ref().map(|p| LogSource::AppHost(p.clone()));
    let console = source.as_ref().and_then(|s| app.consoles.get(s));
    let shown_lines = console.map_or(0, |c| c.log().line_count());
    let total_lines = console.map_or(0, |c| c.lines().len());

    let subtitle = if total_lines == 0 {
        String::new()
    } else if page.resource.is_some() {
        format!("{} of {}", format::count(shown_lines, "line"), format::thousands(total_lines))
    } else {
        format::count(shown_lines, "line")
    };

    let gate = widgets::aspire_gate(app, k);
    let has_lines = shown_lines > 0;
    let body = gate.unwrap_or_else(|| {
        if total_lines == 0 {
            if app.aspire.resources.is_empty() {
                widgets::loading(k, "Waiting for console output…")
            } else {
                widgets::empty(
                    k,
                    &icons::CONSOLE,
                    "No console output yet",
                    "Lines appear here as your resources write to stdout or stderr.",
                    None,
                )
            }
        } else if shown_lines == 0 {
            let show_all = widgets::secondary(k, "Show all resources", &icons::CONSOLE, |s: &mut App| {
                s.pages.console.resource = None;
                s.changed();
            });
            widgets::empty(k, &icons::CONSOLE, "No output from this resource", "It hasn't written any console lines yet.", Some(show_all))
        } else {
            log_surface(app, ui)
        }
    });

    let mut pv = PageView::new(Route::Console.title(), body);
    if !subtitle.is_empty() {
        pv = pv.subtitle(subtitle);
    }

    // Toolbar actions: Timestamps, Wrap, Follow, Clear, Save.
    pv = pv
        .action(toggle_icon(k, &icons::CLOCK, "Timestamps", page.timestamps, |s: &mut App| {
            s.pages.console.timestamps = !s.pages.console.timestamps;
            s.changed();
        }))
        .action(toggle_icon(k, &icons::WRAP, "Wrap lines", app.settings.wrap_logs, |s: &mut App| {
            s.update_settings(|cfg| cfg.wrap_logs = !cfg.wrap_logs);
        }))
        .action(toggle_icon(
            k,
            if page.follow { &icons::PAUSE } else { &icons::PLAY },
            if page.follow { "Pause following output" } else { "Follow output" },
            !page.follow,
            |s: &mut App, tx: &mut Tx| {
                s.pages.console.follow = !s.pages.console.follow;
                if s.pages.console.follow {
                    tx.scroll_to_bottom("console-log/scroll");
                }
            },
        ))
        .action(
            IconButton::new(&icons::BROOM)
                .variant(IconButtonVariant::GhostMuted)
                .label("Clear console")
                .help("Clear console")
                .disabled(total_lines == 0)
                .on_press(|s: &mut App| {
                    if let Some(host) = s.aspire.selected.as_ref()
                        && let Some(c) = s.consoles.get_mut(&LogSource::AppHost(host.clone()))
                    {
                        c.clear();
                    }
                    s.pages.console.matches.clear();
                    s.pages.console.active_match = None;
                    s.changed();
                })
                .build(k)
                .key("console-clear"),
        )
        .action(
            IconButton::new(&icons::DOWNLOAD)
                .variant(IconButtonVariant::GhostMuted)
                .label("Save to file")
                .help("Save to file")
                .disabled(!has_lines)
                .on_press(save_console)
                .build(k)
                .key("console-save"),
        );

    if widgets::aspire_gate(app, k).is_none() {
        pv = pv.filters(filters_bar(app, ui));
    }
    pv
}

fn toggle_icon<M>(k: &Kit, glyph: &'static rune::Icon, help: &str, active: bool, act: impl rune::IntoPressHandler<M>) -> El {
    let variant = if active { IconButtonVariant::Neutral } else { IconButtonVariant::GhostMuted };
    IconButton::new(glyph).variant(variant).label(help).help(help).on_press(act).build(k).key(help)
}

fn filters_bar(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let page = &app.pages.console;
    let room = ui.room(app, false);
    let compact = room < 680.0;

    // Resource selector.
    let mut options = Vec::with_capacity(page.choices.len() + 1);
    options.push(SelectOption::new(ALL_RESOURCES, "All resources"));
    for choice in &page.choices {
        let mut opt = SelectOption::new(choice.id.clone(), choice.label.clone());
        if let Some(detail) = &choice.detail {
            opt = opt.detail(detail.clone());
        }
        options.push(opt);
    }
    let current = page.resource.as_deref().unwrap_or(ALL_RESOURCES);
    let select = Select::options("console-resource", options)
        .label("Resource")
        .appearance(SelectAppearance::Field)
        .control_size(ControlSize::Regular)
        .width(if compact { 150.0 } else { 190.0 })
        .current(Some(current))
        .open_state(&page.resource_picker, |s: &mut App| &mut s.pages.console.resource_picker)
        .on_choose(|s: &mut App, id, _| {
            s.pages.console.resource = if id.is_empty() { None } else { Some(id.to_owned()) };
            s.changed();
        })
        .build(k, &mut ui.layer);

    // Search with match count + Previous / Next.
    let query_empty = page.query.text.trim().is_empty();
    let total = page.matches.len();
    let mut search_field = TextInput::new(&page.query)
        .label("Search console")
        .placeholder("Search console…")
        .leading_icon(&icons::SEARCH)
        .width(Some(if compact { 180.0 } else { 250.0 }))
        .on_edit(|s: &mut App| &mut s.pages.console.query)
        .on_change(|s: &mut App, tx: &mut Tx| {
            s.changed();
            if s.pages.console.active_match.is_some() {
                s.pages.console.follow = false;
                reveal_active_match(s, tx);
            }
        })
        .on_key(|s: &mut App, ev, tx| {
            if ev.key == Key::Escape && !s.pages.console.query.text.is_empty() {
                s.pages.console.query.replace_text_recorded("");
                s.changed();
                return true;
            }
            if ev.key == Key::Enter && !s.pages.console.matches.is_empty() {
                step_match(s, !ev.mods.shift, tx);
                return true;
            }
            false
        });
    if !page.query.text.is_empty() {
        search_field = search_field.clear_button();
    }

    let mut search_group = row().gap(4.0).center_y().min_w(0.0).child(search_field.build(k).key("console-search"));
    if !query_empty {
        let status_text = if total == 0 {
            "No matches".to_owned()
        } else {
            let cur = page.active_match.map_or(0, |i| i + 1);
            format!("{cur} of {}", format::thousands(total))
        };
        let status_color = if total == 0 { k.c.danger.fg } else { k.c.text_muted };
        search_group = search_group
            .child(text(status_text).key("console-match-count").font(k.ty.small_medium).color(status_color).px(4.0).single_line())
            .child(
                IconButton::new(&icons::CHEVRON_UP)
                    .variant(IconButtonVariant::GhostMuted)
                    .control_size(ControlSize::Regular)
                    .label("Previous match")
                    .help("Previous match (Shift+Enter)")
                    .disabled(total == 0)
                    .on_press(|s: &mut App, tx: &mut Tx| step_match(s, false, tx))
                    .build(k)
                    .key("console-prev-match")
                    .keeps_text_selection(),
            )
            .child(
                IconButton::new(&icons::CHEVRON_DOWN)
                    .variant(IconButtonVariant::GhostMuted)
                    .control_size(ControlSize::Regular)
                    .label("Next match")
                    .help("Next match (Enter)")
                    .disabled(total == 0)
                    .on_press(|s: &mut App, tx: &mut Tx| step_match(s, true, tx))
                    .build(k)
                    .key("console-next-match")
                    .keeps_text_selection(),
            );
    }

    let mut bar = row().w_full().gap(8.0).center_y().min_w(0.0).child(select).child(search_group);
    if !page.follow {
        let dot = el().size(6.0, 6.0).radius(3.0).fill(theme::Tone::Warn.colour(k)).a11y_hidden();
        bar = bar.child(el().grow(1.0)).child(
            row()
                .key("console-paused-pill")
                .h(24.0)
                .px(8.0)
                .gap(6.0)
                .center_y()
                .radius(k.radius.md)
                .fill(k.c.warning.bg)
                .child(dot)
                .child(text("Paused").font(k.ty.small_medium).color(k.c.warning.fg)),
        );
    }
    bar
}

fn log_surface(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let page = &app.pages.console;
    let source = app.aspire.selected.clone().map(LogSource::AppHost);
    let query = page.query.text.trim().to_owned();
    let active = page.active_match.and_then(|i| page.matches.get(i)).map(|m| (m.line, m.range.start));

    thread_local!(static NOTHING: &'static AnsiLog = Box::leak(Box::default()));
    let mut log_view =
        LogView::new(move |s: &App| source.as_ref().and_then(|src| s.consoles.get(src)).map_or_else(|| NOTHING.with(|n| *n), |c| c.log()))
            .plain()
            .stick_bottom(page.follow)
            .wrap(app.settings.wrap_logs)
            .selectable(true)
            .scroll_bar()
            .on_at_bottom(|s: &mut App, at_bottom| {
                if !at_bottom && s.pages.console.follow {
                    s.pages.console.follow = false;
                } else if at_bottom && !s.pages.console.follow {
                    s.pages.console.follow = true;
                }
            });
    if !query.is_empty() {
        log_view = log_view.search_query(query).active_match_at(active);
    }

    let mut container = col().key("console-surface").w_full().h_full().min_h(0.0).child(log_view.build(app, k).key("console-log"));

    if !page.follow {
        let jump = Button::new("Jump to end")
            .variant(ButtonVariant::Contrast)
            .control_size(ControlSize::Regular)
            .leading_with(|c| icon(&icons::ARROW_DOWN, 14.0).color(c))
            .on_press(|s: &mut App, tx: &mut Tx| {
                s.pages.console.follow = true;
                tx.scroll_to_bottom("console-log/scroll");
            })
            .build(k)
            .key("console-jump-end")
            .pin(None, None, Some(18.0), Some(16.0));
        container = container.child(jump);
    }

    container
}

#[cfg(test)]
mod tests {
    use innovate_core::aspire::Resource;
    use innovate_core::{Event, LogLine};

    use super::*;
    use crate::backend::Backend;
    use crate::demo;

    #[test]
    fn show_for_resource_accepts_full_and_display_name() {
        let mut app = demo::app(Backend::Null);
        show_for_resource(&mut app, "catalog-api");
        assert_eq!(app.route, Route::Console);
        assert_eq!(app.pages.console.resource.as_deref(), Some("catalog-api-mwrzdptc"));

        let source = LogSource::AppHost(demo::SHOP.into());
        let text = app.consoles.get(&source).expect("console").log().plain_text();
        assert!(text.contains("Served 24 products"));
        assert!(!text.contains("Order 10482"));

        show_for_resource(&mut app, "ordering-worker-pdkcevwr");
        assert_eq!(app.pages.console.resource.as_deref(), Some("ordering-worker-pdkcevwr"));
    }

    #[test]
    fn each_resource_is_offered_once_by_the_name_its_lines_go_by() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Console);
        let all = app.pages.console.choices.len();
        let line = |resource: &str| LogLine { resource: Some(resource.into()), text: "ready".into(), ..LogLine::default() };

        // Picked before it wrote anything, by its full name.
        app.pages.console.resource = Some("cache-ybrunmvh".into());
        app.apply(Event::ConsoleLines { source: LogSource::AppHost(demo::SHOP.into()), reset: false, lines: vec![line("cache")] });
        let page = &app.pages.console;
        assert_eq!(page.resource.as_deref(), Some("cache"));
        assert_eq!(page.choices.iter().filter(|c| c.label == "cache").map(|c| c.id.as_str()).collect::<Vec<_>>(), ["cache"]);
        assert_eq!(page.choices.len(), all);
        assert!(page.choices.iter().all(|c| c.detail.is_none()));
        assert!(app.aspire.resources.iter().filter(|r| r.is_parameter()).all(|p| page.choices.iter().all(|c| c.id != p.name)));

        // Two of the same resource need their full names.
        let replica = Resource { name: "cache-second".into(), ..app.aspire.resource("cache-ybrunmvh").expect("cache").clone() };
        app.aspire.resources.push(replica);
        let lines = vec![line("cache-ybrunmvh"), line("cache-second")];
        app.apply(Event::ConsoleLines { source: LogSource::AppHost(demo::SHOP.into()), reset: true, lines });
        let details: Vec<_> = app.pages.console.choices.iter().filter(|c| c.label == "cache").map(|c| c.detail.as_deref()).collect();
        assert_eq!(details, [Some("cache-second"), Some("cache-ybrunmvh")]);
    }

    #[test]
    fn search_finds_matches_and_sync_is_idempotent() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Console);
        app.pages.console.query.replace_text_recorded("products");
        app.changed();
        assert!(!app.pages.console.matches.is_empty());
        assert_eq!(app.pages.console.active_match, Some(0));

        // Second sync with unchanged inputs is a no-op and preserves active_match.
        app.pages.console.active_match = Some(app.pages.console.matches.len() - 1);
        app.changed();
        assert_eq!(app.pages.console.active_match, Some(app.pages.console.matches.len() - 1));
    }

    #[test]
    fn timestamps_toggle_updates_rendered_log() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Console);
        let source = LogSource::AppHost(demo::SHOP.into());
        let before = app.consoles.get(&source).expect("console").log().plain_text();
        app.pages.console.timestamps = true;
        app.changed();
        let after = app.consoles.get(&source).expect("console").log().plain_text();
        assert_ne!(before, after);
        assert!(after.len() > before.len());
    }
}
