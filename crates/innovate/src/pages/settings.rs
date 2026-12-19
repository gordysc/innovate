//! Preferences, Docker and .NET 11 / Aspire details, Aspire Doctor, shortcuts and About.

use innovate_core::aspire::{CheckStatus, DoctorCheck, REQUIRED_DOTNET_MAJOR, ToolStatus};
use innovate_core::docker::EngineStatus;
use innovate_core::settings::Appearance;
use innovate_core::{AspireCommand, DockerCommand, format};
use rune::{El, Tx, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, DescriptionList, Keybind, KeybindVariant, Kit, Link, LinkVariant, SegmentedControl, Switch,
};

use crate::app::{App, Route};
use crate::icons;
use crate::theme::Tone;
use crate::ui::widgets;
use crate::ui::{PageView, Ui};

const THIRD_PARTY_NOTICES: &str = include_str!("../../../../THIRD_PARTY_NOTICES.md");
const REPOSITORY_URL: &str = env!("CARGO_PKG_REPOSITORY");
const ISSUES_URL: &str = "https://github.com/gordysc/innovate/issues";
const ASPIRE_DOCS_URL: &str = "https://aspire.dev";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const LICENSE: &str = env!("CARGO_PKG_LICENSE");
const DESCRIPTION: &str = env!("CARGO_PKG_DESCRIPTION");

#[derive(Default)]
pub struct State {
    pub notices_open: bool,
}

pub fn sync(_app: &mut App) {}

/// Extracts the first backticked command from a doctor fix hint, if any.
pub fn extract_command(fix: &str) -> Option<&str> {
    let start = fix.find('`')? + 1;
    let end = fix[start..].find('`')? + start;
    let cmd = fix[start..end].trim();
    (!cmd.is_empty()).then_some(cmd)
}

/// Counts `(passed, warnings, failed)` across `aspire doctor` checks.
pub fn doctor_counts(checks: &[DoctorCheck]) -> (usize, usize, usize) {
    let mut pass = 0;
    let mut warn = 0;
    let mut fail = 0;
    for check in checks {
        match check.status {
            CheckStatus::Pass => pass += 1,
            CheckStatus::Warning => warn += 1,
            CheckStatus::Fail => fail += 1,
        }
    }
    (pass, warn, fail)
}

pub fn doctor_summary(checks: &[DoctorCheck]) -> String {
    if checks.is_empty() {
        return "No checks reported".to_owned();
    }
    let (pass, warn, fail) = doctor_counts(checks);
    let mut parts = Vec::new();
    if fail > 0 {
        parts.push(format!("{fail} failed"));
    }
    if warn > 0 {
        parts.push(format::count(warn, "warning"));
    }
    if pass > 0 {
        parts.push(format!("{pass} passed"));
    }
    parts.join(" · ")
}

// View

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let room = ui.room(app, false);
    let pad = if room < 720.0 { 16.0 } else { 24.0 };

    let content = col()
        .w_full()
        .max_w(760.0)
        .padding(pad)
        .gap(22.0)
        .child(preferences_section(app, k))
        .child(environment_section(app, k, room))
        .child(doctor_section(app, k))
        .child(shortcuts_section(k))
        .child(about_section(app, k));

    PageView::new(Route::Settings.title(), widgets::scroll(k, "settings-scroll", content)).subtitle(format!("Innovate {VERSION}"))
}

// Preferences

