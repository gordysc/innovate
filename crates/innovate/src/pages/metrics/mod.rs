//! OpenTelemetry metrics: grouped instrument browser, kind-aware charts, attribute split/filter and values table.

pub mod data;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use innovate_core::format;
use innovate_core::telemetry::{Instrument, InstrumentId, InstrumentKind, MetricData};
use rune::{El, Key, TextEdit, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Kit, LineChart, SegmentedControl, Select, SelectAppearance, SelectOption, SelectState, TextInput,
    natural_cmp,
};

use self::data::{
    AttributeFacet, CounterMode, HistogramMode, MetricPlot, PlotView, ResourceGroup, SplitBy, WINDOWS, build_metric_plot, extract_facets,
    format_compact_number, format_rate_axis, format_rate_value, format_unit_axis, format_unit_value, group_instruments, human_unit_name,
    kind_label, kind_short,
};
use crate::app::{App, Route, Watches};
use crate::icons;
use crate::pages::logs::resolve_telemetry_resource;
use crate::theme;
use crate::ui::widgets;
use crate::ui::{PageView, Ui};

const ALL_RESOURCES: &str = "";
const SPLIT_ALL: &str = "__all__";
const SPLIT_COMBINED: &str = "__combined__";

#[derive(Clone, Debug, PartialEq, Eq)]
struct ListSyncKey {
    host: Option<String>,
    len: usize,
    first: Option<InstrumentId>,
    last: Option<InstrumentId>,
    resource_filter: Option<String>,
    query: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PlotSyncKey {
    instrument: Option<InstrumentId>,
    metric_id: Option<InstrumentId>,
    series_len: usize,
    point_count: usize,
    last_end: Option<i128>,
    attr_filters: BTreeMap<String, String>,
    split_by: SplitBy,
    counter_mode: CounterMode,
    histogram_mode: HistogramMode,
    window_seconds: u32,
}

/// Rows shown before the user asks for all of them.
const FIRST_ROWS: usize = 40;

pub struct State {
    pub query: TextEdit,
    pub resource_filter: Option<String>,
    pub resource_picker: SelectState,
    pub selected: Option<InstrumentId>,
    /// Lookback window in seconds (default 15 minutes).
    pub window_seconds: u32,
    pub window_picker: SelectState,
    pub counter_mode: CounterMode,
    pub histogram_mode: HistogramMode,
    pub split_by: SplitBy,
    pub split_picker: SelectState,
    pub attr_filters: BTreeMap<String, String>,
    pub attr_pickers: HashMap<String, SelectState>,
    pub paused: bool,
    pub chart_hover: Option<usize>,
    /// Shows every row of the values table.
    pub all_rows: bool,
    pub groups: Vec<ResourceGroup>,
    pub facets: Vec<AttributeFacet>,
    pub plot: MetricPlot,
    resources: Vec<String>,
    list_key: Option<ListSyncKey>,
    plot_key: Option<PlotSyncKey>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            query: TextEdit::new(""),
            resource_filter: None,
            resource_picker: SelectState::default(),
            selected: None,
            window_seconds: 900,
            window_picker: SelectState::default(),
            counter_mode: CounterMode::Rate,
            histogram_mode: HistogramMode::Percentiles,
            split_by: SplitBy::Combined,
            split_picker: SelectState::default(),
            attr_filters: BTreeMap::new(),
            attr_pickers: HashMap::new(),
            paused: false,
            chart_hover: None,
            all_rows: false,
            groups: Vec::new(),
            facets: Vec::new(),
            plot: MetricPlot::default(),
            resources: Vec::new(),
            list_key: None,
            plot_key: None,
        }
    }
}

/// Opens Metrics filtered to `name` (accepting full resource name or display name).
pub fn show_for_resource(app: &mut App, name: &str) {
    let display = resolve_telemetry_resource(app, name);
    let first = app.aspire.instruments.iter().find(|i| i.id.resource == display).map(|i| i.id.clone());
    let page = &mut app.pages.metrics;
    page.resource_filter = Some(display);
    if page.selected.as_ref().is_none_or(|id| page.resource_filter.as_ref() != Some(&id.resource)) {
        select_instrument_state(page, first);
    }
    page.list_key = None;
    page.plot_key = None;
    app.navigate(Route::Metrics);
}

