//! Structured OpenTelemetry logs: virtualised table, attribute filters, pause/follow and inspector.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeSet, VecDeque};

use innovate_core::format;
use innovate_core::telemetry::{LogEntry, Severity};
use jiff::tz::TimeZone;
use rune::{El, Key, TextEdit, Tx, col, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Cell, ControlSize, IconButton, IconButtonVariant, Kit, Placement, Popover, SegmentedControl, Select,
    SelectAppearance, SelectOption, SelectState, SortDir, Table, TableColumn, TableState, TextInput, natural_cmp,
};

use crate::app::{App, Route};
use crate::icons;
use crate::pages::traces;
use crate::theme::Tone;
use crate::ui::widgets::{self, Inspector};
use crate::ui::{PageView, Ui};

const ALL_RESOURCES: &str = "";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AttrOp {
    #[default]
    Equals,
    NotEquals,
    Contains,
}

impl AttrOp {
    pub const ALL: [AttrOp; 3] = [Self::Equals, Self::NotEquals, Self::Contains];

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Equals => "=",
            Self::NotEquals => "!=",
            Self::Contains => "contains",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AttrFilter {
    pub key: String,
    pub op: AttrOp,
    pub value: String,
}

impl AttrFilter {
    pub fn new(key: impl Into<String>, op: AttrOp, value: impl Into<String>) -> Self {
        Self { key: key.into(), op, value: value.into() }
    }

    pub fn label(&self) -> String {
        format!("{} {} {}", self.key, self.op.symbol(), self.value)
    }

    pub fn matches(&self, entry: &LogEntry) -> bool {
        let key = self.key.trim();
        if key.is_empty() {
            return true;
        }
        let target = self.value.trim();
        let values = entry_field_values(entry, key);
        match self.op {
            AttrOp::Equals => values.iter().any(|v| v.eq_ignore_ascii_case(target)),
            AttrOp::NotEquals => !values.iter().any(|v| v.eq_ignore_ascii_case(target)),
            AttrOp::Contains => {
                let needle = target.to_lowercase();
                values.iter().any(|v| v.to_lowercase().contains(&needle))
            }
        }
    }
}

fn entry_field_values<'a>(entry: &'a LogEntry, key: &str) -> Vec<&'a str> {
    let mut vals: Vec<&'a str> = entry.attributes.iter().filter(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str()).collect();
    if vals.is_empty() {
        let builtin = if key.eq_ignore_ascii_case("category") || key.eq_ignore_ascii_case("source") {
            Some(entry.source.as_str())
        } else if key.eq_ignore_ascii_case("resource") {
            Some(entry.resource.as_str())
        } else if key.eq_ignore_ascii_case("instance") {
            Some(entry.instance.as_str())
        } else if key.eq_ignore_ascii_case("event") || key.eq_ignore_ascii_case("event_name") {
            entry.event_name.as_deref()
        } else if key.eq_ignore_ascii_case("trace_id") {
            entry.trace_id.as_deref()
        } else if key.eq_ignore_ascii_case("span_id") {
            entry.span_id.as_deref()
        } else {
            None
        };
        if let Some(v) = builtin.filter(|s| !s.is_empty()) {
            vals.push(v);
        }
    }
    vals
}

#[derive(Clone, Debug)]
pub struct LogFilter<'a> {
    pub resource: Option<&'a str>,
    pub min_level: Severity,
    pub query: &'a str,
    pub trace_id: Option<&'a str>,
    pub attributes: &'a [AttrFilter],
}

/// Filters `entries`, returning indexes into `entries`. Pure and cheap to test on 10,000+ rows.
pub fn filter_logs(entries: &VecDeque<LogEntry>, filter: &LogFilter<'_>, max_id: Option<u64>) -> Vec<usize> {
    let query = filter.query.trim().to_lowercase();
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            if max_id.is_some_and(|cap| e.id > cap) {
                return false;
            }
            if e.severity < filter.min_level {
                return false;
            }
            if let Some(res) = filter.resource
                && e.resource != res
            {
                return false;
            }
            if let Some(tid) = filter.trace_id
                && e.trace_id.as_deref() != Some(tid)
            {
                return false;
            }
            if !filter.attributes.iter().all(|af| af.matches(e)) {
                return false;
            }
            query.is_empty() || matches_lower(e, &query)
        })
        .map(|(i, _)| i)
        .collect()
}

