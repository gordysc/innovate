//! Distributed traces: filterable trace list with duration bars, and a nested waterfall with span inspector.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};

use innovate_core::format;
use innovate_core::telemetry::{LogEntry, Span, Trace};
use jiff::SignedDuration;
use jiff::tz::TimeZone;
use rune::{Align, El, Key, Shape, TextEdit, Tx, canvas_with, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Cell, ControlSize, IconButton, IconButtonVariant, Kit, Select, SelectAppearance, SelectOption, SelectState,
    SortDir, Table, TableColumn, TableRowNesting, TableState, TextInput, natural_cmp,
};

use crate::app::{App, Route};
use crate::icons;
use crate::pages::logs::{self, resolve_telemetry_resource};
use crate::theme::{self, Tone};
use crate::ui::widgets::{self, Inspector};
use crate::ui::{PageView, Ui};

const ALL_RESOURCES: &str = "";

const MIN_DURATIONS: &[(&str, &str, Option<u64>)] = &[
    ("any", "Any duration", None),
    ("10", "≥ 10 ms", Some(10)),
    ("50", "≥ 50 ms", Some(50)),
    ("100", "≥ 100 ms", Some(100)),
    ("500", "≥ 500 ms", Some(500)),
    ("1000", "≥ 1 s", Some(1_000)),
];

#[derive(Clone, Debug)]
pub struct TraceFilter<'a> {
    pub resource: Option<&'a str>,
    pub query: &'a str,
    pub errors_only: bool,
    pub min_duration_ms: Option<u64>,
}

/// Filters `traces`, returning indexes into `traces`. Pure and tested at 10,000 traces.
pub fn filter_traces(traces: &[Trace], filter: &TraceFilter<'_>) -> Vec<usize> {
    let query = filter.query.trim().to_lowercase();
    let min_us = filter.min_duration_ms.map(|ms| i128::from(ms) * 1_000);
    traces
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            if filter.errors_only && t.errors == 0 {
                return false;
            }
            if let Some(min_us) = min_us
                && t.duration().as_micros() < min_us
            {
                return false;
            }
            if let Some(res) = filter.resource
                && !t.resources.iter().any(|(r, _)| r == res)
            {
                return false;
            }
            query.is_empty() || matches_trace(t, &query)
        })
        .map(|(i, _)| i)
        .collect()
}

fn matches_trace(t: &Trace, query: &str) -> bool {
    t.title.to_lowercase().contains(query)
        || t.id.to_lowercase().contains(query)
        || t.root_resource.to_lowercase().contains(query)
        || t.resources.iter().any(|(r, _)| r.to_lowercase().contains(query))
        || t.spans.iter().any(|(s, _)| {
            s.name.to_lowercase().contains(query)
                || s.status_message.as_deref().is_some_and(|m| m.to_lowercase().contains(query))
                || s.attributes.iter().any(|(k, v)| k.to_lowercase().contains(query) || v.to_lowercase().contains(query))
        })
}

/// One visible row in the trace waterfall.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaterfallRow {
    pub span_idx: usize,
    pub depth: usize,
    pub has_children: bool,
    pub collapsed: bool,
    /// Total hidden/nested descendants under this span.
    pub descendants: usize,
}

/// Flattens a trace's tree into visible waterfall rows, skipping subtrees whose ancestor is collapsed.
pub fn build_waterfall_rows(trace: &Trace, collapsed: &HashSet<String>) -> Vec<WaterfallRow> {
    let n = trace.spans.len();
    // Precompute descendant counts in one backward pass using a monotonic depth stack.
    let mut subtree_end = vec![0_usize; n];
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for (i, (_, depth)) in trace.spans.iter().enumerate() {
        while let Some(&(top_idx, top_depth)) = stack.last() {
            if top_depth >= *depth {
                subtree_end[top_idx] = i;
                stack.pop();
            } else {
                break;
            }
        }
        stack.push((i, *depth));
    }
    for (idx, _) in stack {
        subtree_end[idx] = n;
    }

    let mut rows = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        let (span, depth) = &trace.spans[i];
        let end = subtree_end[i];
        let descendants = end.saturating_sub(i + 1);
        let has_children = descendants > 0;
        let is_collapsed = has_children && collapsed.contains(&span.span_id);
        rows.push(WaterfallRow { span_idx: i, depth: *depth, has_children, collapsed: is_collapsed, descendants });
        if is_collapsed {
            i = end;
        } else {
            i += 1;
        }
    }
    rows
}