fn select_instrument_state(page: &mut State, id: Option<InstrumentId>) {
    if page.selected != id {
        page.selected = id;
        // There is nothing to hold still for another instrument.
        page.paused = false;
        page.attr_filters.clear();
        page.attr_pickers.clear();
        page.split_by = SplitBy::Combined;
        page.chart_hover = None;
        page.all_rows = false;
        page.plot_key = None;
    }
}

pub fn watches(app: &App, want: &mut Watches) {
    let page = &app.pages.metrics;
    if !page.paused
        && let Some(id) = &page.selected
    {
        want.metric = Some((id.clone(), page.window_seconds));
    }
}

pub fn sync(app: &mut App) {
    let instruments = &app.aspire.instruments;

    // 1. Recompute grouped instrument list only when instruments or filters change.
    let list_key = ListSyncKey {
        host: app.aspire.selected.clone(),
        len: instruments.len(),
        first: instruments.first().map(|i| i.id.clone()),
        last: instruments.last().map(|i| i.id.clone()),
        resource_filter: app.pages.metrics.resource_filter.clone(),
        query: app.pages.metrics.query.text.clone(),
    };
    if app.pages.metrics.list_key.as_ref() != Some(&list_key) {
        let mut res_set = BTreeSet::new();
        for inst in instruments {
            if !inst.id.resource.is_empty() {
                res_set.insert(inst.id.resource.clone());
            }
        }
        let mut resources: Vec<String> = res_set.into_iter().collect();
        resources.sort_by(|a, b| natural_cmp(a, b));

        let page = &mut app.pages.metrics;
        page.resources = resources;
        page.groups = group_instruments(instruments, page.resource_filter.as_deref(), &page.query.text);

        // Auto-select the instrument already loaded in `aspire.metric` if visible, else the first visible one.
        let valid = page.selected.as_ref().is_some_and(|id| instruments.iter().any(|i| &i.id == id));
        if !valid {
            let loaded = app.aspire.metric.as_ref().map(|m| &m.id).filter(|id| {
                page.groups
                    .iter()
                    .flat_map(|g| &g.meters)
                    .flat_map(|m| &m.instruments)
                    .any(|&idx| instruments.get(idx).is_some_and(|i| &i.id == *id))
            });
            let first = loaded.cloned().or_else(|| {
                page.groups
                    .first()
                    .and_then(|g| g.meters.first())
                    .and_then(|m| m.instruments.first())
                    .and_then(|&idx| instruments.get(idx))
                    .map(|i| i.id.clone())
            });
            select_instrument_state(page, first);
        }
        page.list_key = Some(list_key);
    }

    // 2. Recompute chart & table plot only when metric data or chart controls change. A pause stops the data, not the controls.
    let selected = app.pages.metrics.selected.clone();
    let active_metric: Option<&MetricData> = app.aspire.metric.as_ref().filter(|m| selected.as_ref() == Some(&m.id));
    let (metric_id, series_len, point_count, last_end) = active_metric.map_or((None, 0, 0, None), |m| {
        let pts: usize = m.series.iter().map(|s| s.points.len()).sum();
        let last = m.series.iter().filter_map(|s| s.points.last().map(|p| p.end.as_nanosecond())).max();
        (Some(m.id.clone()), m.series.len(), pts, last)
    });

    let plot_key = PlotSyncKey {
        instrument: selected.clone(),
        metric_id,
        series_len,
        point_count,
        last_end,
        attr_filters: app.pages.metrics.attr_filters.clone(),
        split_by: app.pages.metrics.split_by.clone(),
        counter_mode: app.pages.metrics.counter_mode,
        histogram_mode: app.pages.metrics.histogram_mode,
        window_seconds: app.pages.metrics.window_seconds,
    };
    if app.pages.metrics.plot_key.as_ref() == Some(&plot_key) {
        return;
    }

    let inst = selected.as_ref().and_then(|id| instruments.iter().find(|i| &i.id == id));
    let page = &mut app.pages.metrics;
    if let (Some(inst), Some(metric_data)) = (inst, active_metric) {
        page.facets = extract_facets(metric_data);
        // Drop stale attribute filters that no longer exist on this instrument.
        page.attr_filters.retain(|k, v| page.facets.iter().any(|f| &f.key == k && f.values.contains(v)));
        if let SplitBy::Attribute(key) = &page.split_by
            && !page.facets.iter().any(|f| &f.key == key)
        {
            page.split_by = SplitBy::Combined;
        }
        let view = PlotView {
            window_seconds: page.window_seconds,
            split_by: &page.split_by,
            counter_mode: page.counter_mode,
            histogram_mode: page.histogram_mode,
        };
        page.plot = build_metric_plot(inst, metric_data, &page.attr_filters, &view);
        if page.chart_hover.is_some_and(|i| i >= page.plot.labels.len()) {
            page.chart_hover = None;
        }
    } else {
        page.facets.clear();
        page.plot = MetricPlot::default();
        page.chart_hover = None;
    }
    page.plot_key = Some(plot_key);
}

