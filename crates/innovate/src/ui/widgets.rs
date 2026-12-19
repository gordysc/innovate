//! Pieces shared by every page. Reach for these before building something new.

use innovate_core::docker::EngineStatus;
use innovate_core::{DockerCommand, telemetry};
use rune::{Color, El, Icon, Shape, TextEdit, Tx, canvas_with, col, el, icon, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, DescriptionList, IconButton, IconButtonVariant, Kit, ScrollBar, Spinner,
    TextInput,
};

use crate::app::{App, Route};
use crate::icons;
use crate::theme::{self, Tone};

// Status

pub fn dot(k: &Kit, tone: Tone) -> El {
    el().size(7.0, 7.0).radius(3.5).fill(tone.colour(k)).a11y_hidden()
}

/// A coloured dot and its meaning in words: colour is never the only signal.
pub fn status(k: &Kit, tone: Tone, label: impl Into<String>) -> El {
    let ink = if tone == Tone::Idle { k.c.text_muted } else { k.c.text_base };
    row().gap(7.0).center_y().min_w(0.0).child(dot(k, tone)).child(text(label.into()).font(k.ty.text_small).color(ink).truncate())
}

/// A row's status while an operation runs on it.
pub fn busy(k: &Kit, label: impl Into<String>) -> El {
    row().gap(6.0).center_y().min_w(0.0).child(spinner(k)).child(text(label.into()).font(k.ty.text_small).color(k.c.text_muted).truncate())
}

pub fn spinner(k: &Kit) -> El {
    Spinner::new().size(12.0).build(k)
}

pub fn severity(k: &Kit, severity: telemetry::Severity) -> El {
    status(k, severity.into(), severity.label())
}

pub fn count_pill(k: &Kit, n: usize, tone: Tone) -> El {
    let state = if tone == Tone::Bad { k.c.danger } else { k.c.info };
    row()
        .h(16.0)
        .min_w(16.0)
        .px(5.0)
        .center()
        .radius(8.0)
        .fill(state.bg)
        .child(text(innovate_core::format::thousands(n)).font(k.ty.small_medium).color(state.fg))
}

/// Says an object belongs to Aspire.
pub fn aspire_badge(k: &Kit) -> El {
    let hue = theme::tokens(k).aspire;
    Badge::new("Aspire").colors(hue.alpha(0.14), hue, None).build(k)
}

pub fn badge(k: &Kit, label: impl Into<String>) -> El {
    Badge::new(label).variant(BadgeVariant::Neutral).build(k)
}

/// A small square in a service's colour, for lists and legends that name services.
pub fn swatch(k: &Kit, name: &str) -> El {
    el().size(8.0, 8.0).radius(2.0).fill(theme::series_colour(k, name)).a11y_hidden()
}

// Text

pub fn muted(k: &Kit, t: impl Into<String>) -> El {
    text(t.into()).font(k.ty.text_small).color(k.c.text_muted)
}

pub fn heading(k: &Kit, t: impl Into<String>) -> El {
    text(t.into()).font(k.ty.text_small_medium).color(k.c.text_muted).role("heading")
}

/// Selectable monospaced text on its own surface, for IDs, commands and JSON.
pub fn code_block(k: &Kit, t: impl Into<String>) -> El {
    col()
        .w_full()
        .padding(10.0)
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .child(text(t.into()).font(k.ty.mono).color(k.c.text_base).selectable(true).wrap_anywhere())
}

// Buttons

/// The one prominent action on a page.
pub fn primary<M>(k: &Kit, label: &str, glyph: &'static Icon, act: impl rune::IntoPressHandler<M>) -> El {
    Button::new(label)
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Regular)
        .leading_with(move |c| icon(glyph, 14.0).color(c))
        .on_press(act)
        .build(k)
}

pub fn secondary<M>(k: &Kit, label: &str, glyph: &'static Icon, act: impl rune::IntoPressHandler<M>) -> El {
    Button::new(label)
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Regular)
        .leading_with(move |c| icon(glyph, 14.0).color(c))
        .on_press(act)
        .build(k)
}

/// An icon with a tooltip that doubles as its accessible name.
pub fn icon_button<M>(k: &Kit, glyph: &'static Icon, help: &str, act: impl rune::IntoPressHandler<M>) -> El {
    IconButton::new(glyph).variant(IconButtonVariant::GhostMuted).label(help).help(help).on_press(act).build(k)
}