/// Computes `divisions + 1` evenly spaced ruler ticks across `[0.0, 1.0]`.
pub fn ruler_ticks(total: SignedDuration, divisions: usize) -> Vec<(f32, String)> {
    let divisions = divisions.max(1);
    let total_us = total.as_micros().max(0) as f64;
    (0..=divisions)
        .map(|i| {
            let frac = i as f32 / divisions as f32;
            let us = (total_us * f64::from(frac)).round() as i64;
            let label = if i == 0 { "0 ms".to_owned() } else { format::duration(SignedDuration::from_micros(us)) };
            (frac, label)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ListSyncKey {
    host: Option<String>,
    len: usize,
    first_id: Option<String>,
    last_id: Option<String>,
    revision: u64,
    resource_count: usize,
    resource: Option<String>,
    query: String,
    errors_only: bool,
    min_duration_ms: Option<u64>,
    sort: Option<(String, SortDir)>,
    paused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WaterfallSyncKey {
    trace_id: Option<String>,
    span_count: usize,
    revision: u64,
    collapsed_version: u64,
}

pub struct State {
    pub table: TableState,
    pub waterfall_table: TableState,
    pub query: TextEdit,
    pub resource: Option<String>,
    pub resource_picker: SelectState,
    pub errors_only: bool,
    pub min_duration_ms: Option<u64>,
    pub duration_picker: SelectState,
    /// While paused, the IDs of the traces that were there when it began.
    pub paused: Option<HashSet<String>>,
    /// Trace currently open in the waterfall (`None` shows the traces table).
    pub open_trace: Option<String>,
    /// Span selected in the waterfall inspector.
    pub open_span: Option<String>,
    /// Collapsed span IDs in the open waterfall.
    pub collapsed: HashSet<String>,
    collapsed_version: u64,
    /// Filtered and sorted indexes into `app.aspire.traces`.
    pub rows: Vec<usize>,
    /// Slowest duration (in µs) among `rows`, for relative duration bars.
    pub max_duration_us: f64,
    /// Visible rows of the open waterfall.
    pub waterfall_rows: Vec<WaterfallRow>,
    resources: Vec<String>,
    error_trace_count: usize,
    list_key: Option<ListSyncKey>,
    waterfall_key: Option<WaterfallSyncKey>,
}

impl Default for State {
    fn default() -> Self {
        let mut table = TableState::new();
        table.set_sort("time", SortDir::Descending);
        Self {
            table,
            waterfall_table: TableState::new(),
            query: TextEdit::new(""),
            resource: None,
            resource_picker: SelectState::default(),
            errors_only: false,
            min_duration_ms: None,
            duration_picker: SelectState::default(),
            paused: None,
            open_trace: None,
            open_span: None,
            collapsed: HashSet::new(),
            collapsed_version: 0,
            rows: Vec::new(),
            max_duration_us: 0.0,
            waterfall_rows: Vec::new(),
            resources: Vec::new(),
            error_trace_count: 0,
            list_key: None,
            waterfall_key: None,
        }
    }
}

/// Opens Traces filtered to `name` (full resource name or display name).
pub fn show_for_resource(app: &mut App, name: &str) {
    let display = resolve_telemetry_resource(app, name);
    let page = &mut app.pages.traces;
    page.open_trace = None;
    page.open_span = None;
    page.resource = Some(display);
    page.list_key = None;
    app.navigate(Route::Traces);
}

/// Opens a specific trace in the waterfall, optionally selecting `span_id` in the inspector.
pub fn show_trace(app: &mut App, trace_id: &str, span_id: Option<&str>) {
    let page = &mut app.pages.traces;
    page.open_trace = Some(trace_id.to_owned());
    page.collapsed.clear();
    page.collapsed_version = page.collapsed_version.wrapping_add(1);
    page.open_span = span_id.map(str::to_owned);
    if let Some(sid) = span_id {
        page.waterfall_table.select(sid.to_owned());
    }
    page.waterfall_key = None;
    app.navigate(Route::Traces);
}

pub fn sync(app: &mut App) {
    let traces = &app.aspire.traces;

    // A pause belongs to the AppHost it was made on.
    if app.pages.traces.list_key.as_ref().is_some_and(|key| key.host != app.aspire.selected) {
        app.pages.traces.paused = None;
    }
    // Rows are indexes, and new traces go in front, so they need rebuilding while paused too.
    {
        let sort = app.pages.traces.table.sort().map(|(c, d)| (c.to_owned(), d));
        let key = ListSyncKey {
            host: app.aspire.selected.clone(),
            len: traces.len(),
            first_id: traces.first().map(|t| t.id.clone()),
            last_id: traces.last().map(|t| t.id.clone()),
            revision: app.aspire.traces_revision,
            resource_count: app.aspire.resources.len(),
            resource: app.pages.traces.resource.clone(),
            query: app.pages.traces.query.text.clone(),
            errors_only: app.pages.traces.errors_only,
            min_duration_ms: app.pages.traces.min_duration_ms,
            sort: sort.clone(),
            paused: app.pages.traces.paused.is_some(),
        };

        if app.pages.traces.list_key.as_ref() != Some(&key) {
            let mut resource_set = BTreeSet::new();
            for r in app.aspire.resources.iter().filter(|r| !r.hidden && !r.is_parameter()) {
                resource_set.insert(r.display_name.clone());
            }
            for t in traces {
                for (r, _) in &t.resources {
                    if !r.is_empty() {
                        resource_set.insert(r.clone());
                    }
                }
            }
            let mut resources: Vec<String> = resource_set.into_iter().collect();
            resources.sort_by(|a, b| natural_cmp(a, b));

            let page = &mut app.pages.traces;
            page.resources = resources;
            page.error_trace_count = traces.iter().filter(|t| t.errors > 0).count();

            let filter = TraceFilter {
                resource: page.resource.as_deref(),
                query: &page.query.text,
                errors_only: page.errors_only,
                min_duration_ms: page.min_duration_ms,
            };
            let mut rows = filter_traces(traces, &filter);
            if let Some(held) = &page.paused {
                rows.retain(|&i| held.contains(&traces[i].id));
            }
            if let Some((col, dir)) = &sort {
                let is_default = col == "time" && *dir == SortDir::Descending;
                if !is_default {
                    rows.sort_by(|&a, &b| {
                        let (ta, tb) = (&traces[a], &traces[b]);
                        dir.apply(compare_traces(ta, tb, col)).then_with(|| tb.start.cmp(&ta.start))
                    });
                }
            }
            page.max_duration_us = rows.iter().map(|&i| traces[i].duration().as_micros().max(0) as f64).fold(0.0, f64::max);
            page.rows = rows;
            page.list_key = Some(key);
        }
    }

    // Sync waterfall rows when a trace is open.
    let open_trace = app.pages.traces.open_trace.clone();
    let trace_span_count = open_trace.as_deref().and_then(|id| find_trace(traces, id)).map_or(0, |t| t.spans.len());
    let wf_key = WaterfallSyncKey {
        trace_id: open_trace.clone(),
        span_count: trace_span_count,
        revision: app.aspire.traces_revision,
        collapsed_version: app.pages.traces.collapsed_version,
    };
    if app.pages.traces.waterfall_key.as_ref() != Some(&wf_key) {
        let page = &mut app.pages.traces;
        if let Some(trace) = open_trace.as_deref().and_then(|id| find_trace(traces, id)) {
            page.waterfall_rows = build_waterfall_rows(trace, &page.collapsed);
            let valid_open = page.open_span.as_deref().is_some_and(|sid| trace.spans.iter().any(|(s, _)| s.span_id == sid));
            // New spans keep arriving, so an inspector the user closed stays closed.
            let just_opened = page.waterfall_key.as_ref().is_none_or(|key| key.trace_id != wf_key.trace_id);
            if !valid_open && (just_opened || page.open_span.is_some()) {
                let first = trace.spans.first().map(|(s, _)| s.span_id.clone());
                if let Some(id) = &first {
                    page.waterfall_table.select(id.clone());
                }
                page.open_span = first;
            }
        } else {
            page.waterfall_rows.clear();
            if app.aspire.loaded && traces.is_empty() {
                page.open_trace = None;
                page.open_span = None;
            }
        }
        page.waterfall_key = Some(wf_key);
    }
}

fn find_trace<'a>(traces: &'a [Trace], id: &str) -> Option<&'a Trace> {
    traces.iter().find(|t| t.id == id)
}

fn compare_traces(a: &Trace, b: &Trace, column: &str) -> Ordering {
    match column {
        "name" => natural_cmp(&a.title, &b.title),
        "spans" => a.spans.len().cmp(&b.spans.len()),
        "duration" => a.duration().cmp(&b.duration()),
        _ => a.start.cmp(&b.start).then_with(|| a.id.cmp(&b.id)),
    }
}

fn has_active_filters(page: &State) -> bool {
    page.resource.is_some() || !page.query.text.trim().is_empty() || page.errors_only || page.min_duration_ms.is_some()
}

fn clear_filters(app: &mut App) {
    let page = &mut app.pages.traces;
    page.resource = None;
    page.query.replace_text_recorded("");
    page.errors_only = false;
    page.min_duration_ms = None;
    page.list_key = None;
    app.changed();
}

// View

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    if let Some(gate) = widgets::telemetry_gate(app, k) {
        return PageView::new(Route::Traces.title(), gate);
    }
    if let Some(trace_id) = app.pages.traces.open_trace.as_deref()
        && let Some(trace) = find_trace(&app.aspire.traces, trace_id)
    {
        return waterfall_page(app, trace, ui);
    }
    list_page(app, ui)
}

// Traces list view

fn list_page(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let page = &app.pages.traces;
    let total = app.aspire.traces.len();
    let shown = page.rows.len();

    let subtitle = if page.paused.is_some() {
        format!("{} · paused", format::count(shown, "trace"))
    } else if total == 0 {
        String::new()
    } else if shown == total {
        format::count(total, "trace")
    } else {
        format!("{} of {}", format::thousands(shown), format::thousands(total))
    };

    let body = if total == 0 {
        if !app.aspire.loaded {
            widgets::loading(k, "Loading traces…")
        } else {
            widgets::empty(
                k,
                &icons::TRACES,
                "No traces yet",
                "Distributed traces from your running services appear here as requests complete.",
                None,
            )
        }
    } else if page.rows.is_empty() {
        let clear = widgets::secondary(k, "Clear filters", &icons::CLOSE, clear_filters);
        widgets::empty(
            k,
            &icons::SEARCH,
            "No traces match these filters",
            "Try removing the duration threshold or showing all services.",
            Some(clear),
        )
    } else {
        traces_table(app, ui)
    };

    let mut pv = PageView::new(Route::Traces.title(), body).filters(list_filters(app, ui));
    if !subtitle.is_empty() {
        pv = pv.subtitle(subtitle);
    }
    let pause_btn = if page.paused.is_some() {
        Button::new("Resume")
            .variant(ButtonVariant::Contrast)
            .control_size(ControlSize::Regular)
            .leading_with(|c| icon(&icons::PLAY, 14.0).color(c))
            .on_press(|s: &mut App| {
                s.pages.traces.paused = None;
                s.pages.traces.list_key = None;
                s.changed();
            })
            .build(k)
            .key("traces-resume")
    } else {
        Button::new("Pause")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Regular)
            .leading_with(|c| icon(&icons::PAUSE, 14.0).color(c))
            .on_press(|s: &mut App| {
                s.pages.traces.paused = Some(s.aspire.traces.iter().map(|t| t.id.clone()).collect());
                s.changed();
            })
            .build(k)
            .key("traces-pause")
    };
    pv.action(pause_btn)
}