fn preferences_section(app: &App, k: &Kit) -> El {
    let s = &app.settings;
    let appearance = SegmentedControl::new(&["System", "Light", "Dark"], Some(s.appearance as usize))
        .label("Appearance")
        .on_pick(|app: &mut App, i, tx: &mut Tx| {
            let next = [Appearance::System, Appearance::Light, Appearance::Dark][i];
            app.set_appearance(next, tx);
        })
        .build(k)
        .key("pref-appearance");

    let rows = [
        setting_row(k, "Appearance", "Match your system theme, or stay in light or dark mode.", appearance),
        toggle_row(
            k,
            "pref-confirm",
            "Confirm destructive actions",
            "Ask before removing containers, images, volumes or networks.",
            s.confirm_destructive,
            |app: &mut App| app.update_settings(|s| s.confirm_destructive = !s.confirm_destructive),
        ),
        toggle_row(
            k,
            "pref-wrap",
            "Wrap log lines",
            "Wrap long lines in container and console logs instead of scrolling horizontally.",
            s.wrap_logs,
            |app: &mut App| app.update_settings(|s| s.wrap_logs = !s.wrap_logs),
        ),
        toggle_row(
            k,
            "pref-hidden",
            "Show hidden Aspire resources",
            "Include internal plumbing such as the dashboard and rebuilders.",
            s.show_hidden_resources,
            |app: &mut App| app.update_settings(|s| s.show_hidden_resources = !s.show_hidden_resources),
        ),
        toggle_row(
            k,
            "pref-parameters",
            "Show Aspire parameters",
            "Include parameters, secrets and connection strings among the resources. Ones that need a value always show.",
            s.show_parameters,
            |app: &mut App| app.update_settings(|s| s.show_parameters = !s.show_parameters),
        ),
        toggle_row(
            k,
            "pref-anon-volumes",
            "Show anonymous volumes",
            "Include unnamed volumes created automatically by Docker in the Volumes list.",
            s.show_anonymous_volumes,
            |app: &mut App| app.update_settings(|s| s.show_anonymous_volumes = !s.show_anonymous_volumes),
        ),
    ];

    widgets::section(k, "Preferences", divided_card(k, rows))
}

fn setting_row(k: &Kit, title: &str, detail: &str, control: El) -> El {
    row()
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(16.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(title).font(k.ty.text_small_medium).color(k.c.text_base))
                .child(text(detail).font(k.ty.small).color(k.c.text_muted).wrap()),
        )
        .child(control)
}

fn toggle_row(k: &Kit, key: &'static str, title: &str, detail: &str, checked: bool, on_toggle: impl Fn(&mut App) + 'static) -> El {
    let switch = Switch::new(checked).key(key).label(title).hide_label().on_toggle(on_toggle).build(k);
    setting_row(k, title, detail, switch)
}

// Environment: Docker & .NET / Aspire

fn environment_section(app: &App, k: &Kit, room: f32) -> El {
    let docker_card = docker_details_card(app, k);
    let aspire_card = aspire_details_card(app, k);

    let layout = if room >= 700.0 {
        row().w_full().gap(14.0).items_stretch().child(docker_card.grow(1.0).min_w(0.0)).child(aspire_card.grow(1.0).min_w(0.0))
    } else {
        col().w_full().gap(12.0).child(docker_card).child(aspire_card)
    };

    widgets::section(k, "Environment", layout)
}

fn docker_details_card(app: &App, k: &Kit) -> El {
    let refresh = widgets::icon_button(k, &icons::RESTART, "Refresh Docker details", |s: &mut App| s.send(DockerCommand::Refresh));
    let (tone, status_label) = match &app.docker.engine {
        EngineStatus::Connected(_) => (Tone::Good, "Connected"),
        EngineStatus::Connecting => (Tone::Busy, "Connecting"),
        EngineStatus::Unavailable { .. } => (Tone::Bad, "Unavailable"),
    };

    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(icon(&icons::CONTAINERS, 15.0).color(k.c.icon_muted))
        .child(text("Docker").font(k.ty.ui_medium).color(k.c.text_base).grow(1.0))
        .child(widgets::status(k, tone, status_label))
        .child(refresh);

    let body = match &app.docker.engine {
        EngineStatus::Connected(info) => compact_facts(
            k,
            [
                ("Engine", format!("{} (API {})", info.version, info.api_version)),
                ("Endpoint", info.endpoint.clone()),
                ("Host", format!("{} · {}", info.os, info.arch)),
                ("Kernel", info.kernel.clone()),
                ("Capacity", format!("{} CPUs · {}", info.cpus, format::bytes(info.memory))),
                ("Storage", format!("{} · {}", info.storage_driver, info.root_dir)),
            ],
        ),
        EngineStatus::Connecting => widgets::busy(k, "Connecting to Docker…"),
        EngineStatus::Unavailable { error, hint } => col()
            .w_full()
            .gap(6.0)
            .child(text(hint.clone()).font(k.ty.text_small).color(k.c.text_muted).wrap())
            .child(text(error.clone()).font(k.ty.mono).color(k.c.text_faint).wrap_anywhere()),
    };

    widgets::card(k).w_full().padding(16.0).gap(12.0).child(head).child(body)
}