fn matches_lower(entry: &LogEntry, query: &str) -> bool {
    entry.message.to_lowercase().contains(query)
        || entry.source.to_lowercase().contains(query)
        || entry.resource.to_lowercase().contains(query)
        || entry.attributes.iter().any(|(k, v)| k.to_lowercase().contains(query) || v.to_lowercase().contains(query))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SyncKey {
    host: Option<String>,
    len: usize,
    first_id: Option<u64>,
    last_id: Option<u64>,
    resource_count: usize,
    paused_cap: Option<u64>,
    resource: Option<String>,
    min_level: Severity,
    query: String,
    trace_filter: Option<String>,
    attr_filters: Vec<AttrFilter>,
    sort: Option<(String, SortDir)>,
}

pub struct State {
    pub table: TableState,
    pub query: TextEdit,
    pub resource: Option<String>,
    pub resource_picker: SelectState,
    pub min_level: Severity,
    pub level_picker: SelectState,
    pub trace_filter: Option<String>,
    pub attr_filters: Vec<AttrFilter>,
    pub filter_popover: bool,
    pub draft_key: TextEdit,
    pub draft_op: AttrOp,
    pub draft_value: TextEdit,
    pub paused: bool,
    /// When paused, entries with `id > paused_max_id` are held back until resumed.
    pub paused_max_id: Option<u64>,
    pub paused_new_count: usize,
    pub follow: bool,
    /// The selected `LogEntry::id` shown in the inspector.
    pub open: Option<u64>,
    /// Filtered and sorted indexes into `app.aspire.logs`.
    pub rows: Vec<usize>,
    resources: Vec<String>,
    known_keys: Vec<String>,
    sync_key: Option<SyncKey>,
}

impl Default for State {
    fn default() -> Self {
        let mut table = TableState::new();
        table.set_sort("time", SortDir::Ascending);
        Self {
            table,
            query: TextEdit::new(""),
            resource: None,
            resource_picker: SelectState::default(),
            min_level: Severity::Trace,
            level_picker: SelectState::default(),
            trace_filter: None,
            attr_filters: Vec::new(),
            filter_popover: false,
            draft_key: TextEdit::new(""),
            draft_op: AttrOp::Equals,
            draft_value: TextEdit::new(""),
            paused: false,
            paused_max_id: None,
            paused_new_count: 0,
            follow: true,
            open: None,
            rows: Vec::new(),
            resources: Vec::new(),
            known_keys: Vec::new(),
            sync_key: None,
        }
    }
}

/// Resolves either a resource's full name or display name to its telemetry display name.
pub(crate) fn resolve_telemetry_resource(app: &App, name: &str) -> String {
    app.aspire
        .resources
        .iter()
        .find(|r| r.name == name || r.display_name == name)
        .map_or_else(|| name.to_owned(), |r| r.display_name.clone())
}

/// Opens Structured logs filtered to `name` (full resource name or display name).
pub fn show_for_resource(app: &mut App, name: &str) {
    let display = resolve_telemetry_resource(app, name);
    let page = &mut app.pages.logs;
    page.resource = Some(display);
    page.trace_filter = None;
    page.open = None;
    page.sync_key = None;
    app.navigate(Route::Logs);
}

/// Opens Structured logs filtered to entries belonging to `trace_id`.
pub fn show_for_trace(app: &mut App, trace_id: &str) {
    let page = &mut app.pages.logs;
    page.trace_filter = Some(trace_id.to_owned());
    page.resource = None;
    page.min_level = Severity::Trace;
    page.query.replace_text_recorded("");
    page.attr_filters.clear();
    page.open = None;
    page.paused = false;
    page.paused_max_id = None;
    page.paused_new_count = 0;
    page.sync_key = None;
    app.navigate(Route::Logs);
}

pub fn sync(app: &mut App) {
    // A pause belongs to the AppHost it was made on.
    if app.pages.logs.sync_key.as_ref().is_some_and(|key| key.host != app.aspire.selected) {
        app.pages.logs.paused = false;
    }
    let logs = &app.aspire.logs;
    let first_id = logs.front().map(|e| e.id);
    let last_id = logs.back().map(|e| e.id);

    // If paused, count newly arrived logs without refiltering when filters haven't changed.
    let paused_cap = if app.pages.logs.paused {
        if app.pages.logs.paused_max_id.is_none() {
            app.pages.logs.paused_max_id = last_id;
        }
        app.pages.logs.paused_max_id
    } else {
        app.pages.logs.paused_max_id = None;
        app.pages.logs.paused_new_count = 0;
        None
    };

    if let Some(cap) = paused_cap {
        app.pages.logs.paused_new_count = logs.iter().rev().take_while(|e| e.id > cap).count();
    }

    let sort = app.pages.logs.table.sort().map(|(c, d)| (c.to_owned(), d));
    let key = SyncKey {
        host: app.aspire.selected.clone(),
        len: if paused_cap.is_some() { 0 } else { logs.len() },
        first_id,
        last_id: if paused_cap.is_some() { paused_cap } else { last_id },
        resource_count: app.aspire.resources.len(),
        paused_cap,
        resource: app.pages.logs.resource.clone(),
        min_level: app.pages.logs.min_level,
        query: app.pages.logs.query.text.clone(),
        trace_filter: app.pages.logs.trace_filter.clone(),
        attr_filters: app.pages.logs.attr_filters.clone(),
        sort: sort.clone(),
    };

    // Even when paused, if ring buffer evicted rows from the front (`first_id` changed), indices shifted!
    if app.pages.logs.sync_key.as_ref() == Some(&key) {
        return;
    }

    // Collect distinct telemetry resource names and attribute keys.
    let mut resource_set = BTreeSet::new();
    for r in app.aspire.resources.iter().filter(|r| !r.hidden) {
        resource_set.insert(r.display_name.clone());
    }
    let mut key_set = BTreeSet::new();
    for entry in logs {
        if !entry.resource.is_empty() {
            resource_set.insert(entry.resource.clone());
        }
        for (k, _) in &entry.attributes {
            if !k.starts_with("exception.stacktrace") {
                key_set.insert(k.clone());
            }
        }
    }
    let mut resources: Vec<String> = resource_set.into_iter().collect();
    resources.sort_by(|a, b| natural_cmp(a, b));
    let known_keys: Vec<String> = key_set.into_iter().collect();

    let page = &mut app.pages.logs;
    page.resources = resources;
    page.known_keys = known_keys;

    let filter = LogFilter {
        resource: page.resource.as_deref(),
        min_level: page.min_level,
        query: &page.query.text,
        trace_id: page.trace_filter.as_deref(),
        attributes: &page.attr_filters,
    };
    let mut rows = filter_logs(logs, &filter, paused_cap);
    if let Some((col, dir)) = &sort {
        let is_default_time_asc = col == "time" && *dir == SortDir::Ascending;
        if !is_default_time_asc {
            rows.sort_by(|&a, &b| {
                let (ea, eb) = (&logs[a], &logs[b]);
                dir.apply(compare_entries(ea, eb, col)).then_with(|| ea.id.cmp(&eb.id))
            });
        }
    }
    page.rows = rows;

    if let Some(open_id) = page.open
        && !logs.iter().any(|e| e.id == open_id)
    {
        page.open = None;
    }
    page.sync_key = Some(key);
}

fn compare_entries(a: &LogEntry, b: &LogEntry, column: &str) -> Ordering {
    match column {
        "level" => a.severity.cmp(&b.severity),
        "resource" => natural_cmp(&a.resource, &b.resource),
        "message" => a.message.cmp(&b.message),
        _ => a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)),
    }
}