// View

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let page = &app.pages.metrics;
    let total = app.aspire.instruments.len();

    let subtitle = if page.paused {
        format!("{} · paused", format::count(total, "instrument"))
    } else if total > 0 {
        format::count(total, "instrument")
    } else {
        String::new()
    };

    let gate = widgets::telemetry_gate(app, k);
    let gated = gate.is_some();
    let body = gate.unwrap_or_else(|| {
        if total == 0 {
            if !app.aspire.loaded {
                widgets::loading(k, "Loading metrics…")
            } else {
                widgets::empty(
                    k,
                    &icons::METRICS,
                    "No metrics yet",
                    "OpenTelemetry instruments reported by your running services appear here.",
                    None,
                )
            }
        } else {
            split_body(app, ui)
        }
    });

    let mut pv = PageView::new(Route::Metrics.title(), body);
    if !subtitle.is_empty() {
        pv = pv.subtitle(subtitle);
    }

    if !gated && total > 0 {
        let pause_btn = if page.paused {
            Button::new("Resume")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Regular)
                .leading_with(|c| icon(&icons::PLAY, 14.0).color(c))
                .on_press(|s: &mut App| {
                    s.pages.metrics.paused = false;
                    s.pages.metrics.plot_key = None;
                    s.changed();
                })
                .build(k)
                .key("metrics-resume")
        } else {
            Button::new("Pause")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Regular)
                .leading_with(|c| icon(&icons::PAUSE, 14.0).color(c))
                .on_press(|s: &mut App| {
                    s.pages.metrics.paused = true;
                    s.changed();
                })
                .build(k)
                .key("metrics-pause")
        };
        pv = pv.action(pause_btn);
    }

    pv
}

fn split_body(app: &App, ui: &mut Ui) -> El {
    let room = ui.room(app, false);
    let sidebar_w = if room < 700.0 { 190.0 } else { 248.0 };

    row()
        .key("metrics-split")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(instrument_browser(app, ui, sidebar_w))
        .child(metric_detail(app, ui).grow(1.0).min_w(0.0).min_h(0.0).h_full())
}

