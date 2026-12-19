//! Compose projects: one card per stack with service status, totals, and lifecycle controls.

use innovate_core::docker::{ComposeProject, Container, Owner};
use innovate_core::message::ComposeAction;
use innovate_core::{DockerCommand, format};
use rune::{El, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};

use crate::app::{App, Route};
use crate::icons;
use crate::pages::containers::{self, Tab};
use crate::theme::{self, Tone};
use crate::ui::dialogs::Confirm;
use crate::ui::widgets;
use crate::ui::{PageView, Ui};

pub struct State {
    pub query: TextEdit,
    /// Indexes into `docker.projects`, filtered by `query`.
    rows: Vec<usize>,
}

impl Default for State {
    fn default() -> Self {
        Self { query: TextEdit::new(""), rows: Vec::new() }
    }
}

pub fn sync(app: &mut App) {
    let query = app.pages.compose.query.text.trim().to_lowercase();
    let docker = &app.docker;
    app.pages.compose.rows = (0..docker.projects.len())
        .filter(|&i| {
            if query.is_empty() {
                return true;
            }
            let project = &docker.projects[i];
            if project.name.to_lowercase().contains(&query) || project.working_dir.to_lowercase().contains(&query) {
                return true;
            }
            project.containers.iter().filter_map(|id| docker.container(id)).any(|c| {
                c.name.to_lowercase().contains(&query)
                    || c.image.to_lowercase().contains(&query)
                    || service_name(c).to_lowercase().contains(&query)
            })
        })
        .collect();
}

pub fn project_op_key(project: &str) -> String {
    format!("compose:{project}")
}

/// Sums CPU percentage and memory bytes across a project's containers that have live stats.
pub fn project_totals(app: &App, project: &ComposeProject) -> (f64, u64, bool) {
    let mut cpu = 0.0;
    let mut mem = 0_u64;
    let mut any = false;
    for id in &project.containers {
        if let Some(stats) = app.docker.latest_stats(id) {
            cpu += stats.cpu_percent;
            mem = mem.saturating_add(stats.memory);
            any = true;
        }
    }
    (cpu, mem, any)
}

pub fn act(app: &mut App, project: &ComposeProject, action: ComposeAction) {
    if action == ComposeAction::Up && project.config_files.is_empty() {
        return;
    }
    let name = project.name.clone();
    let config_files = project.config_files.clone();
    let working_dir = project.working_dir.clone();
    let key = project_op_key(&name);

    if action == ComposeAction::Down {
        let count = project.containers.len();
        let body = format!(
            "Stops and removes {} and the default networks created for {name}. Named volumes stay intact.",
            format::count(count, "container"),
        );
        let confirm = Confirm::new(format!("Tear down {name}?"), body, "Down", move |s, _| {
            s.start(key.clone(), format!("Removing {name}"), |op| DockerCommand::Compose {
                op,
                project: name.clone(),
                config_files: config_files.clone(),
                working_dir: working_dir.clone(),
                action: ComposeAction::Down,
            });
        });
        return app.ask(confirm);
    }

    let verb = match action {
        ComposeAction::Up => "Starting",
        ComposeAction::Stop => "Stopping",
        ComposeAction::Restart => "Restarting",
        ComposeAction::Down => "Removing",
    };
    app.start(key, format!("{verb} {name}"), |op| DockerCommand::Compose { op, project: name, config_files, working_dir, action });
}

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let projects = &app.docker.projects;
    let total_containers: usize = projects.iter().map(|p| p.containers.len()).sum();
    let running_containers: usize = projects.iter().map(|p| p.running).sum();

    let filters =
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(widgets::search(k, &app.pages.compose.query, "Filter projects or services", |s| &mut s.pages.compose.query));

    let body = widgets::docker_gate(app, k).unwrap_or_else(|| {
        if projects.is_empty() {
            widgets::empty(
                k,
                &icons::COMPOSE,
                "No Compose projects",
                "Stacks started with Docker Compose appear here automatically, grouped by project.",
                None,
            )
        } else if app.pages.compose.rows.is_empty() {
            widgets::empty(k, &icons::SEARCH, "Nothing matches", "Try another project, folder, or service name.", None)
        } else {
            let room = ui.room(app, false);
            let list = app
                .pages
                .compose
                .rows
                .iter()
                .filter_map(|&i| projects.get(i))
                .fold(col().w_full().padding(14.0).gap(14.0), |list, project| list.child(project_card(app, project, room, k)));
            widgets::scroll(k, "compose-list", list)
        }
    });

    let subtitle = if projects.is_empty() {
        "0 projects".to_owned()
    } else {
        format!("{} · {running_containers} of {total_containers} running", format::count(projects.len(), "project"))
    };

    let mut pv = PageView::new(Route::Compose.title(), body).subtitle(subtitle);
    if app.docker.engine.is_connected() && app.docker.loaded {
        pv = pv.filters(filters);
    }
    pv
}

