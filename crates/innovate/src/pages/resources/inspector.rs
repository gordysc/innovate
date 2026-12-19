//! Resource inspector: quick links, commands, details, URLs, health, relationships, environment, and volumes.

use innovate_core::aspire::{HealthReport, Resource, ResourceHealth, ResourceUrl, ResourceVolume};
use innovate_core::format;
use rune::{El, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Callout, ControlSize, Kit, Link};

use super::{command_icon, condition_label, is_destructive_command, resolve_resource, run_command, show};
use crate::app::App;
use crate::icons;
use crate::pages::{console, containers, logs, metrics, traces};
use crate::theme::Tone;
use crate::ui::widgets::{self, Inspector};

pub fn view(app: &App, k: &Kit) -> Option<El> {
    let open = app.pages.resources.open.as_deref()?;
    let res = app.aspire.resource(open)?;
    let busy = app.busy(&res.name);

    let header_actions = quick_command_icons(res, busy.is_some(), k);
    let status = match busy {
        Some(op) => widgets::busy(k, op.op.title.clone()),
        None => widgets::status(k, res.condition().into(), condition_label(res)),
    };

    let body = details_body(app, res, busy.is_some(), k);
    let inspector = Inspector {
        title: res.display_name.clone(),
        subtitle: format!("{} · {}", short_kind(&res.kind), res.name),
        status,
        actions: header_actions,
        tabs: None,
        body,
    };
    Some(inspector.build(k, |s: &mut App, _: &mut Tx| {
        s.pages.resources.open = None;
        s.changed();
    }))
}

fn short_kind(kind: &str) -> &str {
    kind.strip_suffix("Resource").unwrap_or(kind)
}

fn quick_command_icons(res: &Resource, is_busy: bool, k: &Kit) -> Vec<El> {
    res.commands
        .iter()
        .filter(|cmd| matches!(cmd.name.as_str(), "start" | "stop" | "restart") && cmd.enabled)
        .map(|cmd| {
            let res_name = res.name.clone();
            let command = cmd.clone();
            let mut btn = rune_kit::IconButton::new(command_icon(&cmd.name))
                .variant(rune_kit::IconButtonVariant::GhostMuted)
                .label(cmd.display_name.clone())
                .help(cmd.display_name.clone())
                .disabled(is_busy)
                .on_press(move |s: &mut App| run_command(s, &res_name, &command))
                .build(k)
                .key(format!("hdr-cmd-{}", cmd.name));
            if is_busy {
                btn = btn.opacity(0.5);
            }
            btn
        })
        .collect()
}

fn details_body(app: &App, res: &Resource, is_busy: bool, k: &Kit) -> El {
    let mut sections = vec![navigate_section(res, k)];

    if !res.commands.is_empty() {
        sections.push(commands_section(res, is_busy, k));
    }

    sections.push(facts_section(app, res, k));

    if !res.urls.is_empty() {
        sections.push(urls_section(&res.urls, k));
    }

    if !res.health_reports.is_empty() {
        sections.push(health_section(&res.health_reports, k));
    }

    let rel_section = relationships_section(app, res, k);
    if let Some(rel) = rel_section {
        sections.push(rel);
    }

    if !res.volumes.is_empty() {
        sections.push(volumes_section(&res.volumes, k));
    }

    if !res.environment.is_empty() {
        sections.push(environment_section(&res.environment, k));
    }

    widgets::inspector_body(k, "resource-details", sections)
}

fn navigate_section(res: &Resource, k: &Kit) -> El {
    let name_console = res.name.clone();
    let name_logs = res.name.clone();
    let name_traces = res.name.clone();
    let name_metrics = res.name.clone();

    let mut links = row()
        .w_full()
        .gap(6.0)
        .flex_wrap()
        .child(nav_chip(k, "Console", &icons::CONSOLE, move |s: &mut App| console::show_for_resource(s, &name_console)).key("go-console"))
        .child(nav_chip(k, "Logs", &icons::LOGS, move |s: &mut App| logs::show_for_resource(s, &name_logs)).key("go-logs"))
        .child(nav_chip(k, "Traces", &icons::TRACES, move |s: &mut App| traces::show_for_resource(s, &name_traces)).key("go-traces"))
        .child(nav_chip(k, "Metrics", &icons::METRICS, move |s: &mut App| metrics::show_for_resource(s, &name_metrics)).key("go-metrics"));

    if let Some(cid) = res.container_id().map(ToOwned::to_owned) {
        links = links.child(
            nav_chip(k, "Container", &icons::CONTAINERS, move |s: &mut App| containers::show(s, &cid, containers::Tab::Details))
                .key("go-container"),
        );
    }
    widgets::section(k, "Inspect", links)
}

fn nav_chip(k: &Kit, label: &str, glyph: &'static rune::Icon, act: impl Fn(&mut App) + 'static) -> El {
    Button::new(label)
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .leading_with(move |c| icon(glyph, 13.0).color(c))
        .on_press(act)
        .build(k)
}