fn instrument_browser(app: &App, ui: &mut Ui, width: f32) -> El {
    let k = ui.k;
    let page = &app.pages.metrics;

    let mut search = TextInput::new(&page.query)
        .label("Filter instruments")
        .placeholder("Search instruments…")
        .leading_icon(&icons::SEARCH)
        .width(None)
        .on_edit(|s: &mut App| &mut s.pages.metrics.query)
        .on_change(|s: &mut App, _| s.changed())
        .on_key(|s: &mut App, ev, _| {
            if ev.key == Key::Escape && !s.pages.metrics.query.text.is_empty() {
                s.pages.metrics.query.replace_text_recorded("");
                s.changed();
                return true;
            }
            false
        });
    if !page.query.text.is_empty() {
        search = search.clear_button();
    }

    let mut res_opts = Vec::with_capacity(page.resources.len() + 1);
    res_opts.push(SelectOption::new(ALL_RESOURCES, "All resources"));
    for r in &page.resources {
        res_opts.push(SelectOption::new(r.clone(), r.clone()));
    }
    let res_select = Select::options("metrics-resource", res_opts)
        .label("Resource")
        .appearance(SelectAppearance::Field)
        .control_size(ControlSize::Regular)
        .fill()
        .current(Some(page.resource_filter.as_deref().unwrap_or(ALL_RESOURCES)))
        .open_state(&page.resource_picker, |s: &mut App| &mut s.pages.metrics.resource_picker)
        .on_choose(|s: &mut App, id, _| {
            s.pages.metrics.resource_filter = if id.is_empty() { None } else { Some(id.to_owned()) };
            s.changed();
        })
        .build(k, &mut ui.layer);

    let header = col()
        .w_full()
        .padding(10.0)
        .gap(6.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
        .child(search.build(k).key("metrics-search"))
        .child(res_select);

    let list =
        if page.groups.is_empty() {
            col().w_full().padding(16.0).gap(6.0).items_center().child(widgets::muted(k, "No matching instruments")).child(
                Button::new("Clear search")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut App| {
                        s.pages.metrics.query.replace_text_recorded("");
                        s.pages.metrics.resource_filter = None;
                        s.changed();
                    })
                    .build(k),
            )
        } else {
            let mut groups_col = col().w_full().padding(8.0).gap(12.0);
            for rg in &page.groups {
                let mut rg_col =
                    col().key(format!("rg-{}", rg.resource)).w_full().gap(6.0).child(
                        row().w_full().px(6.0).gap(6.0).center_y().child(widgets::swatch(k, &rg.resource)).child(
                            text(rg.resource.clone()).font(k.ty.text_small_medium).color(k.c.text_base).truncate().grow(1.0).min_w(0.0),
                        ),
                    );
                for mg in &rg.meters {
                    let mut mg_col = col()
                        .key(format!("mg-{}-{}", rg.resource, mg.meter))
                        .w_full()
                        .gap(2.0)
                        .child(text(mg.meter.clone()).font(k.ty.small).color(k.c.text_muted).truncate().px(6.0));
                    for &idx in &mg.instruments {
                        let Some(inst) = app.aspire.instruments.get(idx) else { continue };
                        let selected = page.selected.as_ref() == Some(&inst.id);
                        let id = inst.id.clone();
                        let row_el = row()
                            .key(format!("inst-{}-{}-{}", inst.id.resource, inst.id.meter, inst.id.name))
                            .w_full()
                            .min_h(28.0)
                            .px(8.0)
                            .py(4.0)
                            .gap(6.0)
                            .center_y()
                            .radius(k.radius.sm)
                            .fill(if selected { k.c.layer_02 } else { rune::Color::TRANSPARENT })
                            .hover_fill(if selected { k.c.layer_02 } else { k.c.hover })
                            .role("button")
                            .label(format!("{} ({})", inst.id.name, kind_label(inst.kind)))
                            .on_press(move |s: &mut App| {
                                select_instrument_state(&mut s.pages.metrics, Some(id.clone()));
                                s.changed();
                            })
                            .child(
                                text(inst.id.name.clone())
                                    .font(if selected { k.ty.text_small_medium } else { k.ty.text_small })
                                    .color(if selected { k.c.text_base } else { k.c.text_muted })
                                    .truncate()
                                    .grow(1.0)
                                    .min_w(0.0),
                            )
                            .child(text(kind_short(inst.kind)).font(k.ty.small).color(k.c.text_muted).single_line());
                        mg_col = mg_col.child(row_el);
                    }
                    rg_col = rg_col.child(mg_col);
                }
                groups_col = groups_col.child(rg_col);
            }
            groups_col
        };

    col()
        .key("metrics-browser")
        .w(width)
        .min_w(width)
        .h_full()
        .min_h(0.0)
        .border_sides([0.0, 1.0, 0.0, 0.0], k.c.border_weak)
        .child(header)
        .child(widgets::scroll(k, "metrics-list-scroll", list).grow(1.0).min_h(0.0))
}