fn project_card(app: &App, project: &ComposeProject, room: f32, k: &Kit) -> El {
    let total = project.containers.len();
    let running = project.running;
    let members: Vec<&Container> = project.containers.iter().filter_map(|id| app.docker.container(id)).collect();
    let any_unhealthy = members.iter().any(|c| theme::container_tone(c) == Tone::Bad);
    let tone = if any_unhealthy {
        Tone::Bad
    } else if running == total && total > 0 {
        Tone::Good
    } else if running > 0 {
        Tone::Warn
    } else {
        Tone::Idle
    };

    let (cpu, mem, has_stats) = project_totals(app, project);
    let op_key = project_op_key(&project.name);
    let busy = app.busy(&op_key);
    let has_config = !project.config_files.is_empty();

    let title_row = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .min_w(0.0)
        .child(text(project.name.clone()).font(k.ty.body_medium).color(k.c.text_base).truncate())
        .child(widgets::status(k, tone, format!("{running} of {total} running")));

    let folder = if project.working_dir.is_empty() { "Working folder unknown".to_owned() } else { project.working_dir.clone() };
    let mut meta = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .min_w(0.0)
        .child(icon(&icons::PROJECTS, 13.0).color(k.c.icon_muted))
        .child(text(folder).font(k.ty.mono).color(k.c.text_muted).truncate().shrink().min_w(0.0));
    if has_stats {
        meta = meta
            .child(text("·").font(k.ty.small).color(k.c.text_muted))
            .child(text(format!("CPU {}", format::percent(cpu))).font(k.ty.mono).color(k.c.text_muted))
            .child(text("·").font(k.ty.small).color(k.c.text_muted))
            .child(text(format::bytes(mem)).font(k.ty.mono).color(k.c.text_muted));
    }

    let actions = if let Some(op) = busy {
        row().center_y().child(widgets::busy(k, op.op.title.clone()))
    } else {
        let up_project = project.clone();
        let stop_project = project.clone();
        let restart_project = project.clone();
        let down_project = project.clone();

        let up_help = if has_config {
            format!("Start {}", project.name)
        } else {
            "Up is unavailable because this project's compose files aren't known.".to_owned()
        };

        row()
            .gap(6.0)
            .center_y()
            .child(
                Button::new("Up")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .disabled(!has_config)
                    .help(up_help)
                    .leading_with(|ink| icon(&icons::PLAY, 12.0).color(ink))
                    .on_press(move |s: &mut App| act(s, &up_project, ComposeAction::Up))
                    .build(k)
                    .key(format!("compose-up-{}", project.name)),
            )
            .child(
                Button::new("Stop")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .disabled(running == 0)
                    .leading_with(|ink| icon(&icons::STOP, 12.0).color(ink))
                    .on_press(move |s: &mut App| act(s, &stop_project, ComposeAction::Stop))
                    .build(k)
                    .key(format!("compose-stop-{}", project.name)),
            )
            .child(
                Button::new("Restart")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .disabled(total == 0)
                    .leading_with(|ink| icon(&icons::RESTART, 12.0).color(ink))
                    .on_press(move |s: &mut App| act(s, &restart_project, ComposeAction::Restart))
                    .build(k)
                    .key(format!("compose-restart-{}", project.name)),
            )
            .child(
                Button::new("Down")
                    .variant(ButtonVariant::Danger)
                    .control_size(ControlSize::Small)
                    .disabled(total == 0)
                    .leading_with(|ink| icon(&icons::TRASH, 12.0).color(ink))
                    .on_press(move |s: &mut App| act(s, &down_project, ComposeAction::Down))
                    .build(k)
                    .key(format!("compose-down-{}", project.name)),
            )
    };

    let mut header = col().w_full().px(14.0).py(12.0).gap(6.0).child(
        row().w_full().gap(12.0).items_start().child(col().grow(1.0).min_w(0.0).gap(4.0).child(title_row).child(meta)).child(actions),
    );
    if !has_config {
        header = header.child(
            row()
                .key(format!("compose-no-config-{}", project.name))
                .gap(6.0)
                .center_y()
                .child(icon(&icons::INFO, 13.0).color(k.c.icon_muted))
                .child(
                    text("Up is disabled because Docker didn't report this project's compose config files.")
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .wrap(),
                ),
        );
    }

    let show_ports = room >= 720.0;
    let mut col_head = row()
        .w_full()
        .px(14.0)
        .py(6.0)
        .gap(12.0)
        .center_y()
        .fill(k.c.bg_base)
        .border_sides([1.0, 0.0, 1.0, 0.0], k.c.border_weak)
        .child(text("Service").font(k.ty.small_medium).color(k.c.text_muted).grow(2.0).min_w(110.0))
        .child(text("Status").font(k.ty.small_medium).color(k.c.text_muted).w(108.0));
    if show_ports {
        col_head = col_head.child(text("Ports").font(k.ty.small_medium).color(k.c.text_muted).grow(1.2).min_w(90.0));
    }
    col_head = col_head
        .child(row().w(62.0).justify_end().child(text("CPU").font(k.ty.small_medium).color(k.c.text_muted)))
        .child(row().w(74.0).justify_end().child(text("Memory").font(k.ty.small_medium).color(k.c.text_muted)))
        .child(el().w(14.0));

    let mut card =
        widgets::card(k).key(format!("compose-card-{}", project.name)).w_full().clip_rounded(k.radius.lg).child(header).child(col_head);
    for (idx, c) in members.into_iter().enumerate() {
        card = card.child(service_row(app, c, show_ports, idx > 0, k));
    }
    card
}