// Layout

/// `body`, scrolling vertically with the kit's scroll bar, filling its parent.
pub fn scroll(k: &Kit, key: &str, body: El) -> El {
    // Centred, for a body that stops growing before a wide window does.
    ScrollBar::scroll_bar(
        col().key(key).w_full().h_full().min_h(0.0).items_center().scroll(rune::ScrollSpec { stick_bottom: false }).child(body),
        k,
    )
}

pub fn card(k: &Kit) -> El {
    col().radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_weak)
}

/// A titled block inside an inspector or settings page.
pub fn section(k: &Kit, title: &str, body: El) -> El {
    col().key(title).w_full().gap(8.0).child(heading(k, title)).child(body)
}

/// Label and value pairs, with the values selectable.
pub fn facts(k: &Kit, items: impl IntoIterator<Item = (&'static str, String)>) -> El {
    items
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .fold(DescriptionList::new().label_width(116.0).row_gap(7.0), |list, (label, value)| {
            // Paths and commands have words longer than the inspector is wide.
            list.item_el(label, text(value).font(k.ty.text_small).color(k.c.text_base).wrap_anywhere().selectable(true).w_full().min_w(0.0))
        })
        .build(k)
}

/// The frame every inspector shares: what's selected, what can be done to it, then its details.
pub struct Inspector {
    pub title: String,
    pub subtitle: String,
    pub status: El,
    pub actions: Vec<El>,
    /// Usually a `SegmentedControl` as tabs.
    pub tabs: Option<El>,
    /// Fills the rest, and scrolls itself.
    pub body: El,
}

impl Inspector {
    pub fn build(self, k: &Kit, on_close: impl Fn(&mut App, &mut Tx) + 'static) -> El {
        let head = row()
            .w_full()
            .gap(8.0)
            .items_start()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(3.0)
                    .child(text(self.title).key("inspector-title").font(k.ty.body_medium).color(k.c.text_base).truncate().selectable(true))
                    .child(text(self.subtitle).font(k.ty.text_small).color(k.c.text_muted).truncate().selectable(true)),
            )
            .child(icon_button(k, &icons::CLOSE, "Close details", on_close).key("inspector-close"));
        let bar = self.actions.into_iter().fold(row().w_full().gap(4.0).center_y().child(self.status).child(el().grow(1.0)), El::child);
        let mut top = col().w_full().px(14.0).pt(14.0).pb(10.0).gap(10.0).child(head).child(bar);
        if let Some(tabs) = self.tabs {
            top = top.child(tabs);
        }
        col()
            .key("inspector")
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(top.border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak))
            .child(self.body.grow(1.0).min_h(0.0).w_full())
    }
}

/// Scrolling, padded sections for an inspector tab.
pub fn inspector_body(k: &Kit, key: &str, sections: impl IntoIterator<Item = El>) -> El {
    let body = sections.into_iter().fold(col().w_full().padding(14.0).gap(20.0), El::child);
    scroll(k, key, body)
}

// Fields