fn aspire_details_card(app: &App, k: &Kit) -> El {
    let refresh = widgets::icon_button(k, &icons::RESTART, "Refresh .NET and Aspire details", |s: &mut App| {
        s.send(AspireCommand::Refresh);
    });
    let (tone, status_label) = match &app.aspire.tools {
        ToolStatus::Ready { .. } => (Tone::Good, "Ready"),
        ToolStatus::Checking => (Tone::Busy, "Checking"),
        ToolStatus::Missing { .. } => (Tone::Warn, "Not installed"),
    };

    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(icon(&icons::PROJECTS, 15.0).color(k.c.icon_muted))
        .child(text(".NET & Aspire").font(k.ty.ui_medium).color(k.c.text_base).grow(1.0))
        .child(widgets::status(k, tone, status_label))
        .child(refresh);

    let body = match &app.aspire.tools {
        ToolStatus::Ready { cli_version, sdk_version } => compact_facts(
            k,
            [
                ("Aspire CLI", cli_version.clone()),
                (".NET SDK", sdk_version.clone()),
                ("Target", format!(".NET {REQUIRED_DOTNET_MAJOR} or newer")),
                ("AppHosts", format::count(app.aspire.app_hosts.len(), "known project")),
            ],
        ),
        ToolStatus::Checking => widgets::busy(k, "Checking .NET 11 SDK and Aspire CLI…"),
        ToolStatus::Missing { missing, help } => col()
            .w_full()
            .gap(6.0)
            .child(text(format!("Missing {missing}")).font(k.ty.text_small_medium).color(k.c.text_base).wrap())
            .child(text(help.clone()).font(k.ty.text_small).color(k.c.text_muted).wrap()),
    };

    widgets::card(k).w_full().padding(16.0).gap(12.0).child(head).child(body)
}

// Aspire Doctor

fn doctor_section(app: &App, k: &Kit) -> El {
    let checks = app.aspire.doctor.as_deref();
    let run_label = if checks.is_some() { "Run again" } else { "Run checks" };
    let run_button = Button::new(run_label)
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .leading_with(|c| icon(&icons::RESTART, 12.0).color(c))
        .on_press(|s: &mut App| s.send(AspireCommand::Doctor))
        .build(k)
        .key("doctor-rerun");

    let summary = checks.map(doctor_summary).unwrap_or_else(|| "Not run yet".to_owned());

    let head = row()
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(10.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text("aspire doctor").font(k.ty.mono).color(k.c.text_base))
                .child(text(summary).font(k.ty.small).color(k.c.text_muted)),
        )
        .child(run_button);

    let body = match checks {
        None => row()
            .w_full()
            .px(16.0)
            .py(14.0)
            .child(widgets::muted(k, "Run Aspire Doctor to check the .NET 11 SDK, Docker runtime and HTTPS dev certificates.")),
        Some([]) => row().w_full().px(16.0).py(14.0).child(widgets::muted(k, "Aspire Doctor returned no checks.")),
        Some(list) => list.iter().enumerate().fold(col().w_full(), |acc, (i, check)| {
            let mut item = doctor_row(check, k);
            if i + 1 < list.len() {
                item = item.border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak);
            }
            acc.child(item.key(format!("doctor-{i}")))
        }),
    };

    widgets::section(k, "Environment checks", widgets::card(k).w_full().child(head).child(body))
}