fn metric_detail(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let page = &app.pages.metrics;

    let Some(selected_id) = &page.selected else {
        return widgets::empty(
            k,
            &icons::METRICS,
            "Choose an instrument",
            "Select an instrument on the left to inspect its chart and values.",
            None,
        );
    };
    let Some(inst) = app.aspire.instruments.iter().find(|i| &i.id == selected_id) else {
        return widgets::empty(k, &icons::METRICS, "Instrument unavailable", "This instrument is no longer reported.", None);
    };

    let mut content = col().w_full().padding(16.0).gap(14.0);

    // 1. Header: title, description, badges.
    let mut header = col().w_full().gap(6.0).child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .child(text(inst.id.name.clone()).font(k.ty.body_medium).color(k.c.text_base).selectable(true))
            .child(widgets::badge(k, kind_label(inst.kind)))
            .child(widgets::badge(k, human_unit_name(&inst.unit))),
    );
    if !inst.description.is_empty() {
        header = header.child(text(inst.description.clone()).font(k.ty.text_small).color(k.c.text_muted).wrap());
    }
    header = header.child(
        row()
            .gap(6.0)
            .center_y()
            .child(widgets::swatch(k, &inst.id.resource))
            .child(text(inst.id.resource.clone()).font(k.ty.small_medium).color(k.c.text_base))
            .child(text("·").font(k.ty.small).color(k.c.text_muted))
            .child(text(inst.id.meter.clone()).font(k.ty.small).color(k.c.text_muted).truncate()),
    );
    content = content.child(header);

    // 2. Controls strip: time window, kind mode, attribute split, attribute filters.
    content = content.child(controls_strip(app, inst, ui));

    // 3. Chart & table body (loading, empty, or populated).
    let metric_loaded = app.aspire.metric.as_ref().is_some_and(|m| m.id == inst.id);
    if !metric_loaded && page.plot.series.is_empty() {
        content = content.child(widgets::card(k).w_full().h(260.0).center().child(widgets::busy(k, "Loading metric samples…")));
    } else if page.plot.series.is_empty() || page.plot.labels.is_empty() {
        let clear = (!page.attr_filters.is_empty()).then(|| {
            widgets::secondary(k, "Clear attribute filters", &icons::CLOSE, |s: &mut App| {
                s.pages.metrics.attr_filters.clear();
                s.changed();
            })
        });
        let detail = if page.attr_filters.is_empty() {
            "No points were reported in this time window yet."
        } else {
            "No series match the selected attribute filters."
        };
        content = content.child(widgets::card(k).w_full().min_h(220.0).child(widgets::empty(
            k,
            &icons::METRICS,
            "No data in window",
            detail,
            clear,
        )));
    } else {
        content = content.child(chart_card(app, inst, ui));
        content = content.child(values_table_card(app, k));
    }

    widgets::scroll(k, "metrics-detail-scroll", content)
}

