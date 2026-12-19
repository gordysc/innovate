//! Container inspect tab: environment variables (masked until revealed), labels, and searchable raw JSON.

use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use innovate_core::docker::Container;
use rune::{El, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{AnsiLog, AnsiMatch, Button, ButtonVariant, ControlSize, FindBar, FindBarAppearance, FindBarStatusPlacement, Kit, LogView};

use crate::app::{App, Docker};
use crate::icons;
use crate::ui::widgets;

/// Stands in for a hidden value.
const MASK: &str = "••••••••";

pub struct InspectState {
    /// Environment variable keys revealed individually.
    pub revealed: BTreeSet<String>,
    pub reveal_all: bool,
    pub json_query: TextEdit,
    pub json_matches: Vec<AnsiMatch>,
    pub json_active: Option<usize>,
    pub json_log: AnsiLog,
    json_fingerprint: Option<(String, u64)>,
    last_container: Option<String>,
}

impl Default for InspectState {
    fn default() -> Self {
        Self {
            revealed: BTreeSet::new(),
            reveal_all: false,
            json_query: TextEdit::new(""),
            json_matches: Vec::new(),
            json_active: None,
            json_log: AnsiLog::new(),
            json_fingerprint: None,
            last_container: None,
        }
    }
}

impl InspectState {
    pub fn is_revealed(&self, key: &str) -> bool {
        self.reveal_all || self.revealed.contains(key)
    }

    pub fn toggle_key(&mut self, key: &str) {
        if self.reveal_all {
            // Nothing is listed one by one while all show, so hiding one hides all.
            self.reveal_all = false;
            self.revealed.clear();
        } else if !self.revealed.remove(key) {
            self.revealed.insert(key.to_owned());
        }
    }

    pub fn toggle_all(&mut self) {
        self.reveal_all = !self.reveal_all;
        if !self.reveal_all {
            self.revealed.clear();
        }
    }

    pub fn step_match(&mut self, forward: bool) -> Option<String> {
        let total = self.json_matches.len();
        if total == 0 {
            self.json_active = None;
            return None;
        }
        let next = match self.json_active {
            Some(cur) if forward => (cur + 1) % total,
            Some(cur) => (cur + total - 1) % total,
            None if forward => 0,
            None => total - 1,
        };
        self.json_active = Some(next);
        self.json_log.row_key(self.json_matches[next].line)
    }

    pub fn active_match_at(&self) -> Option<(usize, usize)> {
        let idx = self.json_active?;
        let m = self.json_matches.get(idx)?;
        Some((m.line, m.range.start))
    }
}

pub fn sync(state: &mut InspectState, open: Option<&str>, docker: &Docker) {
    if state.last_container.as_deref() != open {
        state.last_container = open.map(str::to_owned);
        state.revealed.clear();
        state.reveal_all = false;
        state.json_query.replace_text_recorded("");
        state.json_matches.clear();
        state.json_active = None;
        state.json_log.clear();
        state.json_fingerprint = None;
    }

    let Some(id) = open else { return };
    if let Some(details) = docker.details(id) {
        let mut hasher = DefaultHasher::new();
        details.raw_json.hash(&mut hasher);
        state.reveal_all.hash(&mut hasher);
        let fp = (id.to_owned(), hasher.finish());
        if state.json_fingerprint.as_ref() != Some(&fp) {
            state.json_log = if state.reveal_all {
                AnsiLog::parse(&details.raw_json)
            } else {
                AnsiLog::parse(&mask_env(&details.raw_json, &details.env))
            };
            state.json_fingerprint = Some(fp);
        }
    } else if state.json_fingerprint.is_some() {
        state.json_log.clear();
        state.json_fingerprint = None;
    }

    let query = state.json_query.text.as_str();
    state.json_matches = state.json_log.find_matches(query, false);
    if state.json_matches.is_empty() {
        state.json_active = None;
    } else {
        state.json_active = Some(state.json_active.map_or(0, |i| i.min(state.json_matches.len() - 1)));
    }
}

/// Hides environment values in the raw JSON, so it shows no more than the list above it does.
fn mask_env(raw_json: &str, env: &[(String, String)]) -> String {
    env.iter().filter(|(_, value)| !value.is_empty()).fold(raw_json.to_owned(), |json, (key, value)| {
        let quoted = |value: &str| serde_json::Value::from(format!("{key}={value}")).to_string();
        json.replace(&quoted(value), &quoted(MASK))
    })
}

pub fn view(app: &App, c: &Container, k: &Kit) -> El {
    let inspect = &app.pages.containers.inspect;
    let details = app.docker.details(&c.id);

    let env_section = {
        let mut head = row().w_full().center_y().gap(8.0);
        let title = match details {
            Some(d) => format!("Environment ({})", d.env.len()),
            None => "Environment".to_owned(),
        };
        head = head.child(widgets::heading(k, title)).child(el().grow(1.0));
        if details.is_some_and(|d| !d.env.is_empty()) {
            let all_shown = inspect.reveal_all;
            let glyph = if all_shown { &icons::EYE_OFF } else { &icons::EYE };
            let label = if all_shown { "Hide all" } else { "Reveal all" };
            head = head.child(
                Button::new(label)
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .leading_with(move |ink| icon(glyph, 13.0).color(ink))
                    .on_press(|s: &mut App| {
                        s.pages.containers.inspect.toggle_all();
                        s.changed();
                    })
                    .build(k)
                    .key("env-reveal-all"),
            );
        }

        let body = match details {
            None => widgets::busy(k, "Loading environment…"),
            Some(d) if d.env.is_empty() => widgets::muted(k, "No environment variables"),
            Some(d) => {
                let mut list = widgets::card(k).w_full();
                for (i, (key, value)) in d.env.iter().enumerate() {
                    let revealed = inspect.is_revealed(key);
                    let row_el = env_row(key, value, revealed, i > 0, k);
                    list = list.child(row_el);
                }
                list
            }
        };
        col().key("inspect-env").w_full().gap(8.0).child(head).child(body)
    };

    let labels_section = {
        let title = format!("Labels ({})", c.labels.len());
        let body = if c.labels.is_empty() {
            widgets::muted(k, "No labels")
        } else {
            let mut list = widgets::card(k).w_full();
            for (i, (key, value)) in c.labels.iter().enumerate() {
                list = list.child(label_row(key, value, i > 0, k));
            }
            list
        };
        widgets::section(k, &title, body).key("inspect-labels")
    };

    let json_section = {
        let mut head = row().w_full().center_y().gap(8.0).child(widgets::heading(k, "Raw JSON")).child(el().grow(1.0));
        if let Some(d) = details
            && !d.raw_json.is_empty()
        {
            head = head.child(
                Button::new("Copy JSON")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .leading_with(|ink| icon(&icons::COPY, 13.0).color(ink))
                    .on_press(move |s: &mut App, tx: &mut Tx| {
                        // What's on screen, so hidden values aren't copied either.
                        let shown = s.pages.containers.inspect.json_log.plain_text();
                        s.copy(shown, "container JSON", tx);
                    })
                    .build(k)
                    .key("copy-raw-json"),
            );
        }

        let body = match details {
            None => widgets::busy(k, "Loading inspect JSON…"),
            Some(d) if d.raw_json.is_empty() => widgets::muted(k, "No inspect data available"),
            Some(_) => {
                let find = FindBar::new(&inspect.json_query)
                    .appearance(FindBarAppearance::Inline)
                    .status_placement(FindBarStatusPlacement::Beside)
                    .control_size(ControlSize::Small)
                    .placeholder("Search JSON")
                    .label("Search raw JSON")
                    .matches(inspect.json_active, inspect.json_matches.len())
                    .on_edit(|s: &mut App| &mut s.pages.containers.inspect.json_query)
                    .on_change(|s: &mut App, tx: &mut Tx| {
                        s.pages.containers.inspect.json_active = None;
                        s.changed();
                        if let Some(row_key) = s
                            .pages
                            .containers
                            .inspect
                            .json_matches
                            .first()
                            .and_then(|m| s.pages.containers.inspect.json_log.row_key(m.line))
                        {
                            tx.scroll_into_view_in("inspect-json", row_key);
                        }
                    })
                    .on_step(|s: &mut App, forward, tx: &mut Tx| {
                        if let Some(row_key) = s.pages.containers.inspect.step_match(forward) {
                            tx.scroll_into_view_in("inspect-json", row_key);
                        }
                    })
                    .on_close(|s: &mut App, _| {
                        if !s.pages.containers.inspect.json_query.text.is_empty() {
                            s.pages.containers.inspect.json_query.replace_text_recorded("");
                            s.changed();
                        }
                    })
                    .build(k)
                    .key("inspect-json-find");

                let log = LogView::new(|s: &App| &s.pages.containers.inspect.json_log)
                    .line_numbers(true)
                    .wrap(true)
                    .selectable(true)
                    .plain()
                    .search_query(inspect.json_query.text.clone())
                    .active_match_at(inspect.active_match_at())
                    .height(280.0)
                    .scroll_bar()
                    .build(app, k)
                    .key("inspect-json");

                widgets::card(k).w_full().clip_rounded(k.radius.lg).child(find).child(log)
            }
        };

        col().key("inspect-json-section").w_full().gap(8.0).child(head).child(body)
    };

    widgets::inspector_body(k, "container-inspect", [env_section, labels_section, json_section])
}

fn env_row(key: &str, value: &str, revealed: bool, border_top: bool, k: &Kit) -> El {
    let toggle_key = key.to_owned();
    let copy_key = key.to_owned();
    let copy_val = value.to_owned();
    let (eye_icon, eye_help) = if revealed { (&icons::EYE_OFF, "Hide value") } else { (&icons::EYE, "Reveal value") };
    let val_el = if revealed {
        let shown = if value.is_empty() { "(empty)".to_owned() } else { value.to_owned() };
        let color = if value.is_empty() { k.c.text_muted } else { k.c.text_base };
        text(shown).font(k.ty.mono).color(color).wrap_anywhere().selectable(!value.is_empty())
    } else {
        text(MASK).font(k.ty.mono).color(k.c.text_muted)
    };

    let mut r = row()
        .key(format!("env-{key}"))
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(8.0)
        .items_start()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(key.to_owned()).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().selectable(true))
                .child(val_el),
        )
        .child(
            row()
                .gap(2.0)
                .center_y()
                .child(
                    widgets::icon_button(k, eye_icon, eye_help, move |s: &mut App| {
                        s.pages.containers.inspect.toggle_key(&toggle_key);
                        s.changed();
                    })
                    .key(format!("env-reveal-{key}")),
                )
                .child(
                    widgets::icon_button(k, &icons::COPY, "Copy value", move |s: &mut App, tx: &mut Tx| {
                        s.copy(copy_val.clone(), &copy_key, tx);
                    })
                    .key(format!("env-copy-{key}")),
                ),
        );
    if border_top {
        r = r.border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak);
    }
    r
}

fn label_row(key: &str, value: &str, border_top: bool, k: &Kit) -> El {
    let copy_val = value.to_owned();
    let copy_label = key.to_owned();
    let mut r = row()
        .key(format!("label-{key}"))
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(8.0)
        .items_start()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(key.to_owned()).font(k.ty.small).color(k.c.text_muted).wrap_anywhere().selectable(true))
                .child(text(value.to_owned()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true)),
        )
        .child(
            widgets::icon_button(k, &icons::COPY, "Copy label value", move |s: &mut App, tx: &mut Tx| {
                s.copy(copy_val.clone(), &copy_label, tx);
            })
            .key(format!("label-copy-{key}")),
        );
    if border_top {
        r = r.border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_json_hides_environment_values() {
        let env = [("PASSWORD".to_owned(), "a\"b=c".to_owned()), ("EMPTY".to_owned(), String::new())];
        let raw = r#"{"Env": ["PASSWORD=a\"b=c", "EMPTY="], "Cmd": ["run"]}"#;
        assert_eq!(mask_env(raw, &env), r#"{"Env": ["PASSWORD=••••••••", "EMPTY="], "Cmd": ["run"]}"#);
    }
}