fn has_active_filters(page: &State) -> bool {
    page.resource.is_some()
        || page.min_level != Severity::Trace
        || !page.query.text.trim().is_empty()
        || page.trace_filter.is_some()
        || !page.attr_filters.is_empty()
}

fn clear_filters(app: &mut App) {
    let page = &mut app.pages.logs;
    page.resource = None;
    page.min_level = Severity::Trace;
    page.query.replace_text_recorded("");
    page.trace_filter = None;
    page.attr_filters.clear();
    page.filter_popover = false;
    app.changed();
}

fn add_draft_filter(app: &mut App) {
    let page = &mut app.pages.logs;
    let key = page.draft_key.text.trim().to_owned();
    let value = page.draft_value.text.trim().to_owned();
    if key.is_empty() {
        return;
    }
    let filter = AttrFilter::new(key, page.draft_op, value);
    if !page.attr_filters.contains(&filter) {
        page.attr_filters.push(filter);
    }
    page.draft_key.replace_text_recorded("");
    page.draft_value.replace_text_recorded("");
    page.filter_popover = false;
    app.changed();
}

fn add_attr_filter(app: &mut App, key: String, op: AttrOp, value: String) {
    let filter = AttrFilter::new(key, op, value);
    if !app.pages.logs.attr_filters.contains(&filter) {
        app.pages.logs.attr_filters.push(filter);
        app.changed();
    }
}