fn controls_strip(app: &App, inst: &Instrument, ui: &mut Ui) -> El {
    let k = ui.k;
    let page = &app.pages.metrics;

    // Window picker (1m, 5m, 15m, 30m, 1h, 3h, 6h, 12h).
    let win_opts: Vec<SelectOption> = WINDOWS.iter().map(|&(id, label, _)| SelectOption::new(id, label)).collect();
    let current_win = page.window_seconds.to_string();
    let win_select = Select::options("metrics-window", win_opts)
        .label("Time window")
        .appearance(SelectAppearance::Field)
        .control_size(ControlSize::Regular)
        .width(108.0)
        .current(Some(current_win.as_str()))
        .open_state(&page.window_picker, |s: &mut App| &mut s.pages.metrics.window_picker)
        .on_choose(|s: &mut App, id, _| {
            if let Ok(secs) = id.parse::<u32>() {
                s.pages.metrics.window_seconds = secs;
                s.pages.metrics.paused = false;
                s.pages.metrics.chart_hover = None;
                s.changed();
            }
        })
        .build(k, &mut ui.layer);

    let mut strip = row().w_full().gap(8.0).center_y().flex_wrap().child(win_select);

    // Kind-specific mode toggle.
    match inst.kind {
        InstrumentKind::Counter => {
            let idx = usize::from(page.counter_mode == CounterMode::Total);
            strip = strip.child(
                SegmentedControl::new(&["Rate", "Total"], Some(idx))
                    .label("Counter display")
                    .on_pick(|s: &mut App, i, _| {
                        s.pages.metrics.counter_mode = if i == 0 { CounterMode::Rate } else { CounterMode::Total };
                        s.changed();
                    })
                    .build(k),
            );
        }
        InstrumentKind::Histogram => {
            let idx = usize::from(page.histogram_mode == HistogramMode::Count);
            strip = strip.child(
                SegmentedControl::new(&["Percentiles", "Count"], Some(idx))
                    .label("Histogram display")
                    .on_pick(|s: &mut App, i, _| {
                        s.pages.metrics.histogram_mode = if i == 0 { HistogramMode::Percentiles } else { HistogramMode::Count };
                        s.changed();
                    })
                    .build(k),
            );
        }
        InstrumentKind::Gauge | InstrumentKind::UpDownCounter => {}
    }

    // Split by attribute selector (only when the metric actually has dimensions).
    if !page.facets.is_empty() {
        let mut split_opts = vec![SelectOption::new(SPLIT_ALL, "All attributes"), SelectOption::new(SPLIT_COMBINED, "Combined")];
        for f in &page.facets {
            split_opts.push(SelectOption::new(f.key.clone(), format!("Split by {}", f.key)));
        }
        let current_split = match &page.split_by {
            SplitBy::All => SPLIT_ALL,
            SplitBy::Combined => SPLIT_COMBINED,
            SplitBy::Attribute(key) => key.as_str(),
        };
        let split_select = Select::options("metrics-split-by", split_opts)
            .label("Split series")
            .appearance(SelectAppearance::Field)
            .control_size(ControlSize::Regular)
            .width(154.0)
            .current(Some(current_split))
            .open_state(&page.split_picker, |s: &mut App| &mut s.pages.metrics.split_picker)
            .on_choose(|s: &mut App, id, _| {
                s.pages.metrics.split_by = match id {
                    SPLIT_ALL => SplitBy::All,
                    SPLIT_COMBINED => SplitBy::Combined,
                    other => SplitBy::Attribute(other.to_owned()),
                };
                s.changed();
            })
            .build(k, &mut ui.layer);
        strip = strip.child(split_select);
    }

    // Attribute filter pickers (for each facet with > 1 value, or already filtered).
    let filterable: Vec<&AttributeFacet> =
        page.facets.iter().filter(|f| f.values.len() > 1 || page.attr_filters.contains_key(&f.key)).collect();
    for facet in filterable {
        let key = facet.key.clone();
        let mut opts = Vec::with_capacity(facet.values.len() + 1);
        opts.push(SelectOption::new(ALL_RESOURCES, format!("{}: All", facet.key)));
        for v in &facet.values {
            opts.push(SelectOption::new(v.clone(), format!("{}: {v}", facet.key)));
        }
        let current = page.attr_filters.get(&facet.key).map_or(ALL_RESOURCES, String::as_str);
        let picker_state = page.attr_pickers.get(&facet.key).cloned().unwrap_or_default();
        let key_open = key.clone();
        let key_choose = key.clone();
        let filter_select = Select::options(format!("metrics-facet-{key}"), opts)
            .label(format!("Filter by {key}"))
            .appearance(SelectAppearance::Field)
            .control_size(ControlSize::Regular)
            .width(156.0)
            .current(Some(current))
            .open_state(&picker_state, move |s: &mut App| s.pages.metrics.attr_pickers.entry(key_open.clone()).or_default())
            .on_choose(move |s: &mut App, val, _| {
                if val.is_empty() {
                    s.pages.metrics.attr_filters.remove(&key_choose);
                } else {
                    s.pages.metrics.attr_filters.insert(key_choose.clone(), val.to_owned());
                }
                s.changed();
            })
            .build(k, &mut ui.layer);
        strip = strip.child(filter_select);
    }

    if !page.attr_filters.is_empty() {
        strip = strip.child(
            Button::new("Clear filters")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut App| {
                    s.pages.metrics.attr_filters.clear();
                    s.changed();
                })
                .build(k),
        );
    }

    strip
}