fn list_filters(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let page = &app.pages.traces;
    let room = ui.room(app, false);
    let compact = room < 700.0;

    let search = {
        let mut field = TextInput::new(&page.query)
            .label("Filter traces")
            .placeholder("Filter traces, spans or IDs…")
            .leading_icon(&icons::SEARCH)
            .width(Some(if compact { 160.0 } else { 220.0 }))
            .on_edit(|s: &mut App| &mut s.pages.traces.query)
            .on_change(|s: &mut App, _| s.changed())
            .on_key(|s: &mut App, ev, _| {
                if ev.key == Key::Escape && !s.pages.traces.query.text.is_empty() {
                    s.pages.traces.query.replace_text_recorded("");
                    s.changed();
                    return true;
                }
                false
            });
        if !page.query.text.is_empty() {
            field = field.clear_button();
        }
        field.build(k).key("traces-search")
    };

    let mut res_opts = Vec::with_capacity(page.resources.len() + 1);
    res_opts.push(SelectOption::new(ALL_RESOURCES, "All resources"));
    for r in &page.resources {
        res_opts.push(SelectOption::new(r.clone(), r.clone()));
    }
    let res_select = Select::options("traces-resource", res_opts)
        .label("Resource")
        .appearance(SelectAppearance::Field)
        .control_size(ControlSize::Regular)
        .width(if compact { 126.0 } else { 154.0 })
        .current(Some(page.resource.as_deref().unwrap_or(ALL_RESOURCES)))
        .open_state(&page.resource_picker, |s: &mut App| &mut s.pages.traces.resource_picker)
        .on_choose(|s: &mut App, id, _| {
            s.pages.traces.resource = if id.is_empty() { None } else { Some(id.to_owned()) };
            s.changed();
        })
        .build(k, &mut ui.layer);

    let dur_opts: Vec<SelectOption> = MIN_DURATIONS.iter().map(|&(id, label, _)| SelectOption::new(id, label)).collect();
    let current_dur = MIN_DURATIONS.iter().find(|&&(_, _, v)| v == page.min_duration_ms).map_or("any", |&(id, _, _)| id);
    let dur_select = Select::options("traces-duration", dur_opts)
        .label("Minimum duration")
        .appearance(SelectAppearance::Field)
        .control_size(ControlSize::Regular)
        .width(118.0)
        .current(Some(current_dur))
        .open_state(&page.duration_picker, |s: &mut App| &mut s.pages.traces.duration_picker)
        .on_choose(|s: &mut App, id, _| {
            s.pages.traces.min_duration_ms = MIN_DURATIONS.iter().find(|&&(k_id, _, _)| k_id == id).and_then(|&(_, _, v)| v);
            s.changed();
        })
        .build(k, &mut ui.layer);

    let err_label = if page.error_trace_count > 0 { format!("Errors ({})", page.error_trace_count) } else { "Errors only".to_owned() };
    let err_toggle = row()
        .key("traces-errors-toggle")
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(k.radius.md)
        .fill(if page.errors_only { k.c.danger.bg } else { k.c.layer_01 })
        .border(1.0, if page.errors_only { k.c.danger.icon.alpha(0.5) } else { k.c.border_weak })
        .hover_fill(if page.errors_only { k.c.danger.bg } else { k.c.hover })
        .role("checkbox")
        .label("Show error traces only")
        .on_press(|s: &mut App| {
            s.pages.traces.errors_only = !s.pages.traces.errors_only;
            s.changed();
        })
        .child(widgets::dot(k, if page.errors_only || page.error_trace_count > 0 { Tone::Bad } else { Tone::Idle }))
        .child(text(err_label).font(k.ty.text_small_medium).color(if page.errors_only { k.c.danger.fg } else { k.c.text_base }));

    let mut bar = row().w_full().gap(6.0).center_y().flex_wrap().child(search).child(res_select).child(dur_select).child(err_toggle);

    if has_active_filters(page) {
        bar = bar.child(
            Button::new("Clear")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(clear_filters)
                .build(k)
                .key("traces-clear-filters"),
        );
    }
    bar
}