fn doctor_row(check: &DoctorCheck, k: &Kit) -> El {
    let (tone, label) = match check.status {
        CheckStatus::Pass => (Tone::Good, "Pass"),
        CheckStatus::Warning => (Tone::Warn, "Warning"),
        CheckStatus::Fail => (Tone::Bad, "Failed"),
    };

    let mut top = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(widgets::dot(k, tone))
        .child(text(check.name.clone()).font(k.ty.text_small_medium).color(k.c.text_base));
    if !check.category.is_empty() {
        top = top.child(widgets::badge(k, check.category.clone()));
    }
    top = top.child(el().grow(1.0)).child(text(label).font(k.ty.small_medium).color(tone.colour(k)));

    let mut block = col()
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(6.0)
        .child(top)
        .child(text(check.message.clone()).font(k.ty.text_small).color(k.c.text_muted).wrap());

    if let Some(details) = check.details.as_deref().filter(|d| !d.is_empty()) {
        block = block.child(text(details.to_owned()).font(k.ty.small).color(k.c.text_faint).wrap().selectable(true));
    }

    if let Some(fix) = check.fix.as_deref().filter(|f| !f.is_empty()) {
        let copy_text = extract_command(fix).unwrap_or(fix).to_owned();
        let copy_label = if extract_command(fix).is_some() { "Copy command" } else { "Copy fix" };
        let mut fix_bar = row()
            .w_full()
            .px(10.0)
            .py(8.0)
            .gap(10.0)
            .center_y()
            .radius(k.radius.md)
            .fill(k.c.layer_02)
            .border(1.0, k.c.border_weak)
            .child(text(fix.to_owned()).font(k.ty.text_small).color(k.c.text_base).wrap().selectable(true).grow(1.0).min_w(0.0))
            .child(widgets::icon_button(k, &icons::COPY, copy_label, move |s: &mut App, tx: &mut Tx| {
                s.copy(copy_text.clone(), "command", tx);
            }));
        if let Some(url) = check.link.clone() {
            fix_bar = fix_bar.child(
                Link::new("Docs")
                    .variant(LinkVariant::Accent)
                    .trailing_icon(&icons::EXTERNAL)
                    .on_press(move |s: &mut App, tx: &mut Tx| s.open_url(&url, tx))
                    .build(k),
            );
        }
        block = block.child(fix_bar);
    } else if let Some(url) = check.link.clone() {
        block = block.child(
            Link::new("Learn more")
                .variant(LinkVariant::Accent)
                .trailing_icon(&icons::EXTERNAL)
                .on_press(move |s: &mut App, tx: &mut Tx| s.open_url(&url, tx))
                .build(k),
        );
    }

    block
}

// Keyboard shortcuts

fn shortcuts_section(k: &Kit) -> El {
    let modifier = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };
    let shift = if cfg!(target_os = "macos") { "⇧" } else { "Shift" };
    let bindings: [(&str, Vec<&str>); 7] = [
        ("Open command palette", vec![modifier, "K"]),
        ("Refresh Docker and Aspire", vec![modifier, "R"]),
        ("Open Settings", vec![modifier, ","]),
        ("Toggle sidebar", vec![modifier, shift, "B"]),
        ("Jump to pages 1–9", vec![modifier, "1–9"]),
        ("Clear search filter", vec!["Esc"]),
        ("Navigate palette results", vec!["↑", "↓"]),
    ];

    let rows = bindings.into_iter().map(|(label, keys)| {
        row()
            .w_full()
            .px(16.0)
            .py(10.0)
            .gap(12.0)
            .center_y()
            .child(text(label).font(k.ty.text_small).color(k.c.text_base).grow(1.0).min_w(0.0))
            .child(Keybind::new(&keys).variant(KeybindVariant::Neutral).build(k))
    });

    widgets::section(k, "Keyboard shortcuts", divided_card(k, rows))
}

// About