fn service_row(app: &App, c: &Container, show_ports: bool, border_top: bool, k: &Kit) -> El {
    let svc = service_name(c);
    let stats = app.docker.latest_stats(&c.id);
    let id = c.id.clone();

    let mut name_col =
        col().grow(2.0).min_w(110.0).gap(1.0).child(text(svc.to_owned()).font(k.ty.text_small_medium).color(k.c.text_base).truncate());
    if svc != c.name {
        name_col = name_col.child(text(c.name.clone()).font(k.ty.small).color(k.c.text_muted).truncate());
    }

    let status = row().w(108.0).min_w(0.0).child(match app.busy(&c.id) {
        Some(op) => widgets::busy(k, op.op.title.split(' ').next().unwrap_or_default()),
        None => widgets::status(k, theme::container_tone(c), theme::container_label(c)),
    });

    let mut r = row()
        .key(format!("compose-svc-{}", c.id))
        .w_full()
        .px(14.0)
        .py(9.0)
        .gap(12.0)
        .center_y()
        .hover_fill(k.c.hover)
        .role("button")
        .label(format!("Open {svc} on Containers page"))
        .on_press(move |s: &mut App| containers::show(s, &id, Tab::Details))
        .child(name_col)
        .child(status);

    if show_ports {
        let port_text = containers::ports(&c.ports);
        let first_tcp = c.ports.iter().find_map(|p| p.host_port.filter(|_| p.protocol == "tcp"));
        let ports_el = if let Some(host) = first_tcp {
            let url = format!("http://localhost:{host}");
            row().grow(1.2).min_w(90.0).gap(4.0).center_y().child(
                row()
                    .px(5.0)
                    .py(1.0)
                    .gap(3.0)
                    .center_y()
                    .radius(k.radius.sm)
                    .fill(k.c.layer_02)
                    .hover_fill(k.c.hover)
                    .role("link")
                    .label(format!("Open {url}"))
                    .help(format!("Open {url}"))
                    .on_press(move |s: &mut App, tx: &mut Tx| s.open_url(&url, tx))
                    .child(text(port_text).font(k.ty.mono).color(k.c.text_accent).truncate())
                    .child(icon(&icons::EXTERNAL, 10.0).color(k.c.text_accent)),
            )
        } else {
            row()
                .grow(1.2)
                .min_w(90.0)
                .child(text(if port_text.is_empty() { "—".into() } else { port_text }).font(k.ty.mono).color(k.c.text_muted).truncate())
        };
        r = r.child(ports_el);
    }

    let cpu_el = match stats {
        Some(s) => text(format::percent(s.cpu_percent)).font(k.ty.mono).color(k.c.text_base),
        None => text("—").font(k.ty.mono).color(k.c.text_muted),
    };
    let mem_el = match stats {
        Some(s) => text(format::bytes(s.memory)).font(k.ty.mono).color(k.c.text_base),
        None => text("—").font(k.ty.mono).color(k.c.text_muted),
    };

    r = r
        .child(row().w(62.0).justify_end().child(cpu_el))
        .child(row().w(74.0).justify_end().child(mem_el))
        .child(icon(&icons::CHEVRON_RIGHT, 14.0).color(k.c.icon_muted));

    if border_top {
        r = r.border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak);
    }
    r
}