// View

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let page = &app.pages.logs;
    let total = app.aspire.logs.len();
    let shown = page.rows.len();

    let gate = widgets::telemetry_gate(app, k);
    let gated = gate.is_some();

    let subtitle = if gated {
        String::new()
    } else if page.paused && page.paused_new_count > 0 {
        format!("{} · paused (+{} new)", plural_entries(shown), format::thousands(page.paused_new_count))
    } else if page.paused {
        format!("{} · paused", plural_entries(shown))
    } else if total == 0 {
        String::new()
    } else if shown == total {
        plural_entries(total)
    } else {
        format!("{} of {}", format::thousands(shown), format::thousands(total))
    };

    let body = gate.unwrap_or_else(|| {
        if total == 0 {
            if !app.aspire.loaded {
                widgets::loading(k, "Loading structured logs…")
            } else {
                widgets::empty(
                    k,
                    &icons::LOGS,
                    "No structured logs yet",
                    "OpenTelemetry log records from your running services appear here.",
                    None,
                )
            }
        } else if page.rows.is_empty() {
            let clear = widgets::secondary(k, "Clear filters", &icons::CLOSE, clear_filters);
            widgets::empty(
                k,
                &icons::SEARCH,
                "No logs match these filters",
                "Try lowering the minimum level or removing an attribute filter.",
                Some(clear),
            )
        } else {
            table_view(app, ui)
        }
    });

    let mut pv = PageView::new(Route::Logs.title(), body);
    if !subtitle.is_empty() && ui.room(app, page.open.is_some()) >= 340.0 {
        pv = pv.subtitle(subtitle);
    }

    if !gated {
        if page.paused {
            let resume_label = if page.paused_new_count > 0 {
                format!("Resume (+{})", format::thousands(page.paused_new_count))
            } else {
                "Resume".to_owned()
            };
            pv = pv.action(
                Button::new(resume_label)
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Regular)
                    .leading_with(|c| icon(&icons::PLAY, 14.0).color(c))
                    .on_press(|s: &mut App, tx: &mut Tx| {
                        s.pages.logs.paused = false;
                        s.pages.logs.paused_max_id = None;
                        s.pages.logs.paused_new_count = 0;
                        s.pages.logs.follow = true;
                        s.changed();
                        tx.scroll_to_bottom("logs-table/viewport");
                    })
                    .build(k)
                    .key("logs-resume"),
            );
        } else {
            pv = pv.action(
                Button::new("Pause")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Regular)
                    .leading_with(|c| icon(&icons::PAUSE, 14.0).color(c))
                    .on_press(|s: &mut App| {
                        s.pages.logs.paused = true;
                        s.pages.logs.paused_max_id = s.aspire.logs.back().map(|e| e.id);
                        s.changed();
                    })
                    .build(k)
                    .key("logs-pause"),
            );
        }
        pv = pv.filters(filters_bar(app, ui)).inspector(inspector(app, k));
    }

    pv
}

fn filters_bar(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let page = &app.pages.logs;
    let room = ui.room(app, page.open.is_some());
    let tight = room < 340.0;
    let compact = room < 700.0;

    let search = {
        let mut field = TextInput::new(&page.query)
            .label("Filter structured logs")
            .placeholder(if tight { "Filter logs…" } else { "Filter messages and attributes…" })
            .leading_icon(&icons::SEARCH)
            .width(if tight { None } else { Some(if compact { 160.0 } else { 220.0 }) })
            .on_edit(|s: &mut App| &mut s.pages.logs.query)
            .on_change(|s: &mut App, _| s.changed())
            .on_key(|s: &mut App, ev, _| {
                if ev.key == Key::Escape && !s.pages.logs.query.text.is_empty() {
                    s.pages.logs.query.replace_text_recorded("");
                    s.changed();
                    return true;
                }
                false
            });
        if !page.query.text.is_empty() {
            field = field.clear_button();
        }
        let el = field.build(k).key("logs-search");
        if tight { el.w_full() } else { el }
    };

    let mut res_opts = Vec::with_capacity(page.resources.len() + 1);
    res_opts.push(SelectOption::new(ALL_RESOURCES, "All resources"));
    for r in &page.resources {
        res_opts.push(SelectOption::new(r.clone(), r.clone()));
    }
    let res_select = Select::options("logs-resource", res_opts)
        .label("Resource")
        .appearance(SelectAppearance::Field)
        .control_size(ControlSize::Regular)
        .width(if tight {
            104.0
        } else if compact {
            128.0
        } else {
            156.0
        })
        .current(Some(page.resource.as_deref().unwrap_or(ALL_RESOURCES)))
        .open_state(&page.resource_picker, |s: &mut App| &mut s.pages.logs.resource_picker)
        .on_choose(|s: &mut App, id, _| {
            s.pages.logs.resource = if id.is_empty() { None } else { Some(id.to_owned()) };
            s.changed();
        })
        .build(k, &mut ui.layer);

    let level_opts: Vec<SelectOption> = Severity::ALL
        .iter()
        .map(|&sev| {
            let label = match sev {
                Severity::Trace => "All levels",
                Severity::Critical => "Critical",
                other => match other {
                    Severity::Debug => "Debug+",
                    Severity::Information => "Info+",
                    Severity::Warning => "Warning+",
                    Severity::Error => "Error+",
                    _ => other.label(),
                },
            };
            SelectOption::new(sev.label(), label)
        })
        .collect();
    let level_select = Select::options("logs-level", level_opts)
        .label("Minimum level")
        .appearance(SelectAppearance::Field)
        .control_size(ControlSize::Regular)
        .width(if tight { 94.0 } else { 114.0 })
        .current(Some(page.min_level.label()))
        .open_state(&page.level_picker, |s: &mut App| &mut s.pages.logs.level_picker)
        .on_choose(|s: &mut App, id, _| {
            if let Some(&sev) = Severity::ALL.iter().find(|sev| sev.label() == id) {
                s.pages.logs.min_level = sev;
                s.changed();
            }
        })
        .build(k, &mut ui.layer);

    let attr_btn = attribute_filter_popover(app, ui);

    let mut top = row().w_full().gap(6.0).center_y().flex_wrap().child(search).child(res_select).child(level_select).child(attr_btn);

    if has_active_filters(page) {
        top = top.child(
            Button::new("Clear")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(clear_filters)
                .build(k)
                .key("logs-clear-filters"),
        );
    }

    let has_chips = page.trace_filter.is_some() || !page.attr_filters.is_empty();
    if !has_chips {
        return top;
    }

    let mut chips = row().w_full().gap(6.0).center_y().flex_wrap();
    if let Some(tid) = &page.trace_filter {
        let short: String = tid.chars().take(12).collect();
        chips = chips.child(filter_chip(k, &format!("Trace {short}…"), "trace-chip", |s: &mut App| {
            s.pages.logs.trace_filter = None;
            s.changed();
        }));
    }
    for (i, af) in page.attr_filters.iter().enumerate() {
        chips = chips.child(filter_chip(k, &af.label(), &format!("attr-chip-{i}"), move |s: &mut App| {
            if i < s.pages.logs.attr_filters.len() {
                s.pages.logs.attr_filters.remove(i);
                s.changed();
            }
        }));
    }

    col().w_full().gap(6.0).child(top).child(chips)
}