fn commands_section(res: &Resource, is_busy: bool, k: &Kit) -> El {
    let buttons = res.commands.iter().fold(row().w_full().gap(6.0).flex_wrap(), |list, cmd| {
        let res_name = res.name.clone();
        let command = cmd.clone();
        let danger = is_destructive_command(cmd);
        let variant = if danger && cmd.enabled { ButtonVariant::Danger } else { ButtonVariant::Neutral };
        let glyph = command_icon(&cmd.name);
        let btn = Button::new(cmd.display_name.clone())
            .variant(variant)
            .control_size(ControlSize::Small)
            .disabled(!cmd.enabled || is_busy)
            .leading_with(move |c| icon(glyph, 13.0).color(c))
            .on_press(move |s: &mut App| run_command(s, &res_name, &command))
            .build(k)
            .key(format!("cmd-{}", cmd.name));
        list.child(btn)
    });
    widgets::section(k, "Commands", buttons)
}

fn facts_section(app: &App, res: &Resource, k: &Kit) -> El {
    let health = match res.health {
        Some(ResourceHealth::Healthy) => "Healthy",
        Some(ResourceHealth::Degraded) => "Degraded",
        Some(ResourceHealth::Unhealthy) => "Unhealthy",
        None => "",
    };
    let pid = res
        .properties
        .get("executable.pid")
        .map(|v| match v {
            serde_json::Value::Number(n) => n.to_string(),
            serde_json::Value::String(s) => s.clone(),
            _ => String::new(),
        })
        .unwrap_or_default();
    let project_path = res.property("project.path").unwrap_or_default().to_owned();
    let image = res.property("container.image").unwrap_or_default().to_owned();

    let items = [
        ("Name", res.name.clone()),
        ("Type", res.kind.clone()),
        ("State", res.state.clone()),
        ("Health", health.to_owned()),
        ("Exit code", res.exit_code.map(|c| c.to_string()).unwrap_or_default()),
        ("Started", res.started.map(|at| format::ago(at, app.now)).unwrap_or_default()),
        ("Stopped", res.stopped.map(|at| format::ago(at, app.now)).unwrap_or_default()),
        ("Source", res.source.clone()),
        ("PID", pid),
        ("Project", project_path),
        ("Image", image),
    ];
    widgets::section(k, "Details", widgets::facts(k, items))
}

fn urls_section(urls: &[ResourceUrl], k: &Kit) -> El {
    let list = urls.iter().fold(col().w_full().gap(8.0), |list, u| {
        let label = u.display_name.as_deref().filter(|s| !s.is_empty()).unwrap_or(&u.name);
        let url_copy = u.url.clone();
        let endpoint = if u.is_web() {
            let url_open = u.url.clone();
            Link::new(u.url.clone())
                .font(k.ty.mono)
                .trailing_icon(&icons::EXTERNAL)
                .on_press(move |s: &mut App, tx: &mut Tx| s.open_url(&url_open, tx))
                .build(k)
        } else {
            text(u.url.clone()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true)
        };
        let line = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(text(label.to_owned()).font(k.ty.small_medium).color(k.c.text_muted))
                    .child(endpoint),
            )
            .child(widgets::icon_button(k, &icons::COPY, "Copy URL", move |s: &mut App, tx: &mut Tx| {
                s.copy(url_copy.clone(), "URL", tx);
            }));
        list.child(line)
    });
    widgets::section(k, "URLs", list)
}

fn health_section(reports: &[HealthReport], k: &Kit) -> El {
    let list = reports.iter().fold(col().w_full().gap(8.0), |list, report| {
        let status_str = report.status.as_deref().unwrap_or("Unknown");
        let tone = match status_str.to_ascii_lowercase().as_str() {
            "healthy" => Tone::Good,
            "degraded" => Tone::Warn,
            "unhealthy" => Tone::Bad,
            _ => Tone::Idle,
        };

        let mut card = col()
            .key(report.name.clone())
            .w_full()
            .padding(10.0)
            .gap(6.0)
            .radius(k.radius.md)
            .fill(k.c.layer_01)
            .border(1.0, if tone == Tone::Bad { k.c.danger.border } else { k.c.border_weak })
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(text(report.name.clone()).font(k.ty.mono).color(k.c.text_base).truncate().grow(1.0).min_w(0.0))
                    .child(widgets::status(k, tone, status_str)),
            );

        if let Some(desc) = report.description.as_deref().filter(|s| !s.trim().is_empty()) {
            card = card.child(text(desc.to_owned()).font(k.ty.text_small).color(k.c.text_muted).wrap().selectable(true));
        }

        if let Some(exc) = report.exception.as_deref().filter(|s| !s.trim().is_empty()) {
            let exc_owned = exc.to_owned();
            let copy = Button::new("Copy exception")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .leading_with(|c| icon(&icons::COPY, 12.0).color(c))
                .on_press(move |s: &mut App, tx: &mut Tx| s.copy(exc_owned.clone(), "exception", tx))
                .build(k);
            card = card.child(Callout::danger().description(exc).description_font(k.ty.mono).wrap_anywhere().action(copy).build(k));
        }

        list.child(card)
    });
    widgets::section(k, "Health reports", list)
}