fn about_section(app: &App, k: &Kit) -> El {
    let header = col()
        .w_full()
        .gap(4.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(text("Innovate").font(k.ty.body_medium).color(k.c.text_base))
                .child(widgets::badge(k, format!("v{VERSION}")))
                .child(widgets::badge(k, format!("{LICENSE} license"))),
        )
        .child(text(DESCRIPTION).font(k.ty.text_small).color(k.c.text_muted).wrap());

    let links = row()
        .w_full()
        .gap(16.0)
        .center_y()
        .flex_wrap()
        .child(external_link(k, "GitHub repository", REPOSITORY_URL))
        .child(external_link(k, "Report an issue", ISSUES_URL))
        .child(external_link(k, "Aspire docs", ASPIRE_DOCS_URL));

    let open = app.pages.settings.notices_open;
    let chevron = if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT };
    let notices_toggle = row()
        .key("notices-toggle")
        .w_full()
        .px(6.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.md)
        .hover_fill(k.c.hover)
        .cursor(rune::Cursor::Pointer)
        .role("button")
        .label("Third-party notices")
        .on_press(|s: &mut App| s.pages.settings.notices_open = !s.pages.settings.notices_open)
        .child(icon(chevron, 14.0).color(k.c.icon_muted))
        .child(text("Third-party notices").font(k.ty.text_small_medium).color(k.c.text_base))
        .child(text("Geist (OFL 1.1) · Lucide (ISC) · Rune (MIT)").font(k.ty.small).color(k.c.text_muted).truncate().grow(1.0).min_w(0.0));

    let mut notices_block = col().w_full().pt(6.0).gap(8.0).border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak).child(notices_toggle);
    if open {
        notices_block = notices_block.child(
            col()
                .w_full()
                .padding(12.0)
                .radius(k.radius.md)
                .fill(k.c.layer_02)
                .border(1.0, k.c.border_weak)
                .child(text(THIRD_PARTY_NOTICES.trim()).font(k.ty.small).color(k.c.text_muted).selectable(true).wrap()),
        );
    }

    widgets::section(k, "About", widgets::card(k).w_full().padding(16.0).gap(12.0).child(header).child(links).child(notices_block))
}

fn external_link(k: &Kit, label: &str, url: &'static str) -> El {
    Link::new(label)
        .variant(LinkVariant::Accent)
        .trailing_icon(&icons::EXTERNAL)
        .on_press(move |s: &mut App, tx: &mut Tx| s.open_url(url, tx))
        .build(k)
}

fn compact_facts(k: &Kit, items: impl IntoIterator<Item = (&'static str, String)>) -> El {
    items
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .fold(DescriptionList::new().label_width(82.0).row_gap(7.0).selectable(true), |list, (label, value)| list.item(label, value))
        .build(k)
}

fn divided_card(k: &Kit, rows: impl IntoIterator<Item = El>) -> El {
    let rows: Vec<El> = rows.into_iter().collect();
    let count = rows.len();
    rows.into_iter().enumerate().fold(widgets::card(k).w_full(), |card, (i, item)| {
        let item = if i + 1 < count { item.border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak) } else { item };
        card.child(item)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_backticked_command_from_fix_hint() {
        assert_eq!(
            extract_command("Run `dotnet dev-certs https --trust`, then restart your browser."),
            Some("dotnet dev-certs https --trust")
        );
        assert_eq!(extract_command("Restart Docker Desktop."), None);
        assert_eq!(extract_command("Empty `` ticks"), None);
    }

    #[test]
    fn summarizes_doctor_check_results() {
        let mk = |status| DoctorCheck { status, ..DoctorCheck::default() };
        assert_eq!(doctor_summary(&[]), "No checks reported");
        assert_eq!(doctor_summary(&[mk(CheckStatus::Pass), mk(CheckStatus::Pass)]), "2 passed");
        assert_eq!(
            doctor_summary(&[mk(CheckStatus::Pass), mk(CheckStatus::Warning), mk(CheckStatus::Fail)]),
            "1 failed · 1 warning · 1 passed"
        );
    }

    #[test]
    fn third_party_notices_are_bundled() {
        assert!(THIRD_PARTY_NOTICES.contains("Geist"));
        assert!(THIRD_PARTY_NOTICES.contains("Lucide"));
        assert!(THIRD_PARTY_NOTICES.contains("Rune"));
    }
}