fn chart_card(app: &App, inst: &Instrument, ui: &Ui) -> El {
    let k = ui.k;
    let page = &app.pages.metrics;
    let plot = &page.plot;
    let unit = inst.unit.clone();
    let is_rate = plot.is_rate;
    let is_count = plot.is_count;
    let palette = theme::tokens(k).series;
    let chart_h = if ui.room(app, false) < 700.0 { 180.0 } else { 220.0 };

    let fmt_val = |v: f64| {
        if is_count {
            format_compact_number(v)
        } else if is_rate {
            format_rate_value(v, &unit)
        } else {
            format_unit_value(v, &unit)
        }
    };

    // Summary stat tiles at top of chart card.
    let summary = if plot.series.len() == 1 {
        let s = &plot.series[0];
        let stat = |label: &str, val: Option<f64>| {
            col()
                .gap(2.0)
                .child(text(label.to_owned()).font(k.ty.small).color(k.c.text_muted))
                .child(text(val.map_or_else(|| "—".to_owned(), &fmt_val)).font(k.ty.mono).color(k.c.text_base))
        };
        row()
            .w_full()
            .gap(20.0)
            .flex_wrap()
            .child(stat("Latest", s.latest))
            .child(stat("Min", s.min))
            .child(stat("Average", s.avg))
            .child(stat("Max", s.max))
    } else {
        let mut strip = row().w_full().gap(16.0).flex_wrap();
        for (i, s) in plot.series.iter().enumerate() {
            let color = palette[i % palette.len()];
            strip = strip.child(
                col()
                    .gap(2.0)
                    .child(
                        row()
                            .gap(6.0)
                            .center_y()
                            .child(el().size(7.0, 7.0).radius(2.0).fill(color).a11y_hidden())
                            .child(text(format!("Latest {}", s.name)).font(k.ty.small).color(k.c.text_muted)),
                    )
                    .child(text(s.latest.map_or_else(|| "—".to_owned(), &fmt_val)).font(k.ty.mono).color(k.c.text_base)),
            );
        }
        strip
    };

    let unit_axis = unit.clone();
    let mut chart = LineChart::new("metric-line-chart")
        .label(inst.id.name.clone())
        .labels(plot.labels.clone())
        .height(chart_h)
        .max_x_labels(if ui.room(app, false) < 700.0 { 4 } else { 6 })
        .hovered(page.chart_hover)
        .on_hover(|s: &mut App, idx| s.pages.metrics.chart_hover = idx)
        .format(move |v| {
            let fv = f64::from(v);
            if is_count {
                format_compact_number(fv)
            } else if is_rate {
                format_rate_axis(fv, &unit_axis)
            } else {
                format_unit_axis(fv, &unit_axis)
            }
        });

    for (i, s) in plot.series.iter().enumerate() {
        chart = chart.series_colored(s.name.clone(), s.values.clone(), palette[i % palette.len()]);
    }

    widgets::card(k).key("metric-chart-card").w_full().padding(14.0).gap(12.0).child(summary).child(chart.build(k))
}