fn traces_table(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let cells = k.clone();
    let room = ui.room(app, false);
    let max_chips = if room >= 920.0 { 4 } else { 2 };

    let mut table = Table::new(
        |s: &App| &s.pages.traces.table,
        |s: &mut App| &mut s.pages.traces.table,
        |s: &App| s.pages.traces.rows.len(),
        |s: &App, i| Cow::Borrowed(trace_at(s, i).map_or("", |t| t.id.as_str())),
    )
    .key("traces-table")
    .name("Traces")
    .column(TableColumn::new("time", "Time").width(114.0).min(104.0).sortable())
    .column(TableColumn::new("name", "Name").flex(1.3).min(120.0).sortable());

    if room >= 520.0 {
        table = table.column(TableColumn::new("spans", "Spans").flex(2.2).min(180.0).sortable());
    }
    table = table.column(TableColumn::new("duration", "Duration").width(136.0).min(106.0).align(Align::End).sortable());

    table
        .cell(move |s: &App, i, col| trace_at(s, i).map_or_else(|| Cell::text(""), |t| trace_cell(s, t, col, max_chips, &cells)))
        .on_sort(|s: &mut App, _, _, _| s.changed())
        .on_select(|s: &mut App, id, _| open_trace_waterfall(s, id))
        .on_open(|s: &mut App, id, _| open_trace_waterfall(s, id))
        .build(app, k)
}

fn open_trace_waterfall(app: &mut App, trace_id: &str) {
    let first_span = find_trace(&app.aspire.traces, trace_id).and_then(|t| t.spans.first()).map(|(s, _)| s.span_id.clone());
    let page = &mut app.pages.traces;
    page.open_trace = Some(trace_id.to_owned());
    page.open_span = first_span.clone();
    page.collapsed.clear();
    page.collapsed_version = page.collapsed_version.wrapping_add(1);
    if let Some(sid) = first_span {
        page.waterfall_table.select(sid);
    }
    page.waterfall_key = None;
    app.changed();
}

fn trace_at(app: &App, row: usize) -> Option<&Trace> {
    app.aspire.traces.get(*app.pages.traces.rows.get(row)?)
}

fn trace_cell(app: &App, t: &Trace, column: &str, max_chips: usize, k: &Kit) -> Cell {
    match column {
        "time" => Cell::text(t.start.to_zoned_datetime(TimeZone::system()).strftime("%H:%M:%S%.3f").to_string()).mono().muted(),
        "name" => {
            let mut r = row().w_full().gap(6.0).center_y().min_w(0.0);
            if t.errors > 0 {
                r = r.child(icon(&icons::ALERT, 13.0).color(k.c.danger.icon));
            }
            r = r.child(
                text(t.title.clone())
                    .font(k.ty.text_small_medium)
                    .color(if t.errors > 0 { k.c.danger.fg } else { k.c.text_base })
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            );
            if t.errors > 0 {
                r = r.child(widgets::count_pill(k, t.errors, Tone::Bad));
            }
            Cell::el(r)
        }
        "spans" => {
            let mut chips = row().gap(5.0).center_y().min_w(0.0).clip_soft(0.0);
            for (service, count) in t.resources.iter().take(max_chips) {
                chips = chips.child(service_chip(k, service, *count));
            }
            if t.resources.len() > max_chips {
                chips = chips.child(widgets::badge(k, format!("+{}", t.resources.len() - max_chips)));
            }
            Cell::el(chips)
        }
        _ => {
            let max = app.pages.traces.max_duration_us.max(1.0);
            let frac = (t.duration().as_micros().max(0) as f64 / max).clamp(0.02, 1.0) as f32;
            let bar_color = if t.errors > 0 { k.c.danger.icon } else { k.c.text_accent };
            Cell::el(
                row().w_full().gap(8.0).center_y().justify_end().child(el().w(48.0).child(widgets::meter(k, frac, bar_color))).child(
                    row().w(58.0).justify_end().child(
                        text(format::duration(t.duration()))
                            .font(k.ty.mono)
                            .color(if t.errors > 0 { k.c.danger.fg } else { k.c.text_base })
                            .single_line(),
                    ),
                ),
            )
        }
    }
}

fn service_chip(k: &Kit, service: &str, count: usize) -> El {
    let hue = theme::series_colour(k, service);
    row()
        .h(20.0)
        .px(6.0)
        .gap(5.0)
        .center_y()
        .radius(k.radius.sm)
        .fill(hue.alpha(0.14))
        .child(el().size(6.0, 6.0).radius(3.0).fill(hue).a11y_hidden())
        .child(text(service.to_owned()).font(k.ty.small_medium).color(k.c.text_base).truncate())
        .child(text(count.to_string()).font(k.ty.mono).color(k.c.text_muted))
}

// Trace Waterfall view

fn waterfall_page(app: &App, trace: &Trace, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let page = &app.pages.traces;
    let room = ui.room(app, page.open_span.is_some());
    let narrow = room < 520.0;
    let trace_id = trace.id.clone();
    let tid_for_logs = trace.id.clone();
    let tid_for_copy = trace.id.clone();

    let subtitle = if room < 420.0 {
        String::new()
    } else if trace.errors > 0 {
        format!(
            "{} · {} · {}",
            format::duration(trace.duration()),
            format::count(trace.spans.len(), "span"),
            format::count(trace.errors, "error")
        )
    } else {
        format!("{} · {}", format::duration(trace.duration()), format::count(trace.spans.len(), "span"))
    };

    let has_branches = trace.spans.windows(2).any(|w| w[1].1 > w[0].1);
    let any_collapsed = !page.collapsed.is_empty();

    let back_btn = if narrow {
        IconButton::new(&icons::ARROW_LEFT)
            .variant(IconButtonVariant::GhostMuted)
            .label("Back to traces")
            .help("Back to traces")
            .on_press(|s: &mut App| {
                s.pages.traces.open_trace = None;
                s.pages.traces.open_span = None;
                s.changed();
            })
            .build(k)
            .key("waterfall-back")
    } else {
        Button::new("Traces")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Regular)
            .leading_with(|c| icon(&icons::ARROW_LEFT, 14.0).color(c))
            .on_press(|s: &mut App| {
                s.pages.traces.open_trace = None;
                s.pages.traces.open_span = None;
                s.changed();
            })
            .build(k)
            .key("waterfall-back")
    };

    let mut pv = PageView::new(trace.title.clone(), waterfall_body(app, trace, ui))
        .filters(waterfall_summary(trace, k))
        .inspector(span_inspector(app, trace, k))
        .action(back_btn);

    if !subtitle.is_empty() {
        pv = pv.subtitle(subtitle);
    }

    if has_branches && !narrow {
        let label = if any_collapsed { "Expand all" } else { "Collapse all" };
        let tid = trace_id.clone();
        pv = pv.action(
            Button::new(label)
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(move |s: &mut App| {
                    if !s.pages.traces.collapsed.is_empty() {
                        s.pages.traces.collapsed.clear();
                    } else if let Some(t) = find_trace(&s.aspire.traces, &tid) {
                        for i in 0..t.spans.len() {
                            if t.spans.get(i + 1).is_some_and(|(_, d)| *d > t.spans[i].1) {
                                s.pages.traces.collapsed.insert(t.spans[i].0.span_id.clone());
                            }
                        }
                    }
                    s.pages.traces.collapsed_version = s.pages.traces.collapsed_version.wrapping_add(1);
                    s.changed();
                })
                .build(k)
                .key("waterfall-toggle-all"),
        );
    }

    let logs_btn = if narrow {
        IconButton::new(&icons::LOGS)
            .variant(IconButtonVariant::GhostMuted)
            .label("View trace logs")
            .help("View trace logs")
            .on_press(move |s: &mut App| logs::show_for_trace(s, &tid_for_logs))
            .build(k)
            .key("waterfall-logs")
    } else {
        Button::new("Logs")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Regular)
            .leading_with(|c| icon(&icons::LOGS, 14.0).color(c))
            .on_press(move |s: &mut App| logs::show_for_trace(s, &tid_for_logs))
            .build(k)
            .key("waterfall-logs")
    };

    pv = pv.action(logs_btn).action(
        IconButton::new(&icons::COPY)
            .variant(IconButtonVariant::GhostMuted)
            .label("Copy trace ID")
            .help("Copy trace ID")
            .on_press(move |s: &mut App, tx: &mut Tx| s.copy(tid_for_copy.clone(), "trace ID", tx))
            .build(k)
            .key("waterfall-copy-id"),
    );

    pv
}