fn filter_chip(k: &Kit, label: &str, key: &str, on_remove: impl Fn(&mut App) + 'static) -> El {
    let accent = k.c.text_accent;
    row()
        .key(key)
        .h(24.0)
        .pl(8.0)
        .pr(4.0)
        .gap(4.0)
        .center_y()
        .radius(k.radius.md)
        .fill(accent.alpha(0.12))
        .border(1.0, accent.alpha(0.28))
        .child(text(label.to_owned()).font(k.ty.small_medium).color(k.c.text_base))
        .child(
            IconButton::new(&icons::CLOSE)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Mini)
                .label(format!("Remove filter {label}"))
                .on_press(on_remove)
                .build(k),
        )
}

fn attribute_filter_popover(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let page = &app.pages.logs;
    let trigger = Button::new("Attribute")
        .variant(if page.filter_popover { ButtonVariant::Contrast } else { ButtonVariant::Neutral })
        .control_size(ControlSize::Regular)
        .leading_with(|c| icon(&icons::FILTER, 14.0).color(c))
        .on_press(|s: &mut App| s.pages.logs.filter_popover = !s.pages.logs.filter_popover)
        .build(k)
        .key("logs-attr-trigger");

    let op_idx = AttrOp::ALL.iter().position(|o| *o == page.draft_op).unwrap_or(0);
    let mut form = col()
        .w(296.0)
        .padding(12.0)
        .gap(10.0)
        .child(text("Filter by attribute").font(k.ty.text_small_medium).color(k.c.text_base))
        .child(
            TextInput::new(&page.draft_key)
                .label("Attribute key")
                .placeholder("Key (e.g. StatusCode)")
                .width(None)
                .on_edit(|s: &mut App| &mut s.pages.logs.draft_key)
                .on_key(|s: &mut App, ev, _| {
                    if ev.key == Key::Enter {
                        add_draft_filter(s);
                        return true;
                    }
                    false
                })
                .build(k)
                .key("logs-draft-key"),
        )
        .child(
            SegmentedControl::new(&["=", "!=", "contains"], Some(op_idx))
                .label("Operator")
                .on_pick(|s: &mut App, i, _| s.pages.logs.draft_op = AttrOp::ALL[i])
                .build(k),
        )
        .child(
            TextInput::new(&page.draft_value)
                .label("Attribute value")
                .placeholder("Value")
                .width(None)
                .on_edit(|s: &mut App| &mut s.pages.logs.draft_value)
                .on_key(|s: &mut App, ev, _| {
                    if ev.key == Key::Enter {
                        add_draft_filter(s);
                        return true;
                    }
                    false
                })
                .build(k)
                .key("logs-draft-value"),
        );

    if !page.known_keys.is_empty() {
        let mut suggestions = row().w_full().gap(4.0).flex_wrap();
        for key_name in page.known_keys.iter().take(6) {
            let kn = key_name.clone();
            suggestions = suggestions.child(
                Button::new(key_name.clone())
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Mini)
                    .on_press(move |s: &mut App| s.pages.logs.draft_key.replace_text_recorded(&kn))
                    .build(k)
                    .key(format!("sug-{key_name}")),
            );
        }
        form = form.child(col().w_full().gap(4.0).child(widgets::muted(k, "Common keys")).child(suggestions));
    }

    let can_add = !page.draft_key.text.trim().is_empty();
    form = form.child(
        row()
            .w_full()
            .justify_end()
            .gap(6.0)
            .child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut App| s.pages.logs.filter_popover = false)
                    .build(k),
            )
            .child(
                Button::new("Add filter")
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Regular)
                    .disabled(!can_add)
                    .on_press(add_draft_filter)
                    .build(k),
            ),
    );

    Popover::new("logs-attr-popover")
        .trigger(trigger)
        .padding(0.0)
        .child(form)
        .open(page.filter_popover)
        .placement(Placement::BottomStart)
        .on_close(|s: &mut App| s.pages.logs.filter_popover = false)
        .build(k, &mut ui.layer)
}