fn service_name(c: &Container) -> &str {
    match &c.owner {
        Owner::Compose { service, .. } if !service.is_empty() => service.as_str(),
        _ => c.name.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use innovate_core::Command;

    use super::*;
    use crate::backend::Backend;
    use crate::demo;

    #[test]
    fn totals_sum_running_services_and_filter_matches_service_name() {
        let mut app = demo::app(Backend::Null);
        app.navigate(Route::Compose);
        assert_eq!(app.pages.compose.rows.len(), app.docker.projects.len());
        let blog = app.docker.projects.iter().find(|p| p.name == "blog").expect("blog project");
        let (cpu, mem, any) = project_totals(&app, blog);
        assert!(any && cpu > 0.0 && mem > 0);

        app.pages.compose.query.replace_text_recorded("backup");
        app.changed();
        assert_eq!(app.pages.compose.rows.len(), 1);

        app.pages.compose.query.replace_text_recorded("nonexistent");
        app.changed();
        assert!(app.pages.compose.rows.is_empty());
    }

    #[test]
    fn up_is_ignored_without_config_files_and_down_asks_first() {
        let (tx, rx) = channel();
        let mut app = demo::app(Backend::Channel(tx));
        while rx.try_recv().is_ok() {}

        let no_cfg = ComposeProject {
            name: "orphan".into(),
            config_files: Vec::new(),
            working_dir: String::new(),
            containers: vec!["a".into()],
            running: 0,
        };
        act(&mut app, &no_cfg, ComposeAction::Up);
        assert!(rx.try_recv().is_err(), "Up is a no-op without config files");

        let blog = app.docker.projects.iter().find(|p| p.name == "blog").expect("blog").clone();
        act(&mut app, &blog, ComposeAction::Down);
        let confirm = app.confirm.as_ref().expect("Down asks for confirmation");
        assert!(confirm.body.contains("3 containers"), "Down says what it removes");
        assert!(rx.try_recv().is_err(), "Down waits for confirmation");
    }

    #[test]
    fn restart_sends_compose_command() {
        let (tx, rx) = channel();
        let mut app = demo::app(Backend::Channel(tx));
        while rx.try_recv().is_ok() {}
        let blog = app.docker.projects.iter().find(|p| p.name == "blog").expect("blog").clone();
        act(&mut app, &blog, ComposeAction::Restart);
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Docker(DockerCommand::Compose { project, action: ComposeAction::Restart, .. })) if project == "blog"
        ));
    }

    #[test]
    fn choosing_a_service_opens_it_on_containers_page() {
        let mut runtime = rune::App::new(crate::launch::spec()).headless_runtime((1280.0, 800.0), rune::Env::new(true, 1.0));
        runtime.update(|s, _| s.navigate(Route::Compose));
        runtime.frame(0.0);
        let id = runtime.state.docker.projects.iter().find(|p| p.name == "blog").expect("blog").containers[0].clone();
        let key = format!("compose-svc-{id}");
        let (x, y) = runtime.find(&key).expect("service row renders");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.0);
        assert_eq!(runtime.state.route, Route::Containers);
        assert_eq!(runtime.state.pages.containers.open.as_deref(), Some(id.as_str()));
    }
}