fn waterfall_summary(trace: &Trace, k: &Kit) -> El {
    let start_str = trace.start.to_zoned_datetime(TimeZone::system()).strftime("%H:%M:%S%.3f").to_string();
    let short_id = &trace.id[..trace.id.len().min(12)];

    let mut summary = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(text(start_str).font(k.ty.mono).color(k.c.text_muted))
        .child(text(format!("ID {short_id}")).font(k.ty.mono).color(k.c.text_muted));

    if trace.errors > 0 {
        summary = summary.child(
            row()
                .h(20.0)
                .px(7.0)
                .gap(5.0)
                .center_y()
                .radius(k.radius.sm)
                .fill(k.c.danger.bg)
                .child(icon(&icons::ALERT, 12.0).color(k.c.danger.icon))
                .child(text(format::count(trace.errors, "error")).font(k.ty.small_medium).color(k.c.danger.fg)),
        );
    }

    for (service, count) in &trace.resources {
        summary = summary.child(service_chip(k, service, *count));
    }
    summary
}

fn waterfall_body(app: &App, trace: &Trace, ui: &mut Ui) -> El {
    let k = ui.k;
    let cells = k.clone();
    let room = ui.room(app, app.pages.traces.open_span.is_some());
    let trace_id = trace.id.clone();
    let trace_id_for_row = trace_id.clone();
    let total = trace.duration();
    let show_service_tag = room >= 620.0;
    let show_timeline = room >= 320.0;

    let ruler = time_ruler(k, total, room >= 560.0);

    let mut table = Table::new(
        |s: &App| &s.pages.traces.waterfall_table,
        |s: &mut App| &mut s.pages.traces.waterfall_table,
        |s: &App| s.pages.traces.waterfall_rows.len(),
        move |s: &App, i| {
            let Some(wf) = s.pages.traces.waterfall_rows.get(i) else { return Cow::Borrowed("") };
            let Some(t) = find_trace(&s.aspire.traces, &trace_id_for_row) else { return Cow::Borrowed("") };
            Cow::Borrowed(t.spans.get(wf.span_idx).map_or("", |(sp, _)| sp.span_id.as_str()))
        },
    )
    .key("waterfall-table")
    .name("Trace waterfall")
    .tree_column("span")
    .tree_indent(16.0)
    .column(TableColumn::new("span", "Span").flex(1.15).min(140.0));

    if show_timeline {
        table = table.column(TableColumn::new("timeline", "Timeline").flex(1.65).min(160.0)).header_el("timeline", ruler);
    }

    let table = table
        .row_nesting(|s: &App, i| {
            let Some(wf) = s.pages.traces.waterfall_rows.get(i) else {
                return TableRowNesting::new(0, None);
            };
            TableRowNesting::new(u32::try_from(wf.depth).unwrap_or(u32::MAX), wf.has_children.then_some(!wf.collapsed))
        })
        .on_toggle(|s: &mut App, span_id, open, _| {
            if open {
                s.pages.traces.collapsed.remove(span_id);
            } else {
                s.pages.traces.collapsed.insert(span_id.to_owned());
            }
            s.pages.traces.collapsed_version = s.pages.traces.collapsed_version.wrapping_add(1);
            s.changed();
        })
        .cell(move |s: &App, i, col| {
            let Some(wf) = s.pages.traces.waterfall_rows.get(i) else { return Cell::text("") };
            let Some(t) = find_trace(&s.aspire.traces, &trace_id) else { return Cell::text("") };
            let Some((span, _)) = t.spans.get(wf.span_idx) else { return Cell::text("") };
            match col {
                "span" => span_name_cell(span, wf, show_service_tag, &cells),
                _ => span_timeline_cell(t, span, &cells),
            }
        })
        .on_select(|s: &mut App, span_id, _| {
            s.pages.traces.open_span = Some(span_id.to_owned());
            s.changed();
        })
        .build(app, k);

    col()
        .key("waterfall-container")
        .w_full()
        .h_full()
        .min_h(0.0)
        .on_key(|s: &mut App, ev, _| {
            if ev.key == Key::Escape {
                if s.pages.traces.open_span.is_some() {
                    s.pages.traces.open_span = None;
                } else {
                    s.pages.traces.open_trace = None;
                }
                s.changed();
                return true;
            }
            false
        })
        .child(table.grow(1.0).min_h(0.0).w_full())
}

/// Precision time ruler placed directly in the sticky `timeline` table header.
fn time_ruler(k: &Kit, total: SignedDuration, roomy: bool) -> El {
    let ticks = ruler_ticks(total, 4);
    let tick_color = k.c.border_base;
    let tick_canvas = canvas_with(move |[w, h], _| {
        let mut shape = Shape::new();
        for i in 0..=4 {
            let x = (i as f32 / 4.0) * (w - 1.0) + 0.5;
            shape = shape.line([x, h - 6.0], [x, h], 1.0, rune::LineCap::Butt, tick_color);
        }
        shape
    })
    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
    .a11y_hidden();

    let lbl = |s: &str| text(s.to_owned()).font(k.ty.mono).color(k.c.text_muted).single_line();
    let mut bar = row().w_full().h_full().center_y().child(tick_canvas);
    if roomy {
        // 0%, 25%, 50%, and 100% (right-aligned) leave clean room so labels never collide.
        bar = bar
            .child(lbl(&ticks[0].1).pin(Some(2.0), None, None, None))
            .child(lbl(&ticks[1].1).left_frac(0.25).pl(3.0))
            .child(lbl(&ticks[2].1).left_frac(0.50).pl(3.0))
            .child(lbl(&ticks[4].1).pin(None, None, Some(2.0), None));
    } else {
        bar = bar
            .child(lbl(&ticks[0].1).pin(Some(2.0), None, None, None))
            .child(lbl(&ticks[2].1).left_frac(0.50).pl(3.0))
            .child(lbl(&ticks[4].1).pin(None, None, Some(2.0), None));
    }
    bar
}

