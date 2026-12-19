//! Container details tab: Aspire/Compose ownership, facts, ports, networks, and mounts.

use innovate_core::docker::{Container, ContainerDetails, Owner, PortMapping};
use innovate_core::format;
use rune::{El, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};

use crate::app::{App, Route};
use crate::icons;
use crate::pages::resources;
use crate::ui::widgets;

pub fn view(app: &App, c: &Container, k: &Kit) -> El {
    let d = app.docker.details(&c.id);
    let detail = |f: fn(&ContainerDetails) -> String| d.map(f).unwrap_or_default();
    let mut sections = Vec::new();

    if let Some(resource) = app.aspire.resource_for_container(&c.id) {
        let name = if resource.display_name.is_empty() { resource.name.clone() } else { resource.display_name.clone() };
        let resource_name = resource.name.clone();
        let open = Button::new("Open resource")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Small)
            .trailing_with(|ink| icon(&icons::ARROW_RIGHT, 13.0).color(ink))
            .on_press(move |s: &mut App| resources::show(s, &resource_name))
            .build(k)
            .key("open-aspire-resource");
        let banner = widgets::card(k).w_full().px(12.0).py(10.0).child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(widgets::aspire_badge(k))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(text(name).font(k.ty.text_small_medium).color(k.c.text_base).truncate())
                        .child(text("Managed by Aspire").font(k.ty.small).color(k.c.text_muted).truncate()),
                )
                .child(open),
        );
        sections.push(banner.key("aspire-link"));
    } else if let Owner::Compose { project, service } = &c.owner {
        let open = Button::new("Open Compose")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Small)
            .trailing_with(|ink| icon(&icons::ARROW_RIGHT, 13.0).color(ink))
            .on_press(|s: &mut App| s.navigate(Route::Compose))
            .build(k)
            .key("open-compose-project");
        let banner = widgets::card(k).w_full().px(12.0).py(10.0).child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(widgets::badge(k, project.clone()))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(if service.is_empty() { c.name.clone() } else { service.clone() })
                                .font(k.ty.text_small_medium)
                                .color(k.c.text_base)
                                .truncate(),
                        )
                        .child(text("Compose service").font(k.ty.small).color(k.c.text_muted).truncate()),
                )
                .child(open),
        );
        sections.push(banner.key("compose-link"));
    }

    sections.push(widgets::section(
        k,
        "Container",
        widgets::facts(
            k,
            [
                ("ID", c.short_id().to_owned()),
                ("Command", c.command.clone()),
                ("Started", d.and_then(|d| d.started).map(|at| format::ago(at, app.now)).unwrap_or_default()),
                (
                    "Exit code",
                    if c.state.is_active() { String::new() } else { detail(|d| d.exit_code.map(|n| n.to_string()).unwrap_or_default()) },
                ),
                ("Error", detail(|d| d.error.clone())),
                ("Restart policy", detail(|d| d.restart_policy.clone())),
                ("Working folder", detail(|d| d.working_dir.clone())),
                ("Hostname", detail(|d| d.hostname.clone())),
            ],
        ),
    ));

    if !c.ports.is_empty() {
        let list = c.ports.iter().fold(col().w_full().gap(6.0), |list, port| list.child(port_row(port, k)));
        sections.push(widgets::section(k, "Ports", list));
    }

    if let Some(d) = d.filter(|d| !d.networks.is_empty()) {
        let list = d.networks.iter().fold(col().w_full().gap(6.0), |list, n| {
            let name = text(n.network.clone()).font(k.ty.text_small).color(k.c.text_base).truncate().grow(1.0).min_w(0.0);
            list.child(
                row().w_full().gap(12.0).child(name).child(text(n.ip.clone()).font(k.ty.mono).color(k.c.text_muted).selectable(true)),
            )
        });
        sections.push(widgets::section(k, "Networks", list));
    }

    if !c.mounts.is_empty() {
        let list = c.mounts.iter().fold(col().w_full().gap(10.0), |list, m| {
            let access = if m.read_only { "read only" } else { "read and write" };
            list.child(
                col()
                    .w_full()
                    .gap(2.0)
                    .child(text(m.target.clone()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true))
                    .child(
                        text(format!("{} · {} · {access}", m.source, m.kind))
                            .font(k.ty.small)
                            .color(k.c.text_muted)
                            .wrap_anywhere()
                            .selectable(true),
                    ),
            )
        });
        sections.push(widgets::section(k, "Mounts", list));
    }

    widgets::inspector_body(k, "container-details", sections)
}

fn port_row(port: &PortMapping, k: &Kit) -> El {
    let inside = format!("{}/{}", port.container_port, port.protocol);
    let mut line = row().w_full().gap(8.0).center_y().child(text(inside).font(k.ty.mono).color(k.c.text_base).grow(1.0));
    if let Some(host) = port.host_port {
        let url = format!("http://localhost:{host}");
        line = line.child(text(format!("localhost:{host}")).font(k.ty.mono).color(k.c.text_muted));
        if port.protocol == "tcp" {
            line = line
                .child(widgets::icon_button(k, &icons::EXTERNAL, "Open in browser", move |s: &mut App, tx: &mut Tx| s.open_url(&url, tx)));
        }
    } else {
        line = line.child(widgets::muted(k, "Not published"));
    }
    line
}
