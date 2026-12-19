//! Container terminal tab: run shell commands via `DockerCommand::Exec` with history and ANSI output.

use std::collections::HashMap;

use innovate_core::docker::{Container, ContainerState};
use innovate_core::{DockerCommand, OpId};
use rune::{El, Key, TextEdit, col, el, icon, row, text};
use rune_kit::{
    AnsiLog, Button, ButtonVariant, Callout, CalloutVariant, ControlSize, IconButton, IconButtonVariant, Kit, LogView, TextInput,
};

use super::{Action, act};
use crate::app::{App, Docker};
use crate::icons;
use crate::ui::widgets;

pub const MAX_TERMINAL_LINES: usize = 5_000;

pub struct TerminalSession {
    pub log: AnsiLog,
    pub active_op: Option<OpId>,
    pub history: Vec<String>,
    pub history_pos: Option<usize>,
    pub draft: String,
    pub input: TextEdit,
}

impl Default for TerminalSession {
    fn default() -> Self {
        Self {
            log: AnsiLog::with_max_lines(MAX_TERMINAL_LINES),
            active_op: None,
            history: Vec::new(),
            history_pos: None,
            draft: String::new(),
            input: TextEdit::new(""),
        }
    }
}

impl TerminalSession {
    pub fn history_up(&mut self) -> bool {
        if self.history.is_empty() {
            return false;
        }
        let next = match self.history_pos {
            None => {
                self.draft = self.input.text.clone();
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_pos = Some(next);
        self.input.replace_text_recorded(&self.history[next]);
        true
    }

    pub fn history_down(&mut self) -> bool {
        let Some(pos) = self.history_pos else { return false };
        if pos + 1 < self.history.len() {
            let next = pos + 1;
            self.history_pos = Some(next);
            self.input.replace_text_recorded(&self.history[next]);
        } else {
            self.history_pos = None;
            let draft = std::mem::take(&mut self.draft);
            self.input.replace_text_recorded(&draft);
        }
        true
    }

    pub fn record_history(&mut self, command: &str) {
        if self.history.last().map(String::as_str) != Some(command) {
            self.history.push(command.to_owned());
        }
        self.history_pos = None;
        self.draft.clear();
    }
}

#[derive(Default)]
pub struct TerminalState {
    pub sessions: HashMap<String, TerminalSession>,
}

impl TerminalState {
    pub fn ensure(&mut self, id: &str) -> &mut TerminalSession {
        self.sessions.entry(id.to_owned()).or_default()
    }

    pub fn prune(&mut self, docker: &Docker) {
        if docker.loaded {
            self.sessions.retain(|id, _| docker.container(id).is_some());
        }
    }
}

pub fn run_command(app: &mut App, id: &str) {
    let command = {
        let session = app.pages.containers.terminal.ensure(id);
        if session.active_op.is_some() {
            return;
        }
        let cmd = session.input.text.trim().to_owned();
        if cmd.is_empty() {
            return;
        }
        session.record_history(&cmd);
        session.input.replace_text_recorded("");
        session.log.push(&format!("\x1b[1m$ {cmd}\x1b[0m\n"));
        cmd
    };

    let Some(container) = app.docker.container(id) else {
        app.pages.containers.terminal.ensure(id).log.push("\x1b[31mContainer no longer exists.\x1b[0m\n");
        return;
    };
    if container.state != ContainerState::Running {
        let state = container.state.label().to_lowercase();
        app.pages
            .containers
            .terminal
            .ensure(id)
            .log
            .push(&format!("\x1b[31mCan't run commands while container is {state}. Start it first.\x1b[0m\n"));
        return;
    }

    let name = container.name.clone();
    let container_id = id.to_owned();
    let op_id = app.start(format!("exec:{id}"), format!("Running command in {name}"), move |op| DockerCommand::Exec {
        op,
        id: container_id,
        command,
    });
    app.pages.containers.terminal.ensure(id).active_op = Some(op_id);
}

pub fn exec_output(app: &mut App, op: OpId, text: &str, stderr: bool) {
    let Some(session) = app.pages.containers.terminal.sessions.values_mut().find(|s| s.active_op == Some(op)) else {
        return;
    };
    if stderr && !text.contains('\x1b') {
        session.log.push(&format!("\x1b[31m{text}\x1b[0m"));
    } else {
        session.log.push(text);
    }
}

pub fn finished(app: &mut App, op: OpId, result: &Result<Option<String>, String>) -> bool {
    let Some(session) = app.pages.containers.terminal.sessions.values_mut().find(|s| s.active_op == Some(op)) else {
        return false;
    };
    session.active_op = None;
    if !session.log.is_empty() && !session.log.has_trailing_newline() {
        session.log.push("\n");
    }
    match result {
        Ok(Some(detail)) if !detail.is_empty() => {
            session.log.push(&format!("\x1b[2m{detail}\x1b[0m\n"));
        }
        Ok(_) => {}
        Err(error) => {
            session.log.push(&format!("\x1b[31m{error}\x1b[0m\n"));
        }
    }
    true
}

pub fn view(app: &App, c: &Container, k: &Kit) -> El {
    let id = c.id.clone();
    let running = c.state == ContainerState::Running;
    let session = app.pages.containers.terminal.sessions.get(&id);
    let busy = session.is_some_and(|s| s.active_op.is_some());
    let has_output = session.is_some_and(|s| !s.log.is_empty());

    let clear_id = id.clone();
    let top_bar = row()
        .key("terminal-toolbar")
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
        .child(if busy {
            widgets::busy(k, "Running command…")
        } else if running {
            widgets::muted(k, "Shell ready · Up/Down for history")
        } else {
            widgets::muted(k, format!("Container is {}", c.state.label().to_lowercase()))
        })
        .child(el().grow(1.0))
        .child(
            IconButton::new(&icons::BROOM)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label("Clear terminal")
                .help("Clear terminal")
                .disabled(!has_output)
                .on_press(move |s: &mut App| {
                    if let Some(session) = s.pages.containers.terminal.sessions.get_mut(&clear_id) {
                        session.log.clear();
                    }
                })
                .build(k)
                .key("terminal-clear"),
        );

    let mut content = col().key("terminal-tab").w_full().h_full().min_h(0.0).child(top_bar);

    if !running {
        let mut notice = Callout::new().variant(CalloutVariant::Warning).title("Container isn't running").description(format!(
            "Commands need a running container (currently {}). Start it to run commands.",
            c.state.label().to_lowercase()
        ));
        if matches!(c.state, ContainerState::Exited | ContainerState::Created) {
            let start_id = id.clone();
            notice = notice.action(
                Button::new("Start")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .leading_with(|ink| icon(&icons::PLAY, 13.0).color(ink))
                    .on_press(move |s: &mut App| act(s, &start_id, Action::Start))
                    .build(k)
                    .key("terminal-start"),
            );
        } else if c.state == ContainerState::Paused {
            let resume_id = id.clone();
            notice = notice.action(
                Button::new("Resume")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .leading_with(|ink| icon(&icons::PLAY, 13.0).color(ink))
                    .on_press(move |s: &mut App| act(s, &resume_id, Action::Unpause))
                    .build(k)
                    .key("terminal-resume"),
            );
        }
        content = content.child(row().key("terminal-stopped-banner").w_full().px(10.0).pt(10.0).child(notice.build(k)));
    }

    let output = if !has_output {
        if running {
            widgets::empty(k, &icons::CONSOLE, "Run a command", "Type a command below and press Enter.", None)
        } else {
            widgets::empty(k, &icons::CONSOLE, "No output yet", "Start the container to run shell commands inside it.", None)
        }
    } else {
        let log_id = id.clone();
        thread_local!(static NOTHING: &'static AnsiLog = Box::leak(Box::default()));
        LogView::new(move |s: &App| {
            s.pages.containers.terminal.sessions.get(&log_id).map_or_else(|| NOTHING.with(|n| *n), |sess| &sess.log)
        })
        .stick_bottom(true)
        .wrap(true)
        .selectable(true)
        .plain()
        .scroll_bar()
        .build(app, k)
        .key("container-terminal-log")
    };
    content = content.child(output.grow(1.0).min_h(0.0).w_full());

    let empty_edit = TextEdit::new("");
    let edit = session.map_or(&empty_edit, |s| &s.input);
    let can_submit = !busy && !edit.text.trim().is_empty();
    let edit_id = id.clone();
    let key_id = id.clone();
    let submit_id = id.clone();
    let btn_id = id.clone();

    let input = TextInput::new(edit)
        .label("Shell command")
        .placeholder(if running { "Run a command…" } else { "Container isn't running" })
        .width(None)
        .disabled(busy)
        .on_edit_opt(move |s: &mut App| Some(&mut s.pages.containers.terminal.ensure(&edit_id).input))
        .on_key(move |s: &mut App, ev, _| match ev.key {
            Key::Up if !ev.mods.ctrl && !ev.mods.cmd && !ev.mods.alt => s.pages.containers.terminal.ensure(&key_id).history_up(),
            Key::Down if !ev.mods.ctrl && !ev.mods.cmd && !ev.mods.alt => s.pages.containers.terminal.ensure(&key_id).history_down(),
            _ => false,
        })
        .on_submit(move |s: &mut App, _| run_command(s, &submit_id))
        .build(k)
        .key("terminal-input");

    let run_btn = IconButton::new(&icons::PLAY)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .label("Run command")
        .help("Run command")
        .disabled(!can_submit)
        .on_press(move |s: &mut App| run_command(s, &btn_id))
        .build(k)
        .key("terminal-run");

    let input_bar = row()
        .key("terminal-input-bar")
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .fill(k.c.layer_01)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(text("$").font(k.ty.mono).color(k.c.text_muted))
        .child(input.grow(1.0).min_w(0.0))
        .child(run_btn);

    content.child(input_bar)
}