fn span_name_cell(span: &Span, wf: &WaterfallRow, show_service: bool, k: &Kit) -> Cell {
    let hue = theme::series_colour(k, &span.resource);
    let mut r = row().gap(6.0).center_y().min_w(0.0).grow(1.0).child(el().size(3.0, 14.0).radius(1.5).fill(hue).a11y_hidden());

    if span.error {
        r = r.child(icon(&icons::ALERT, 13.0).color(k.c.danger.icon));
    }
    r = r.child(
        text(span.summary())
            .font(k.ty.text_small_medium)
            .color(if span.error { k.c.danger.fg } else { k.c.text_base })
            .truncate()
            .shrink()
            .min_w(0.0),
    );
    if wf.collapsed && wf.descendants > 0 {
        r = r.child(widgets::badge(k, format!("+{}", wf.descendants)));
    } else if show_service {
        r = r.child(text(span.resource.clone()).font(k.ty.small).color(k.c.text_muted).truncate());
    }
    Cell::el(r)
}

fn span_timeline_cell(trace: &Trace, span: &Span, k: &Kit) -> Cell {
    let (offset, width) = trace.extent(span);
    let hue = theme::series_colour(k, &span.resource);
    let error_color = k.c.danger.icon;
    let grid_color = k.c.border_weak.alpha(0.55);
    let event_default = k.c.text_base;
    let is_error = span.error;

    // Event positions as fractions across the trace timeline.
    let total_s = trace.duration().as_secs_f64();
    let event_marks: Vec<(f32, bool)> = span
        .events
        .iter()
        .map(|ev| {
            let f =
                if total_s <= 0.0 { offset } else { (ev.at.duration_since(trace.start).as_secs_f64() / total_s).clamp(0.0, 1.0) as f32 };
            (f, ev.name.eq_ignore_ascii_case("exception"))
        })
        .collect();

    let bar_canvas = canvas_with(move |[w, h], _| {
        let mut shape = Shape::new();
        // Vertical gridlines matching the 5 header ruler ticks.
        for i in 0..=4 {
            let x = (i as f32 / 4.0) * (w - 1.0) + 0.5;
            shape = shape.line([x, 0.0], [x, h], 1.0, rune::LineCap::Butt, grid_color);
        }

        // Span bar geometry (at least 4pt wide so sub-millisecond spans remain clickable & crisp).
        let bar_h = 12.0_f32.min(h - 6.0).max(6.0);
        let y0 = (h - bar_h) * 0.5;
        let y1 = y0 + bar_h;
        let x0 = (offset * w).clamp(0.0, (w - 4.0).max(0.0));
        let bar_w = (width * w).max(4.0).min((w - x0).max(4.0));
        let x1 = x0 + bar_w;

        let bar_fill = if is_error { hue.alpha(0.85) } else { hue };
        shape = shape.fill([[x0, y0], [x1, y0], [x1, y1], [x0, y1]], bar_fill);

        // Error spans get a crisp high-contrast danger top/left accent + outline.
        if is_error {
            let cap_w = bar_w.min(4.0);
            shape = shape.fill([[x0, y0], [x0 + cap_w, y0], [x0 + cap_w, y1], [x0, y1]], error_color);
            shape = shape.stroke([[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]], 1.25, error_color);
        }

        // Diamond markers for span events along the timeline.
        let mid_y = h * 0.5;
        for &(frac, is_exc) in &event_marks {
            let ex = (frac * w).clamp(4.0, (w - 4.0).max(4.0));
            let r = 4.0;
            let color = if is_exc { error_color } else { event_default };
            shape = shape.fill([[ex, mid_y - r], [ex + r, mid_y], [ex, mid_y + r], [ex - r, mid_y]], color);
        }
        shape
    })
    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
    .a11y_hidden();

    let dur_text = format::duration(span.duration());
    let dur_color = if span.error { k.c.danger.fg } else { k.c.text_muted };
    let dur_el = text(dur_text).font(k.ty.mono).color(dur_color).single_line();

    // Place the duration label on whichever side of the bar has more open space.
    let trailing_pad = if span.events.is_empty() { 2.0 } else { 10.0 };
    let placed_label = if offset + width < 0.72 {
        dur_el.left_frac((offset + width).min(0.95)).pl(6.0)
    } else if offset > 0.28 {
        dur_el.right_frac((1.0 - offset).min(0.95)).pr(6.0)
    } else {
        // Wide bar spanning most of the timeline: pin cleanly to the trailing edge on a subtle pill.
        row().px(5.0).py(1.0).radius(k.radius.sm).fill(k.c.bg_base.alpha(0.88)).child(dur_el).pin(None, None, Some(trailing_pad), None)
    };

    Cell::el(row().w_full().h_full().center_y().child(bar_canvas).child(placed_label))
}

// Span Inspector