/// The filter field above a list. Escape clears it.
pub fn search(
    k: &Kit,
    edit: &TextEdit,
    placeholder: &str,
    access: impl for<'a> Fn(&'a mut App) -> &'a mut TextEdit + Copy + 'static,
) -> El {
    let field = TextInput::new(edit);
    // The kit draws the button whether or not there's anything to clear.
    let field = if edit.text.is_empty() { field } else { field.clear_button() };
    field
        .label(placeholder)
        .placeholder(placeholder)
        .leading_icon(&icons::SEARCH)
        .width(Some(260.0))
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

// Empty and unavailable states

pub fn empty(k: &Kit, glyph: &'static Icon, title: &str, detail: &str, action: Option<El>) -> El {
    let mut body = col()
        .max_w(380.0)
        .gap(6.0)
        .items_center()
        .child(row().size(44.0, 44.0).mb(6.0).radius(12.0).center().fill(k.c.layer_02).child(icon(glyph, 20.0).color(k.c.icon_muted)))
        .child(text(title.to_owned()).font(k.ty.body_medium).color(k.c.text_base))
        .child(text(detail.to_owned()).font(k.ty.ui).color(k.c.text_muted).wrap().align(rune::Align::Center));
    if let Some(action) = action {
        body = body.child(row().mt(10.0).gap(8.0).child(action));
    }
    col().key("empty").w_full().h_full().center().padding(24.0).child(body)
}

pub fn loading(k: &Kit, label: &str) -> El {
    col().key("loading").w_full().h_full().center().child(busy(k, label))
}

/// What a Docker page shows when there's no engine to ask, or no answer yet.
pub fn docker_gate(app: &App, k: &Kit) -> Option<El> {
    match &app.docker.engine {
        EngineStatus::Unavailable { error, hint } => {
            let retry = secondary(k, "Try again", &icons::RESTART, |s: &mut App| s.send(DockerCommand::Refresh));
            Some(empty(k, &icons::UNPLUG, "Can't reach Docker", &format!("{hint}\n\n{error}"), Some(retry)))
        }
        _ if !app.docker.loaded => Some(loading(k, "Connecting to Docker…")),
        EngineStatus::Connecting | EngineStatus::Connected(_) => None,
    }
}

/// What an Aspire page shows until an AppHost is chosen and running.
pub fn aspire_gate(app: &App, k: &Kit) -> Option<El> {
    use innovate_core::aspire::AppHostState as State;
    let go = || secondary(k, "Open AppHosts", &icons::PROJECTS, |s: &mut App| s.navigate(Route::Projects));
    let Some(path) = app.aspire.selected.clone() else {
        return Some(empty(
            k,
            &icons::PROJECTS,
            "No AppHost selected",
            "Open an Aspire AppHost to see its resources and telemetry.",
            Some(go()),
        ));
    };
    let name = crate::app::app_host_name(&path);
    let Some(host) = app.aspire.selected_host() else {
        return if app.aspire.loaded {
            Some(empty(k, &icons::PROJECTS, "AppHost not found", &path, Some(go())))
        } else {
            Some(loading(k, "Looking for AppHosts…"))
        };
    };
    match host.state {
        State::Running => None,
        // Resources show while it starts and stops; there's nothing to draw before the first.
        State::Starting | State::Stopping if !app.aspire.resources.is_empty() => None,
        State::Starting => Some(loading(k, &format!("Starting {name}…"))),
        State::Stopping => Some(loading(k, &format!("Stopping {name}…"))),
        State::Stopped | State::Failed => {
            let start = primary(k, "Start", &icons::PLAY, move |s: &mut App| s.start_app_host(&path));
            let failed = host.error.clone().unwrap_or_else(|| "Start it to see its resources and telemetry.".to_owned());
            let title = if host.state == State::Failed { format!("{name} failed to start") } else { format!("{name} isn't running") };
            Some(empty(k, &icons::PROJECTS, &title, &failed, Some(start)))
        }
    }
}

/// [`aspire_gate`], and a reason when the telemetry can't be read.
pub fn telemetry_gate(app: &App, k: &Kit) -> Option<El> {
    aspire_gate(app, k).or_else(|| {
        let reason = app.aspire.telemetry_error.as_ref()?;
        Some(empty(k, &icons::UNPLUG, "Telemetry isn't available", reason, None))
    })
}

// Charts

/// A filled line through `values`, scaled from zero to `max`, or to the largest when `max` is zero.
pub fn sparkline(values: &[f64], max: f64, colour: Color) -> El {
    let max = if max > 0.0 { max } else { values.iter().copied().fold(0.0, f64::max) }.max(f64::EPSILON);
    let fractions: Vec<f32> = values.iter().map(|v| (v / max).clamp(0.0, 1.0) as f32).collect();
    canvas_with(move |[w, h], _| {
        if fractions.len() < 2 {
            return Shape::new();
        }
        let step = w / (fractions.len() - 1) as f32;
        // Room for the stroke at the top and bottom edges.
        let line: Vec<[f32; 2]> = fractions.iter().enumerate().map(|(i, f)| [i as f32 * step, h - 1.0 - f * (h - 2.0)]).collect();
        let area: Vec<[f32; 2]> = [[0.0, h]].into_iter().chain(line.iter().copied()).chain([[w, h]]).collect();
        Shape::new().fill(area, colour.alpha(0.14)).stroke(line, 1.25, colour)
    })
    .a11y_hidden()
}

/// How full something is, as a thin bar.
pub fn meter(k: &Kit, fraction: f32, colour: Color) -> El {
    let fraction = if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 };
    row().w_full().h(4.0).radius(2.0).clip_rounded(2.0).fill(k.c.layer_03).child(el().h_full().w_frac(fraction).radius(2.0).fill(colour))
}