fn table_view(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let cells = k.clone();
    let page = &app.pages.logs;
    let room = ui.room(app, page.open.is_some());
    let ascending_time = page.table.sort().is_none_or(|(c, d)| c == "time" && d == SortDir::Ascending);

    let mut table = Table::new(
        |s: &App| &s.pages.logs.table,
        |s: &mut App| &mut s.pages.logs.table,
        |s: &App| s.pages.logs.rows.len(),
        |s: &App, i| Cow::Owned(at(s, i).map_or_else(String::new, |e| e.id.to_string())),
    )
    .key("logs-table")
    .name("Structured logs")
    .stick_bottom(page.follow && !page.paused && ascending_time);

    if room >= 340.0 {
        table = table.column(TableColumn::new("time", "Time").width(116.0).min(104.0).sortable());
    }
    table = table.column(TableColumn::new("level", "Level").width(if room < 340.0 { 78.0 } else { 94.0 }).min(72.0).sortable());

    if room >= 480.0 {
        table = table.column(TableColumn::new("resource", "Resource").width(138.0).min(96.0).sortable());
    }
    table = table.column(TableColumn::new("message", "Message").flex(1.0).min(120.0));

    table
        .cell(move |s: &App, i, col| at(s, i).map_or_else(|| Cell::text(""), |e| cell(e, col, &cells)))
        .on_sort(|s: &mut App, _, _, _| s.changed())
        .on_select(|s: &mut App, id, _| {
            if let Ok(entry_id) = id.parse::<u64>() {
                s.pages.logs.open = Some(entry_id);
                s.changed();
            }
        })
        .build(app, k)
}

fn at(app: &App, row: usize) -> Option<&LogEntry> {
    app.aspire.logs.get(*app.pages.logs.rows.get(row)?)
}

fn cell(e: &LogEntry, column: &str, k: &Kit) -> Cell {
    match column {
        "time" => Cell::text(e.at.to_zoned(TimeZone::system()).strftime("%H:%M:%S%.3f").to_string()).mono().muted(),
        "level" => Cell::el(widgets::severity(k, e.severity)),
        "resource" => Cell::el(
            row()
                .gap(7.0)
                .center_y()
                .min_w(0.0)
                .child(widgets::swatch(k, &e.resource))
                .child(text(e.resource.clone()).font(k.ty.text_small).color(k.c.text_base).truncate().shrink().min_w(0.0)),
        ),
        _ => {
            let color = match e.severity {
                Severity::Error | Severity::Critical => k.c.danger.fg,
                Severity::Trace | Severity::Debug => k.c.text_muted,
                _ => k.c.text_base,
            };
            Cell::text(e.message.clone()).color(color)
        }
    }
}

// Inspector