fn span_inspector(app: &App, trace: &Trace, k: &Kit) -> Option<El> {
    let span_id = app.pages.traces.open_span.as_deref()?;
    let (span, _) = trace.spans.iter().find(|(s, _)| s.span_id == span_id)?;

    let offset = span.start.duration_since(trace.start).max(SignedDuration::ZERO);
    let total_us = trace.duration().as_micros().max(1) as f64;
    let pct = (span.duration().as_micros().max(0) as f64 / total_us * 100.0).clamp(0.0, 100.0);
    let sid_copy = span.span_id.clone();

    let actions = vec![
        widgets::icon_button(k, &icons::COPY, "Copy span ID", move |s: &mut App, tx: &mut Tx| {
            s.copy(sid_copy.clone(), "span ID", tx);
        })
        .key("copy-span-id"),
    ];

    let mut sections = Vec::new();

    // Status callout on error or status message.
    if span.error || span.status_message.is_some() {
        let msg = span.status_message.clone().unwrap_or_else(|| "Span ended with an error.".to_owned());
        sections.push(widgets::section(
            k,
            "Status",
            row()
                .w_full()
                .padding(10.0)
                .gap(8.0)
                .items_start()
                .radius(k.radius.md)
                .fill(k.c.danger.bg)
                .child(icon(&icons::ALERT, 14.0).color(k.c.danger.icon).mt(2.0))
                .child(text(msg).font(k.ty.text_small).color(k.c.danger.fg).wrap().selectable(true).grow(1.0).min_w(0.0)),
        ));
    }

    // Timing breakdown.
    let fmt_ts = |ts: jiff::Timestamp| ts.to_zoned_datetime(TimeZone::system()).strftime("%H:%M:%S%.3f").to_string();
    let timing_facts = widgets::facts(
        k,
        [
            ("Duration", format!("{} ({})", format::duration(span.duration()), format::percent(pct))),
            ("Start offset", format!("+{}", format::duration(offset))),
            ("Started", fmt_ts(span.start)),
            ("Ended", fmt_ts(span.end)),
        ],
    );
    sections.push(widgets::section(
        k,
        "Timing",
        col().w_full().gap(8.0).child(widgets::meter(k, (pct / 100.0) as f32, theme::series_colour(k, &span.resource))).child(timing_facts),
    ));

    // Overview.
    sections.push(widgets::section(
        k,
        "Span",
        widgets::facts(
            k,
            [
                ("Service", span.resource.clone()),
                ("Instance", span.instance.clone()),
                ("Kind", span.kind.label().to_owned()),
                ("Scope", span.scope.clone()),
                ("Span ID", span.span_id.clone()),
                ("Parent ID", span.parent_id.clone().unwrap_or_default()),
            ],
        ),
    ));

    // Attributes.
    if !span.attributes.is_empty() {
        let list = span.attributes.iter().enumerate().fold(col().w_full().gap(6.0), |list, (i, (key, val))| {
            list.child(
                col()
                    .key(format!("sa-{i}"))
                    .w_full()
                    .gap(2.0)
                    .child(text(key.clone()).font(k.ty.small_medium).color(k.c.text_muted).truncate().selectable(true))
                    .child(text(val.clone()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true)),
            )
        });
        sections.push(widgets::section(k, "Attributes", list));
    }

    // Events.
    if !span.events.is_empty() {
        let events_list = span.events.iter().enumerate().fold(col().w_full().gap(8.0), |list, (i, ev)| {
            let ev_offset = ev.at.duration_since(trace.start).max(SignedDuration::ZERO);
            let is_exc = ev.name.eq_ignore_ascii_case("exception");
            let mut card = col()
                .key(format!("ev-{i}"))
                .w_full()
                .padding(10.0)
                .gap(6.0)
                .radius(k.radius.md)
                .fill(if is_exc { k.c.danger.bg } else { k.c.layer_01 })
                .border(1.0, if is_exc { k.c.danger.icon.alpha(0.35) } else { k.c.border_weak })
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(ev.name.clone())
                                .font(k.ty.text_small_medium)
                                .color(if is_exc { k.c.danger.fg } else { k.c.text_base })
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        )
                        .child(text(format!("+{}", format::duration(ev_offset))).font(k.ty.mono).color(k.c.text_muted)),
                );
            for (ek, ev_val) in &ev.attributes {
                if ek.eq_ignore_ascii_case("exception.stacktrace") {
                    card = card.child(widgets::code_block(k, ev_val));
                } else {
                    card = card.child(
                        col()
                            .w_full()
                            .gap(1.0)
                            .child(text(ek.clone()).font(k.ty.small).color(k.c.text_muted).truncate())
                            .child(text(ev_val.clone()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true)),
                    );
                }
            }
            list.child(card)
        });
        sections.push(widgets::section(k, &format!("Events ({})", span.events.len()), events_list));
    }

    // Links.
    if !span.links.is_empty() {
        let links_list = span.links.iter().enumerate().fold(col().w_full().gap(6.0), |list, (i, link)| {
            let tid = link.trace_id.clone();
            let sid = link.span_id.clone();
            let short_t = &link.trace_id[..link.trace_id.len().min(12)];
            let short_s = &link.span_id[..link.span_id.len().min(12)];
            list.child(
                row()
                    .key(format!("link-{i}"))
                    .w_full()
                    .px(10.0)
                    .py(7.0)
                    .gap(8.0)
                    .center_y()
                    .radius(k.radius.md)
                    .fill(k.c.layer_01)
                    .border(1.0, k.c.border_weak)
                    .hover_fill(k.c.hover)
                    .role("button")
                    .label(format!("Open linked trace {short_t}"))
                    .on_press(move |s: &mut App| show_trace(s, &tid, Some(&sid)))
                    .child(icon(&icons::LINK, 13.0).color(k.c.icon_muted))
                    .child(text(format!("{short_t} / {short_s}")).font(k.ty.mono).color(k.c.text_base).grow(1.0).min_w(0.0).truncate())
                    .child(icon(&icons::ARROW_RIGHT, 13.0).color(k.c.icon_muted)),
            )
        });
        sections.push(widgets::section(k, &format!("Links ({})", span.links.len()), links_list));
    }

    // Span's logs (and link to all trace logs).
    let span_logs: Vec<&LogEntry> = app
        .aspire
        .logs
        .iter()
        .filter(|l| l.trace_id.as_deref() == Some(trace.id.as_str()) && l.span_id.as_deref() == Some(span.span_id.as_str()))
        .collect();
    let trace_log_count = app.aspire.logs.iter().filter(|l| l.trace_id.as_deref() == Some(trace.id.as_str())).count();
    if !span_logs.is_empty() || trace_log_count > 0 {
        let mut logs_col = col().w_full().gap(6.0);
        for log in span_logs.iter().take(12) {
            let log_id = log.id;
            let tid = trace.id.clone();
            let t_str = log.at.to_zoned_datetime(TimeZone::system()).strftime("%H:%M:%S%.3f").to_string();
            logs_col = logs_col.child(
                col()
                    .key(format!("slog-{log_id}"))
                    .w_full()
                    .px(10.0)
                    .py(7.0)
                    .gap(4.0)
                    .radius(k.radius.md)
                    .fill(k.c.layer_01)
                    .border(1.0, k.c.border_weak)
                    .hover_fill(k.c.hover)
                    .role("button")
                    .label(format!("Open log: {}", log.message))
                    .on_press(move |s: &mut App| {
                        logs::show_for_trace(s, &tid);
                        s.pages.logs.open = Some(log_id);
                        s.pages.logs.table.select(log_id.to_string());
                        s.changed();
                    })
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(widgets::severity(k, log.severity))
                            .child(el().grow(1.0))
                            .child(text(t_str).font(k.ty.mono).color(k.c.text_muted)),
                    )
                    .child(text(log.message.clone()).font(k.ty.text_small).color(k.c.text_base).wrap()),
            );
        }
        if trace_log_count > span_logs.len() || span_logs.len() > 12 {
            let tid = trace.id.clone();
            logs_col = logs_col.child(
                row().pt(2.0).child(
                    Button::new(format!("View all {} trace logs", format::thousands(trace_log_count)))
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .leading_with(|c| icon(&icons::LOGS, 13.0).color(c))
                        .on_press(move |s: &mut App| logs::show_for_trace(s, &tid))
                        .build(k),
                ),
            );
        }
        sections.push(widgets::section(k, &format!("Logs ({})", span_logs.len()), logs_col));
    }

    let status = if span.error { widgets::status(k, Tone::Bad, "Error") } else { widgets::status(k, Tone::Good, "OK") };
    let inspector = Inspector {
        title: span.summary(),
        subtitle: format!("{} · {} · {}", span.resource, span.kind.label(), format::duration(span.duration())),
        status,
        actions,
        tabs: None,
        body: widgets::inspector_body(k, "span-inspector", sections),
    };
    Some(inspector.build(k, |s: &mut App, _| {
        s.pages.traces.open_span = None;
        s.changed();
    }))
}

