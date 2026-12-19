//! Container logs tab: search with match navigation, wrap, timestamps, follow, clear, and save.

use std::fs;

use innovate_core::docker::Container;
use innovate_core::{LogSource, NoticeLevel};
use rune::{El, FileDialogOptions, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{
    AnsiLog, AnsiMatch, Button, ButtonVariant, ControlSize, FindBar, FindBarAppearance, FindBarStatusPlacement, IconButton,
    IconButtonVariant, Kit, LogView,
};

use crate::app::App;
use crate::console::ConsoleFilter;
use crate::icons;
use crate::ui::widgets;

pub struct LogsState {
    pub query: TextEdit,
    pub matches: Vec<AnsiMatch>,
    pub active: Option<usize>,
    /// `None` uses `settings.wrap_logs`; `Some(on)` overrides for this view.
    pub wrap: Option<bool>,
    pub timestamps: bool,
    pub follow: bool,
    pub at_bottom: bool,
    last_container: Option<String>,
}

impl Default for LogsState {
    fn default() -> Self {
        Self {
            query: TextEdit::new(""),
            matches: Vec::new(),
            active: None,
            wrap: None,
            timestamps: false,
            follow: true,
            at_bottom: true,
            last_container: None,
        }
    }
}

impl LogsState {
    pub fn is_wrapped(&self, default_wrap: bool) -> bool {
        self.wrap.unwrap_or(default_wrap)
    }

    pub fn active_match_at(&self) -> Option<(usize, usize)> {
        let idx = self.active?;
        let m = self.matches.get(idx)?;
        Some((m.line, m.range.start))
    }

    pub fn step_match(&mut self, forward: bool, log: &AnsiLog) -> Option<String> {
        let total = self.matches.len();
        if total == 0 {
            self.active = None;
            return None;
        }
        let next = match self.active {
            Some(cur) if forward => (cur + 1) % total,
            Some(cur) => (cur + total - 1) % total,
            None if forward => 0,
            None => total - 1,
        };
        self.active = Some(next);
        self.follow = false;
        log.row_key(self.matches[next].line)
    }

    pub fn on_at_bottom(&mut self, at_bottom: bool) {
        self.at_bottom = at_bottom;
        if !at_bottom && self.follow {
            self.follow = false;
        }
    }

    pub fn jump_to_end(&mut self, tx: &mut Tx) {
        self.follow = true;
        self.at_bottom = true;
        tx.scroll_to_bottom("container-log/scroll");
        tx.scroll_to_bottom("container-log/scroll-scroll-area/viewport");
    }
}

pub fn sync(app: &mut App) {
    let open = app.pages.containers.open.clone();
    let logs = &mut app.pages.containers.logs;
    if logs.last_container != open {
        logs.last_container.clone_from(&open);
        logs.query.replace_text_recorded("");
        logs.matches.clear();
        logs.active = None;
        logs.follow = true;
        logs.at_bottom = true;
    }
    let Some(id) = open else { return };
    let timestamps = logs.timestamps;
    let query = logs.query.text.clone();
    let source = LogSource::Container(id);
    if let Some(console) = app.consoles.get_mut(&source) {
        console.set_filter(ConsoleFilter { resource: None, query: String::new(), timestamps });
        let matches = console.log().find_matches(&query, false);
        let logs = &mut app.pages.containers.logs;
        logs.matches = matches;
        if logs.matches.is_empty() {
            logs.active = None;
        } else {
            logs.active = Some(logs.active.map_or(0, |i| i.min(logs.matches.len() - 1)));
        }
    } else {
        let logs = &mut app.pages.containers.logs;
        logs.matches.clear();
        logs.active = None;
    }
}

pub fn view(app: &App, c: &Container, k: &Kit) -> El {
    let logs = &app.pages.containers.logs;
    let source = LogSource::Container(c.id.clone());
    let has_lines = app.consoles.get(&source).is_some_and(|console| !console.lines().is_empty());
    let wrap = logs.is_wrapped(app.settings.wrap_logs);

    let find_source = source.clone();
    let step_source = source.clone();
    let find = FindBar::new(&logs.query)
        .appearance(FindBarAppearance::Inline)
        .status_placement(FindBarStatusPlacement::Beside)
        .control_size(ControlSize::Small)
        .placeholder("Search logs")
        .label("Search container logs")
        .matches(logs.active, logs.matches.len())
        .on_edit(|s: &mut App| &mut s.pages.containers.logs.query)
        .on_change(move |s: &mut App, tx: &mut Tx| {
            s.pages.containers.logs.active = None;
            s.changed();
            if let Some(console) = s.consoles.get(&find_source)
                && let Some(first) = s.pages.containers.logs.matches.first()
                && let Some(row_key) = console.log().row_key(first.line)
            {
                s.pages.containers.logs.follow = false;
                tx.scroll_into_view_in("container-log", row_key);
            }
        })
        .on_step(move |s: &mut App, forward, tx: &mut Tx| {
            let row_key = s.consoles.get(&step_source).and_then(|console| s.pages.containers.logs.step_match(forward, console.log()));
            if let Some(row_key) = row_key {
                tx.scroll_into_view_in("container-log", row_key);
            }
        })
        .on_close(|s: &mut App, _| {
            if !s.pages.containers.logs.query.text.is_empty() {
                s.pages.containers.logs.query.replace_text_recorded("");
                s.changed();
            }
        })
        .build(k)
        .key("logs-find");

    let clear_source = source.clone();
    let save_source = source.clone();
    let save_name = format!("{}-logs.txt", c.name);
    let controls = row()
        .key("logs-toolbar")
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(4.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
        .child(
            IconButton::new(&icons::WRAP)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label("Wrap lines")
                .help("Wrap lines")
                .pressed(wrap)
                .on_press(|s: &mut App| {
                    let next = !s.pages.containers.logs.is_wrapped(s.settings.wrap_logs);
                    s.pages.containers.logs.wrap = Some(next);
                })
                .build(k)
                .key("logs-wrap"),
        )
        .child(
            IconButton::new(&icons::CLOCK)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label("Show timestamps")
                .help("Show timestamps")
                .pressed(logs.timestamps)
                .on_press(|s: &mut App| {
                    s.pages.containers.logs.timestamps = !s.pages.containers.logs.timestamps;
                    s.changed();
                })
                .build(k)
                .key("logs-timestamps"),
        )
        .child(
            Button::new("Follow")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .pressed(logs.follow)
                .leading_with(|ink| icon(&icons::PIN, 13.0).color(ink))
                .help("Follow new output")
                .on_press(|s: &mut App, tx: &mut Tx| {
                    if s.pages.containers.logs.follow {
                        s.pages.containers.logs.follow = false;
                    } else {
                        s.pages.containers.logs.jump_to_end(tx);
                    }
                })
                .build(k)
                .key("logs-follow"),
        )
        .child(el().grow(1.0))
        .child(
            IconButton::new(&icons::BROOM)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label("Clear logs")
                .help("Clear logs")
                .disabled(!has_lines)
                .on_press(move |s: &mut App| {
                    if let Some(console) = s.consoles.get_mut(&clear_source) {
                        console.clear();
                    }
                    s.changed();
                })
                .build(k)
                .key("logs-clear"),
        )
        .child(
            IconButton::new(&icons::DOWNLOAD)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label("Save logs")
                .help("Save logs to file")
                .disabled(!has_lines)
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    let Some(text) = s.consoles.get(&save_source).map(|c| c.log().plain_text()) else { return };
                    let mut opts = FileDialogOptions::new().filter("Log files", &["log", "txt"]);
                    opts.title = "Save container logs".into();
                    opts.file_name = Some(save_name.clone());
                    tx.save_file(opts, move |s: &mut App, result, _| match result {
                        Ok(Some(path)) => match fs::write(&path, &text) {
                            Ok(()) => s.notify(NoticeLevel::Success, "Saved logs", Some(path.display().to_string())),
                            Err(err) => s.notify(NoticeLevel::Error, "Couldn't save logs", Some(err.to_string())),
                        },
                        Ok(None) => {}
                        Err(err) => s.notify(NoticeLevel::Error, "Couldn't open save dialog", Some(err.to_string())),
                    });
                })
                .build(k)
                .key("logs-save"),
        );

    let body = if !has_lines {
        widgets::empty(k, &icons::CONSOLE, "No output yet", "Lines show here as the container writes them.", None)
    } else {
        thread_local!(static NOTHING: &'static AnsiLog = Box::leak(Box::default()));
        let log_view = LogView::new(move |s: &App| s.consoles.get(&source).map_or_else(|| NOTHING.with(|n| *n), |console| console.log()))
            .stick_bottom(logs.follow)
            .wrap(wrap)
            .selectable(true)
            .plain()
            .search_query(logs.query.text.clone())
            .active_match_at(logs.active_match_at())
            .scroll_bar()
            .on_at_bottom(|s: &mut App, at_bottom| {
                s.pages.containers.logs.on_at_bottom(at_bottom);
            })
            .build(app, k)
            .key("container-log");

        let mut content = col().w_full().h_full().min_h(0.0).child(log_view.grow(1.0).min_h(0.0));
        if !logs.follow || !logs.at_bottom {
            let jump = row()
                .key("logs-jump-bar")
                .w_full()
                .px(10.0)
                .py(6.0)
                .gap(8.0)
                .center_y()
                .fill(k.c.layer_01)
                .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
                .child(text("Follow paused").font(k.ty.small).color(k.c.text_muted).grow(1.0))
                .child(
                    Button::new("Jump to end")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .leading_with(|ink| icon(&icons::ARROW_DOWN, 13.0).color(ink))
                        .on_press(|s: &mut App, tx: &mut Tx| s.pages.containers.logs.jump_to_end(tx))
                        .build(k)
                        .key("logs-jump-end"),
                );
            content = content.child(jump);
        }
        content
    };

    col().key("logs-tab").w_full().h_full().min_h(0.0).child(find).child(controls).child(body.grow(1.0).min_h(0.0).w_full())
}