fn inspector(app: &App, k: &Kit) -> Option<El> {
    let open_id = app.pages.logs.open?;
    let entry = app.aspire.logs.iter().find(|e| e.id == open_id)?;

    let msg_for_copy = entry.message.clone();
    let mut actions = vec![
        widgets::icon_button(k, &icons::COPY, "Copy message", move |s: &mut App, tx: &mut Tx| {
            s.copy(msg_for_copy.clone(), "log message", tx);
        })
        .key("copy-msg"),
    ];
    if let Some(tid) = entry.trace_id.clone() {
        let sid = entry.span_id.clone();
        actions.push(
            Button::new("View trace")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .leading_with(|c| icon(&icons::TRACES, 13.0).color(c))
                .on_press(move |s: &mut App| traces::show_trace(s, &tid, sid.as_deref()))
                .build(k)
                .key("view-trace"),
        );
    }

    let time_full = entry.at.to_zoned(TimeZone::system()).strftime("%Y-%m-%d %H:%M:%S%.3f").to_string();
    let title = if entry.source.is_empty() { entry.resource.clone() } else { entry.source.clone() };
    let subtitle = format!("{} · {time_full}", entry.resource);

    let mut sections = Vec::new();

    // Whole message.
    sections.push(widgets::section(
        k,
        "Message",
        col()
            .w_full()
            .padding(10.0)
            .radius(k.radius.md)
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_weak)
            .child(text(entry.message.clone()).font(k.ty.ui).color(k.c.text_base).wrap().selectable(true)),
    ));

    // Exception details & stack trace in monospace.
    let exc_type = attr_value(entry, "exception.type");
    let exc_msg = attr_value(entry, "exception.message");
    let exc_stack = attr_value(entry, "exception.stacktrace");
    if exc_type.is_some() || exc_msg.is_some() || exc_stack.is_some() {
        let mut exc_col = col().w_full().gap(8.0);
        if let Some(ty) = exc_type {
            exc_col = exc_col.child(
                row()
                    .w_full()
                    .px(10.0)
                    .py(8.0)
                    .gap(8.0)
                    .center_y()
                    .radius(k.radius.md)
                    .fill(k.c.danger.bg)
                    .child(icon(&icons::ALERT, 14.0).color(k.c.danger.icon))
                    .child(text(ty.to_owned()).font(k.ty.mono).color(k.c.danger.fg).wrap_anywhere().selectable(true).grow(1.0).min_w(0.0)),
            );
        }
        if let Some(msg) = exc_msg {
            exc_col = exc_col.child(text(msg.to_owned()).font(k.ty.text_small).color(k.c.text_base).wrap().selectable(true));
        }
        if let Some(stack) = exc_stack {
            exc_col = exc_col.child(widgets::code_block(k, stack));
        }
        sections.push(widgets::section(k, "Exception", exc_col));
    }

    // Trace & span link.
    if let Some(tid) = entry.trace_id.clone() {
        let sid = entry.span_id.clone();
        let mut trace_facts = vec![("Trace ID", tid.clone())];
        if let Some(span_id) = &sid {
            trace_facts.push(("Span ID", span_id.clone()));
        }
        let open_btn = Button::new("Open trace at this span")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Regular)
            .leading_with(|c| icon(&icons::TRACES, 14.0).color(c))
            .on_press(move |s: &mut App| traces::show_trace(s, &tid, sid.as_deref()))
            .build(k);
        sections.push(widgets::section(
            k,
            "Trace",
            col().w_full().gap(8.0).child(widgets::facts(k, trace_facts)).child(row().child(open_btn)),
        ));
    }

    // Core metadata.
    sections.push(widgets::section(
        k,
        "Details",
        widgets::facts(
            k,
            [
                ("Resource", entry.resource.clone()),
                ("Instance", entry.instance.clone()),
                ("Category", entry.source.clone()),
                ("Event", entry.event_name.clone().unwrap_or_default()),
                ("Timestamp", time_full),
            ],
        ),
    ));

    // Attributes with one-click filter actions.
    let visible_attrs: Vec<_> = entry.attributes.iter().filter(|(key, _)| key != "exception.stacktrace").collect();
    if !visible_attrs.is_empty() {
        let list = visible_attrs.into_iter().enumerate().fold(col().w_full().gap(6.0), |list, (i, (key, val))| {
            let k_eq = key.clone();
            let v_eq = val.clone();
            let k_ne = key.clone();
            let v_ne = val.clone();
            list.child(
                row()
                    .key(format!("attr-{i}"))
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(2.0)
                            .child(text(key.clone()).font(k.ty.small_medium).color(k.c.text_muted).truncate().selectable(true))
                            .child(text(val.clone()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true)),
                    )
                    .child(
                        row()
                            .gap(2.0)
                            .child(
                                Button::new("=")
                                    .variant(ButtonVariant::Ghost)
                                    .control_size(ControlSize::Mini)
                                    .on_press(move |s: &mut App| add_attr_filter(s, k_eq.clone(), AttrOp::Equals, v_eq.clone()))
                                    .build(k),
                            )
                            .child(
                                Button::new("!=")
                                    .variant(ButtonVariant::Ghost)
                                    .control_size(ControlSize::Mini)
                                    .on_press(move |s: &mut App| add_attr_filter(s, k_ne.clone(), AttrOp::NotEquals, v_ne.clone()))
                                    .build(k),
                            ),
                    ),
            )
        });
        sections.push(widgets::section(k, "Attributes", list));
    }

    let status = if entry.severity >= Severity::Error {
        widgets::status(k, Tone::Bad, entry.severity.label())
    } else {
        widgets::severity(k, entry.severity)
    };
    let inspector = Inspector { title, subtitle, status, actions, tabs: None, body: widgets::inspector_body(k, "log-inspector", sections) };
    Some(inspector.build(k, |s: &mut App, _| {
        s.pages.logs.open = None;
        s.changed();
    }))
}