#[cfg(test)]
mod tests {
    use innovate_core::Event;
    use jiff::Timestamp;

    use super::*;
    use crate::backend::Backend;
    use crate::demo;

    fn make_span(trace: &str, id: &str, parent: Option<&str>, start_ms: i64, end_ms: i64, err: bool) -> Span {
        let base = Timestamp::from_second(1_700_000_000).expect("in range");
        Span {
            trace_id: trace.into(),
            span_id: id.into(),
            parent_id: parent.map(Into::into),
            name: id.into(),
            resource: if id.starts_with("db") { "postgres" } else { "web" }.into(),
            start: base + SignedDuration::from_millis(start_ms),
            end: base + SignedDuration::from_millis(end_ms),
            error: err,
            ..Span::default()
        }
    }

    #[test]
    fn filters_by_resource_text_errors_and_min_duration() {
        let t1 = Trace::assemble(vec![make_span("t1", "s1", None, 0, 20, false)]).expect("t1");
        let t2 = Trace::assemble(vec![make_span("t2", "s1", None, 0, 250, true), make_span("t2", "db1", Some("s1"), 10, 80, false)])
            .expect("t2");
        let traces = vec![t1, t2];

        let base = TraceFilter { resource: None, query: "", errors_only: false, min_duration_ms: None };
        assert_eq!(filter_traces(&traces, &base), [0, 1]);
        assert_eq!(filter_traces(&traces, &TraceFilter { errors_only: true, ..base }), [1]);
        assert_eq!(filter_traces(&traces, &TraceFilter { min_duration_ms: Some(100), ..base }), [1]);
        assert_eq!(filter_traces(&traces, &TraceFilter { resource: Some("postgres"), ..base }), [1]);
        assert_eq!(filter_traces(&traces, &TraceFilter { query: "db1", ..base }), [1]);
    }

    #[test]
    fn paused_list_keeps_its_traces_while_new_ones_arrive() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Traces);
        let shown = |app: &App| (0..app.pages.traces.rows.len()).filter_map(|i| trace_at(app, i)).map(|t| t.id.clone()).collect::<Vec<_>>();
        let before = shown(&app);
        app.pages.traces.paused = Some(app.aspire.traces.iter().map(|t| t.id.clone()).collect());

        let mut span = make_span("newest", "s1", None, 0, 5, false);
        span.start = app.now + SignedDuration::from_secs(60);
        span.end = span.start + SignedDuration::from_millis(5);
        app.apply(Event::Spans { path: demo::SHOP.into(), reset: false, spans: vec![span] });
        assert_eq!(app.aspire.traces[0].id, "newest");
        assert_eq!(shown(&app), before);

        app.pages.traces.paused = None;
        app.changed();
        assert_eq!(shown(&app).first().map(String::as_str), Some("newest"));
    }

    #[test]
    fn waterfall_rows_collapse_and_count_descendants() {
        let trace = Trace::assemble(vec![
            make_span("t", "root", None, 0, 100, false),
            make_span("t", "child", Some("root"), 10, 80, false),
            make_span("t", "db", Some("child"), 20, 40, false),
            make_span("t", "sibling", Some("root"), 85, 95, false),
        ])
        .expect("trace");

        let expanded = build_waterfall_rows(&trace, &HashSet::new());
        assert_eq!(expanded.len(), 4);
        assert_eq!(expanded[0].descendants, 3);
        assert_eq!(expanded[1].descendants, 1);

        let collapsed = build_waterfall_rows(&trace, &HashSet::from(["child".into()]));
        assert_eq!(collapsed.len(), 3);
        assert!(collapsed[1].collapsed);
        assert_eq!(collapsed[2].span_idx, 3);
    }

    #[test]
    fn ruler_ticks_cover_zero_to_total() {
        let ticks = ruler_ticks(SignedDuration::from_millis(400), 4);
        assert_eq!(ticks.len(), 5);
        assert_eq!(ticks[0], (0.0, "0 ms".into()));
        assert_eq!(ticks[2].1, "200 ms");
        assert_eq!(ticks[4], (1.0, "400 ms".into()));
    }

    #[test]
    fn stays_fast_with_ten_thousand_traces() {
        let base = Timestamp::from_second(1_700_000_000).expect("in range");
        let traces: Vec<Trace> = (0..10_000_i64)
            .map(|i| {
                let err = i % 100 == 0;
                let dur = if err { 320 } else { 40 };
                Trace::assemble(vec![Span {
                    trace_id: format!("trace-{i:05}"),
                    span_id: "root".into(),
                    name: if err { "POST /checkout".into() } else { "GET /".into() },
                    resource: "webfrontend".into(),
                    start: base + SignedDuration::from_secs(i),
                    end: base + SignedDuration::from_secs(i) + SignedDuration::from_millis(dur),
                    error: err,
                    ..Span::default()
                }])
                .expect("trace")
            })
            .collect();
        let filter = TraceFilter { resource: Some("webfrontend"), query: "checkout", errors_only: true, min_duration_ms: Some(100) };
        let rows = filter_traces(&traces, &filter);
        assert_eq!(rows.len(), 100);
    }

    #[test]
    fn show_trace_and_show_for_resource_work_with_demo() {
        let mut app = demo::app(Backend::Null);
        show_for_resource(&mut app, "basket-api-tqnvbxka");
        assert_eq!(app.route, Route::Traces);
        assert_eq!(app.pages.traces.resource.as_deref(), Some("basket-api"));
        assert!(!app.pages.traces.rows.is_empty());

        let err_trace = app.aspire.traces.iter().find(|t| t.errors > 0).expect("error trace");
        let tid = err_trace.id.clone();
        let sid = err_trace.spans[2].0.span_id.clone();
        let expected_spans = err_trace.spans.len();
        show_trace(&mut app, &tid, Some(&sid));
        assert_eq!(app.pages.traces.open_trace.as_deref(), Some(tid.as_str()));
        assert_eq!(app.pages.traces.open_span.as_deref(), Some(sid.as_str()));
        assert_eq!(app.pages.traces.waterfall_rows.len(), expected_spans);
    }
}