fn relationships_section(app: &App, res: &Resource, k: &Kit) -> Option<El> {
    // Deduplicate outgoing `(resource, kinds)` so Reference + WaitFor show as one clean row.
    let mut outgoing: Vec<(String, Vec<String>)> = Vec::new();
    for rel in &res.relationships {
        if let Some(existing) = outgoing.iter_mut().find(|(target, _)| target == &rel.resource) {
            if !existing.1.contains(&rel.kind) {
                existing.1.push(rel.kind.clone());
            }
        } else {
            outgoing.push((rel.resource.clone(), vec![rel.kind.clone()]));
        }
    }

    // Reverse relationships: who references or is a child of this resource.
    let mut incoming: Vec<(&Resource, String)> = Vec::new();
    for other in &app.aspire.resources {
        if other.name == res.name {
            continue;
        }
        let mut kinds: Vec<&str> = Vec::new();
        for rel in &other.relationships {
            if let Some(target) = resolve_resource(&app.aspire.resources, &rel.resource)
                && target.name == res.name
            {
                let label = if rel.kind.eq_ignore_ascii_case("Parent") { "Child" } else { "Referenced by" };
                if !kinds.contains(&label) {
                    kinds.push(label);
                }
            }
        }
        if !kinds.is_empty() {
            incoming.push((other, kinds.join(", ")));
        }
    }

    if outgoing.is_empty() && incoming.is_empty() {
        return None;
    }

    let mut list = col().w_full().gap(6.0);
    for (target_key, kinds) in outgoing {
        let resolved = resolve_resource(&app.aspire.resources, &target_key);
        let label = resolved.map_or_else(|| target_key.clone(), |r| r.display_name.clone());
        let badge = widgets::badge(k, kinds.join(" · "));
        let link = if let Some(target) = resolved {
            let target_name = target.name.clone();
            row()
                .gap(6.0)
                .center_y()
                .min_w(0.0)
                .grow(1.0)
                .child(widgets::dot(k, target.condition().into()))
                .child(Link::new(label).on_press(move |s: &mut App| show(s, &target_name)).build(k))
        } else {
            row().gap(6.0).center_y().grow(1.0).child(text(label).font(k.ty.text_small).color(k.c.text_muted))
        };
        list = list.child(row().w_full().gap(8.0).center_y().child(link).child(badge));
    }
    for (other, role) in incoming {
        let other_name = other.name.clone();
        let link = row()
            .gap(6.0)
            .center_y()
            .min_w(0.0)
            .grow(1.0)
            .child(widgets::dot(k, other.condition().into()))
            .child(Link::new(other.display_name.clone()).on_press(move |s: &mut App| show(s, &other_name)).build(k));
        list = list.child(row().w_full().gap(8.0).center_y().child(link).child(widgets::badge(k, role)));
    }

    Some(widgets::section(k, "Relationships", list))
}

fn volumes_section(volumes: &[ResourceVolume], k: &Kit) -> El {
    let list = volumes.iter().fold(col().w_full().gap(10.0), |list, v| {
        let access = if v.read_only { "read only" } else { "read and write" };
        list.child(
            col()
                .w_full()
                .gap(2.0)
                .child(text(v.target.clone()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true))
                .child(
                    text(format!("{} · {} · {access}", v.source, v.mount_type))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .wrap_anywhere()
                        .selectable(true),
                ),
        )
    });
    widgets::section(k, "Volumes", list)
}

fn environment_section(env: &[(String, Option<String>)], k: &Kit) -> El {
    let list = env.iter().fold(col().w_full().gap(8.0), |list, (key, value)| {
        let val_el = match value {
            Some(v) => {
                let copy_val = v.clone();
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(text(v.clone()).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().selectable(true).grow(1.0).min_w(0.0))
                    .child(widgets::icon_button(k, &icons::COPY, "Copy value", move |s: &mut App, tx: &mut Tx| {
                        s.copy(copy_val.clone(), "value", tx);
                    }))
            }
            None => row()
                .gap(5.0)
                .center_y()
                .child(icon(&icons::LOCK, 12.0).color(k.c.icon_muted))
                .child(text("Hidden (sensitive)").font(k.ty.small).color(k.c.text_muted))
                .child(el().grow(1.0)),
        };
        list.child(
            col()
                .w_full()
                .gap(2.0)
                .child(text(key.clone()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true))
                .child(val_el),
        )
    });
    widgets::section(k, "Environment", list)
}