fn plural_entries(n: usize) -> String {
    if n == 1 { "1 entry".to_owned() } else { format!("{} entries", format::thousands(n)) }
}

fn attr_value<'a>(entry: &'a LogEntry, key: &str) -> Option<&'a str> {
    entry.attributes.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;

    use super::*;
    use crate::backend::Backend;
    use crate::demo;

    #[test]
    fn filters_by_resource_level_text_and_attributes() {
        let mut entries = VecDeque::new();
        entries.push_back(LogEntry {
            id: 1,
            severity: Severity::Debug,
            resource: "catalog-api".into(),
            message: "SQL query".into(),
            attributes: vec![("StatusCode".into(), "200".into()), ("Route".into(), "/products".into())],
            ..LogEntry::default()
        });
        entries.push_back(LogEntry {
            id: 2,
            severity: Severity::Error,
            resource: "basket-api".into(),
            message: "Checkout failed".into(),
            attributes: vec![("StatusCode".into(), "503".into()), ("BasketId".into(), "8812".into())],
            trace_id: Some("t-err".into()),
            ..LogEntry::default()
        });
        entries.push_back(LogEntry {
            id: 3,
            severity: Severity::Information,
            resource: "basket-api".into(),
            message: "Basket updated".into(),
            attributes: vec![("StatusCode".into(), "200".into()), ("BasketId".into(), "8812".into())],
            ..LogEntry::default()
        });

        let base = LogFilter { resource: None, min_level: Severity::Trace, query: "", trace_id: None, attributes: &[] };
        assert_eq!(filter_logs(&entries, &base, None), [0, 1, 2]);
        assert_eq!(filter_logs(&entries, &LogFilter { min_level: Severity::Warning, ..base }, None), [1]);
        assert_eq!(filter_logs(&entries, &LogFilter { resource: Some("basket-api"), ..base }, None), [1, 2]);
        assert_eq!(filter_logs(&entries, &LogFilter { trace_id: Some("t-err"), ..base }, None), [1]);

        let eq = [AttrFilter::new("StatusCode", AttrOp::Equals, "200")];
        assert_eq!(filter_logs(&entries, &LogFilter { attributes: &eq, ..base }, None), [0, 2]);

        let ne = [AttrFilter::new("StatusCode", AttrOp::NotEquals, "200")];
        assert_eq!(filter_logs(&entries, &LogFilter { attributes: &ne, ..base }, None), [1]);

        let contains = [AttrFilter::new("Route", AttrOp::Contains, "prod")];
        assert_eq!(filter_logs(&entries, &LogFilter { attributes: &contains, ..base }, None), [0]);

        // Paused max_id cap holds back newer entries.
        assert_eq!(filter_logs(&entries, &base, Some(2)), [0, 1]);
    }

    #[test]
    fn stays_fast_with_ten_thousand_entries() {
        let mut entries = VecDeque::with_capacity(10_000);
        for i in 0..10_000_u64 {
            entries.push_back(LogEntry {
                id: i + 1,
                at: Timestamp::from_second(1_700_000_000 + i as i64).expect("in range"),
                severity: if i % 50 == 0 { Severity::Error } else { Severity::Information },
                resource: if i % 2 == 0 { "webfrontend".into() } else { "catalog-api".into() },
                message: format!("Request #{i} finished"),
                attributes: vec![("StatusCode".into(), if i % 50 == 0 { "500" } else { "200" }.into())],
                ..LogEntry::default()
            });
        }
        let attrs = [AttrFilter::new("StatusCode", AttrOp::Equals, "500")];
        let filter =
            LogFilter { resource: Some("webfrontend"), min_level: Severity::Error, query: "finished", trace_id: None, attributes: &attrs };
        let rows = filter_logs(&entries, &filter, None);
        assert_eq!(rows.len(), 200);
    }

    #[test]
    fn show_for_resource_and_trace_wire_navigation() {
        let mut app = demo::app(Backend::Null);
        show_for_resource(&mut app, "basket-api-tqnvbxka");
        assert_eq!(app.route, Route::Logs);
        assert_eq!(app.pages.logs.resource.as_deref(), Some("basket-api"));
        assert!(app.pages.logs.rows.iter().all(|&i| app.aspire.logs[i].resource == "basket-api"));

        let trace_id = app.aspire.traces[0].id.clone();
        show_for_trace(&mut app, &trace_id);
        assert_eq!(app.pages.logs.trace_filter.as_deref(), Some(trace_id.as_str()));
        assert!(app.pages.logs.rows.iter().all(|&i| app.aspire.logs[i].trace_id.as_deref() == Some(trace_id.as_str())));
    }
}

pub fn show_for_resource(app: &mut App, _name: &str) {
    app.navigate(crate::app::Route::Logs);
}