fn values_table_card(app: &App, k: &Kit) -> El {
    let plot = &app.pages.metrics.plot;
    if plot.rows.is_empty() {
        return el();
    }
    let has_series = plot.headers.contains(&"Series");

    // Header row.
    let mut head = row().w_full().h(30.0).px(12.0).gap(12.0).center_y().border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak);
    for (ci, &h) in plot.headers.iter().enumerate() {
        let is_time = ci == 0;
        let is_series = has_series && ci == 1;
        let lbl = text(h.to_owned()).font(k.ty.small_medium).color(k.c.text_muted);
        let cell = if is_time {
            row().w(84.0).child(lbl)
        } else if is_series {
            row().grow(1.4).min_w(80.0).child(lbl)
        } else {
            row().grow(1.0).min_w(64.0).justify_end().child(lbl)
        };
        head = head.child(cell);
    }

    let mut body = col().w_full();
    let shown = if app.pages.metrics.all_rows { plot.rows.len() } else { plot.rows.len().min(FIRST_ROWS) };
    for (ri, r) in plot.rows.iter().take(shown).enumerate() {
        let mut line = row()
            .key(format!("mrow-{ri}"))
            .w_full()
            .h(28.0)
            .px(12.0)
            .gap(12.0)
            .center_y()
            .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak.alpha(0.5))
            .child(row().w(84.0).child(text(r.time.clone()).font(k.ty.mono).color(k.c.text_muted)));
        if has_series {
            line =
                line.child(row().grow(1.4).min_w(80.0).child(text(r.series.clone()).font(k.ty.text_small).color(k.c.text_base).truncate()));
        }
        for val in &r.cells {
            line = line.child(row().grow(1.0).min_w(64.0).justify_end().child(text(val.clone()).font(k.ty.mono).color(k.c.text_base)));
        }
        body = body.child(line);
    }

    if plot.rows.len() > FIRST_ROWS {
        let all = app.pages.metrics.all_rows;
        let label = if all { "Show fewer rows".to_owned() } else { format!("Show all {} rows", format::thousands(plot.rows.len())) };
        body = body.child(
            row().w_full().padding(6.0).justify_center().child(
                Button::new(label)
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut App| s.pages.metrics.all_rows = !s.pages.metrics.all_rows)
                    .build(k)
                    .key("metric-rows-toggle"),
            ),
        );
    }

    col()
        .key("metric-values-section")
        .w_full()
        .gap(8.0)
        .child(row().w_full().center_y().child(widgets::heading(k, "Values")).child(el().grow(1.0)).child(widgets::muted(
            k,
            if shown < plot.rows.len() {
                format!("{shown} of {} rows", format::thousands(plot.rows.len()))
            } else {
                format::count(shown, "row")
            },
        )))
        .child(widgets::card(k).w_full().child(head).child(body))
}

#[cfg(test)]
mod tests {
    use innovate_core::Event;

    use super::*;
    use crate::backend::Backend;
    use crate::demo;

    #[test]
    fn show_for_resource_filters_and_selects_instrument() {
        let mut app = demo::app(Backend::Null);
        show_for_resource(&mut app, "ordering-worker-pdkcevwr");
        assert_eq!(app.route, Route::Metrics);
        assert_eq!(app.pages.metrics.resource_filter.as_deref(), Some("ordering-worker"));
        assert_eq!(app.pages.metrics.selected.as_ref().map(|id| id.name.as_str()), Some("shop.orders.confirmed"));
    }

    #[test]
    fn watches_tracks_selected_instrument_and_window_unless_paused() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Metrics);
        let selected = app.pages.metrics.selected.clone().expect("auto selected");
        let mut want = Watches::default();
        watches(&app, &mut want);
        assert_eq!(want.metric, Some((selected.clone(), 900)));

        app.pages.metrics.window_seconds = 3600;
        let mut want = Watches::default();
        watches(&app, &mut want);
        assert_eq!(want.metric, Some((selected, 3600)));

        app.pages.metrics.paused = true;
        let mut want = Watches::default();
        watches(&app, &mut want);
        assert_eq!(want.metric, None);
    }

    #[test]
    fn metric_event_builds_plot_and_table_rows() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Metrics);
        let selected = app.pages.metrics.selected.clone().expect("auto selected");
        let inst = app.aspire.instruments.iter().find(|i| i.id == selected).expect("inst").clone();
        app.apply(Event::Metric { path: demo::SHOP.into(), data: demo::metric(&inst, 300) });
        assert!(!app.pages.metrics.plot.series.is_empty());
        assert!(!app.pages.metrics.plot.rows.is_empty());
    }

    #[test]
    fn chart_controls_work_while_paused() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Metrics);
        let counter = app.aspire.instruments.iter().find(|i| i.kind == InstrumentKind::Counter).expect("a counter").clone();
        select_instrument_state(&mut app.pages.metrics, Some(counter.id.clone()));
        app.apply(Event::Metric { path: demo::SHOP.into(), data: demo::metric(&counter, 300) });
        assert!(app.pages.metrics.plot.is_rate);

        app.pages.metrics.paused = true;
        app.pages.metrics.counter_mode = CounterMode::Total;
        app.changed();
        assert!(!app.pages.metrics.plot.is_rate && !app.pages.metrics.plot.rows.is_empty());
    }
}
