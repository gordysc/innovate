//! The command palette: type to go anywhere or do anything.

use std::ops::Range;

use innovate_core::aspire::{AppHostState, ResourceCommand};
use innovate_core::docker::ContainerState;
use innovate_core::settings::Appearance;
use innovate_core::{AspireCommand, DockerCommand, format};
use rune::{El, Icon, Key, KeyEvent, Span, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Dialog, Keybind, KeybindVariant, Kit, TextInput};

use super::Ui;
use super::widgets;
use crate::app::{App, Route};
use crate::icons;
use crate::pages::overview::jump;
use crate::pages::{containers, images, networks, resources, volumes};
use crate::theme;

const MAX_RECENT: usize = 20;
const MAX_VISIBLE: usize = 40;

#[derive(Default)]
pub struct Palette {
    pub query: TextEdit,
    open: bool,
    /// Where the highlight is, and the entry it's on. Lists change while the palette is open, so
    /// the entry decides and the index is only for when that entry goes away.
    selected: usize,
    selected_id: Option<String>,
    recent: Vec<String>,
}

impl Palette {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, tx: &mut Tx) {
        self.open = true;
        self.select_first();
        self.query.replace_text_recorded("");
        tx.focus_when_shown_in("palette-input", "input", false);
    }

    /// Opens the palette with pre-filled text, for scenes and tests without a `Tx`.
    pub fn open_with(&mut self, query: &str) {
        self.open = true;
        self.select_first();
        self.query.replace_text_recorded(query);
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn toggle(&mut self, tx: &mut Tx) {
        if self.open { self.close() } else { self.open(tx) }
    }

    pub fn record_recent(&mut self, id: &str) {
        self.recent.retain(|existing| existing != id);
        self.recent.insert(0, id.to_owned());
        self.recent.truncate(MAX_RECENT);
    }

    pub fn recent(&self) -> &[String] {
        &self.recent
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    fn select_first(&mut self) {
        self.selected = 0;
        self.selected_id = None;
    }

    /// The highlighted row of `ranked`: the same answer for drawing, moving and running.
    fn highlighted(&self, catalog: &[Entry], ranked: &[Ranked]) -> usize {
        let kept = self.selected_id.as_ref().and_then(|id| ranked.iter().position(|hit| &catalog[hit.index].id == id));
        kept.unwrap_or_else(|| self.selected.min(ranked.len().saturating_sub(1)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Page,
    AppHost,
    Resource,
    Container,
    Image,
    Volume,
    Network,
    Action,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Self::Page => "Page",
            Self::AppHost => "AppHost",
            Self::Resource => "Resource",
            Self::Container => "Container",
            Self::Image => "Image",
            Self::Volume => "Volume",
            Self::Network => "Network",
            Self::Action => "Action",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Navigate(Route),
    SelectAppHost(String),
    StartAppHost(String),
    StopAppHost(String),
    RestartAppHost(String),
    ExportAppHost(String),
    OpenResource(String),
    ResourceCommand(String, ResourceCommand),
    OpenContainer(String),
    ContainerAction(String, containers::Action),
    OpenImage(String),
    OpenVolume(String),
    OpenNetwork(String),
    OpenUrl(String),
    SetAppearance(Appearance),
    RefreshAll,
    RunDoctor,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub category: Category,
    pub title: String,
    pub subtitle: String,
    pub keywords: String,
    pub icon: &'static Icon,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub score: i32,
    pub ranges: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ranked {
    pub index: usize,
    pub score: i32,
    pub recent: bool,
    pub title_ranges: Vec<Range<usize>>,
    pub subtitle_ranges: Vec<Range<usize>>,
}

/// Fuzzy-matches `query` against `text`, returning a score and merged UTF-8 byte ranges for the
/// matched letters in `text`. Fast-rejects non-subsequences with zero heap allocations.
pub fn fuzzy_match(query: &str, text: &str) -> Option<FuzzyMatch> {
    let query = query.trim();
    if query.is_empty() {
        return Some(FuzzyMatch { score: 0, ranges: Vec::new() });
    }
    if query.is_ascii() && text.is_ascii() {
        let q: Vec<u8> = query.bytes().map(|b| b.to_ascii_lowercase()).collect();
        return fuzzy_match_ascii(&q, query.as_bytes(), text.as_bytes());
    }
    let q_lower: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let q_raw: Vec<char> = query.chars().collect();
    fuzzy_match_unicode(&q_lower, &q_raw, text)
}

fn is_ascii_subsequence(q_lower: &[u8], text: &[u8]) -> bool {
    let mut qi = 0;
    for &b in text {
        if b.to_ascii_lowercase() == q_lower[qi] {
            qi += 1;
            if qi == q_lower.len() {
                return true;
            }
        }
    }
    false
}

fn is_boundary_byte(prev: Option<u8>, cur: u8) -> bool {
    match prev {
        None => true,
        Some(p) => {
            matches!(p, b'/' | b'-' | b'_' | b'.' | b':' | b' ' | b'\\')
                || (p.is_ascii_lowercase() && cur.is_ascii_uppercase())
                || (p.is_ascii_alphabetic() && cur.is_ascii_digit())
        }
    }
}

fn fuzzy_match_ascii(q_lower: &[u8], q_raw: &[u8], text: &[u8]) -> Option<FuzzyMatch> {
    if q_lower.is_empty() {
        return Some(FuzzyMatch { score: 0, ranges: Vec::new() });
    }
    if q_lower.len() > text.len() || !is_ascii_subsequence(q_lower, text) {
        return None;
    }

    let (mut score, indices) = if q_lower.len() <= 48 && text.len() <= 256 {
        score_dp_ascii(q_lower, q_raw, text)
    } else {
        score_greedy_ascii(q_lower, q_raw, text)
    };

    // Bonus for exact or prefix matches.
    if text.len() == q_lower.len() {
        score += 100;
    } else if indices.first() == Some(&0) && indices.last() == Some(&(q_lower.len() - 1)) {
        score += 40;
    }
    let excess = text.len().saturating_sub(q_lower.len()).min(40) as i32;
    score -= excess;

    let ranges = merge_byte_indices(&indices);
    Some(FuzzyMatch { score, ranges })
}

fn score_dp_ascii(q_lower: &[u8], q_raw: &[u8], text: &[u8]) -> (i32, Vec<usize>) {
    const NEG: i32 = i32::MIN / 4;
    let m = q_lower.len();
    let n = text.len();
    let mut best_match = vec![NEG; m * n];
    let mut best_any = vec![NEG; m * n];
    let mut prev_pos = vec![u16::MAX; m * n];

    for (qi, &qc) in q_lower.iter().enumerate() {
        let q_orig = q_raw.get(qi).copied().unwrap_or(qc);
        let row_off = qi * n;
        let prev_row = if qi > 0 { (qi - 1) * n } else { 0 };
        let mut running = NEG;

        for ti in qi..n {
            let tc = text[ti];
            let mut m_score = NEG;
            if tc.to_ascii_lowercase() == qc {
                let mut bonus = 10;
                if ti == 0 {
                    bonus += 24;
                } else if is_boundary_byte(Some(text[ti - 1]), tc) {
                    bonus += 18;
                }
                if tc == q_orig {
                    bonus += 2;
                }

                if qi == 0 {
                    let lead_penalty = (ti.min(12)) as i32;
                    m_score = bonus - lead_penalty;
                } else {
                    // Option 1: consecutive from (qi - 1, ti - 1).
                    let consec = best_match[prev_row + ti - 1];
                    let consec_score = if consec > NEG / 2 { consec + bonus + 16 } else { NEG };
                    // Option 2: non-consecutive from best_any at (qi - 1, ti - 1).
                    let gap = best_any[prev_row + ti - 1];
                    let gap_score = if gap > NEG / 2 { gap + bonus - 1 } else { NEG };
                    if consec_score >= gap_score {
                        m_score = consec_score;
                        prev_pos[row_off + ti] = (ti - 1) as u16;
                    } else {
                        m_score = gap_score;
                        prev_pos[row_off + ti] = u16::MAX - 1;
                    }
                }
            }
            best_match[row_off + ti] = m_score;
            let carry = if running > NEG / 2 { running - 1 } else { NEG };
            running = m_score.max(carry);
            best_any[row_off + ti] = running;
        }
    }

    // Backtrack from best ending index in the last row.
    let last_row = (m - 1) * n;
    let mut end_ti = m - 1;
    let mut best = NEG;
    for ti in (m - 1)..n {
        if best_match[last_row + ti] > best {
            best = best_match[last_row + ti];
            end_ti = ti;
        }
    }

    let mut indices = vec![0; m];
    let mut cur_ti = end_ti;
    for qi in (0..m).rev() {
        indices[qi] = cur_ti;
        if qi == 0 {
            break;
        }
        let tag = prev_pos[qi * n + cur_ti];
        if tag < u16::MAX - 1 {
            cur_ti = tag as usize;
        } else {
            // Find the position < cur_ti in row qi - 1 that gave best_any[qi - 1, cur_ti - 1].
            let prev_row = (qi - 1) * n;
            let mut pick = qi - 1;
            let mut pick_val = NEG;
            for tj in (qi - 1)..cur_ti {
                let v = best_match[prev_row + tj] - (cur_ti - 1 - tj) as i32;
                if v > pick_val {
                    pick_val = v;
                    pick = tj;
                }
            }
            cur_ti = pick;
        }
    }

    (best, indices)
}

fn score_greedy_ascii(q_lower: &[u8], q_raw: &[u8], text: &[u8]) -> (i32, Vec<usize>) {
    let mut indices = Vec::with_capacity(q_lower.len());
    let mut score = 0_i32;
    let mut qi = 0;
    let mut last_match: Option<usize> = None;

    for (ti, &tc) in text.iter().enumerate() {
        if qi >= q_lower.len() {
            break;
        }
        if tc.to_ascii_lowercase() == q_lower[qi] {
            score += 10;
            if ti == 0 {
                score += 24;
            } else if is_boundary_byte(Some(text[ti - 1]), tc) {
                score += 18;
            }
            if last_match == Some(ti.saturating_sub(1)) {
                score += 16;
            }
            if tc == q_raw[qi] {
                score += 2;
            }
            indices.push(ti);
            last_match = Some(ti);
            qi += 1;
        }
    }
    (score, indices)
}

fn fuzzy_match_unicode(q_lower: &[char], q_raw: &[char], text: &str) -> Option<FuzzyMatch> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut score = 0_i32;
    let mut qi = 0;
    let mut prev_char: Option<char> = None;
    let mut prev_matched = false;

    for (byte_idx, ch) in text.char_indices() {
        if qi >= q_lower.len() {
            break;
        }
        let lower = ch.to_lowercase().next().unwrap_or(ch);
        if lower == q_lower[qi] {
            score += 10;
            if byte_idx == 0 {
                score += 24;
            } else if prev_char.is_some_and(|p| matches!(p, '/' | '-' | '_' | '.' | ':' | ' ') || (p.is_lowercase() && ch.is_uppercase())) {
                score += 18;
            }
            if prev_matched {
                score += 16;
            }
            if q_raw.get(qi) == Some(&ch) {
                score += 2;
            }
            let end = byte_idx + ch.len_utf8();
            if let Some(last) = ranges.last_mut().filter(|r| r.end == byte_idx) {
                last.end = end;
            } else {
                ranges.push(byte_idx..end);
            }
            prev_matched = true;
            qi += 1;
        } else {
            prev_matched = false;
        }
        prev_char = Some(ch);
    }

    if qi == q_lower.len() { Some(FuzzyMatch { score, ranges }) } else { None }
}

fn merge_byte_indices(indices: &[usize]) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for &i in indices {
        if let Some(last) = ranges.last_mut().filter(|r| r.end == i) {
            last.end = i + 1;
        } else {
            ranges.push(i..i + 1);
        }
    }
    ranges
}

/// Pure, fast ranking over any slice of palette entries. Empty queries put most-recent items first.
pub fn rank(query: &str, entries: &[Entry], recent: &[String], limit: usize) -> Vec<Ranked> {
    let query = query.trim();
    if query.is_empty() {
        let mut out = Vec::with_capacity(entries.len().min(limit));
        for rec_id in recent {
            if let Some(index) = entries.iter().position(|e| &e.id == rec_id) {
                out.push(Ranked { index, score: 0, recent: true, title_ranges: Vec::new(), subtitle_ranges: Vec::new() });
                if out.len() >= limit {
                    return out;
                }
            }
        }
        for (index, entry) in entries.iter().enumerate() {
            if recent.iter().any(|r| r == &entry.id) {
                continue;
            }
            out.push(Ranked { index, score: 0, recent: false, title_ranges: Vec::new(), subtitle_ranges: Vec::new() });
            if out.len() >= limit {
                break;
            }
        }
        return out;
    }

    let ascii = query.is_ascii();
    let q_lower_bytes: Vec<u8> = if ascii { query.bytes().map(|b| b.to_ascii_lowercase()).collect() } else { Vec::new() };
    let q_raw_bytes = query.as_bytes();
    let tokens: Vec<&str> = query.split_whitespace().collect();
    let multi_word = tokens.len() > 1;

    let mut ranked = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let matched = match_entry(query, ascii, &q_lower_bytes, q_raw_bytes, multi_word, &tokens, entry);
        let Some((mut score, title_ranges, subtitle_ranges)) = matched else { continue };

        let is_recent = recent.iter().any(|r| r == &entry.id);
        if is_recent {
            score += 12;
        }
        // Slight preference for pages and direct objects over secondary actions on close ties.
        score += match entry.category {
            Category::Page => 6,
            Category::AppHost | Category::Resource | Category::Container => 4,
            Category::Image | Category::Volume | Category::Network => 2,
            Category::Action => 0,
        };
        ranked.push(Ranked { index, score, recent: is_recent, title_ranges, subtitle_ranges });
    }

    ranked.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| entries[a.index].title.len().cmp(&entries[b.index].title.len()))
            .then_with(|| entries[a.index].title.cmp(&entries[b.index].title))
    });
    ranked.truncate(limit);
    ranked
}

fn match_entry(
    query: &str,
    ascii: bool,
    q_lower_bytes: &[u8],
    q_raw_bytes: &[u8],
    multi_word: bool,
    tokens: &[&str],
    entry: &Entry,
) -> Option<(i32, Vec<Range<usize>>, Vec<Range<usize>>)> {
    // 1. Direct match on title (strongest).
    let title_hit = if ascii && entry.title.is_ascii() {
        fuzzy_match_ascii(q_lower_bytes, q_raw_bytes, entry.title.as_bytes())
    } else {
        fuzzy_match(query, &entry.title)
    };
    if let Some(m) = title_hit {
        return Some((m.score + 30, m.ranges, Vec::new()));
    }

    // 2. Direct match on subtitle (skip noisy far-apart matches across long subtitles).
    if !entry.subtitle.is_empty() {
        let sub_hit = if ascii && entry.subtitle.is_ascii() {
            fuzzy_match_ascii(q_lower_bytes, q_raw_bytes, entry.subtitle.as_bytes())
        } else {
            fuzzy_match(query, &entry.subtitle)
        };
        if let Some(m) = sub_hit.filter(|m| is_tight_match(query.len(), &m.ranges)) {
            return Some((m.score - 15, Vec::new(), m.ranges));
        }
    }

    // 3. Substring match on individual keyword terms (avoids accidental cross-token hits on hex IDs).
    if !entry.keywords.is_empty() && keyword_matches(&entry.keywords, query) {
        return Some((10, Vec::new(), Vec::new()));
    }

    // 4. Multi-word query: every token must match title, subtitle or a keyword term.
    if multi_word {
        let mut total = 0_i32;
        let mut title_ranges = Vec::new();
        let mut subtitle_ranges = Vec::new();
        for &tok in tokens {
            if let Some(m) = fuzzy_match(tok, &entry.title) {
                total += m.score + 10;
                title_ranges.extend(m.ranges);
            } else if !entry.subtitle.is_empty()
                && let Some(m) = fuzzy_match(tok, &entry.subtitle).filter(|m| is_tight_match(tok.len(), &m.ranges))
            {
                total += m.score - 10;
                subtitle_ranges.extend(m.ranges);
            } else if !entry.keywords.is_empty() && keyword_matches(&entry.keywords, tok) {
                total += 5;
            } else {
                return None;
            }
        }
        return Some((total, merge_ranges(title_ranges), merge_ranges(subtitle_ranges)));
    }

    None
}

/// Rejects sprawling subtitle matches where a short query spans unrelated words far apart.
fn is_tight_match(query_len: usize, ranges: &[Range<usize>]) -> bool {
    let (Some(first), Some(last)) = (ranges.first(), ranges.last()) else { return true };
    let span = last.end.saturating_sub(first.start);
    span <= query_len.saturating_mul(3).max(query_len + 6)
}

fn keyword_matches(keywords: &str, query: &str) -> bool {
    let q = query.to_lowercase();
    keywords.split_whitespace().any(|term| term.to_lowercase().contains(&q))
}

fn merge_ranges(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        if let Some(last) = merged.last_mut().filter(|l| r.start <= l.end) {
            last.end = last.end.max(r.end);
        } else {
            merged.push(r);
        }
    }
    merged
}

/// Builds the full catalog of searchable pages, objects and actions from `app`.
pub fn entries(app: &App) -> Vec<Entry> {
    let mut out = Vec::new();

    // Pages
    for route in Route::ALL {
        out.push(Entry {
            id: format!("page:{route:?}"),
            category: Category::Page,
            title: route.title().to_owned(),
            subtitle: route_subtitle(route).to_owned(),
            keywords: format!("page go navigate {}", route.title()),
            icon: route_icon(route),
            action: Action::Navigate(route),
        });
    }

    // AppHosts and their actions
    for host in &app.aspire.app_hosts {
        let name = host.name().to_owned();
        let state = match host.state {
            AppHostState::Running => "Running",
            AppHostState::Starting => "Starting",
            AppHostState::Stopping => "Stopping",
            AppHostState::Failed => "Failed",
            AppHostState::Stopped => "Stopped",
        };
        out.push(Entry {
            id: format!("apphost:{}", host.path),
            category: Category::AppHost,
            title: name.clone(),
            subtitle: format!("{state} · {}", host.path),
            keywords: format!("apphost aspire project {state}"),
            icon: &icons::PROJECTS,
            action: Action::SelectAppHost(host.path.clone()),
        });
        match host.state {
            AppHostState::Running => {
                out.push(Entry {
                    id: format!("action:stop-apphost:{}", host.path),
                    category: Category::Action,
                    title: format!("Stop {name}"),
                    subtitle: "Aspire AppHost".to_owned(),
                    keywords: format!("apphost stop {name}"),
                    icon: &icons::STOP,
                    action: Action::StopAppHost(host.path.clone()),
                });
                out.push(Entry {
                    id: format!("action:restart-apphost:{}", host.path),
                    category: Category::Action,
                    title: format!("Restart {name}"),
                    subtitle: "Aspire AppHost".to_owned(),
                    keywords: format!("apphost restart {name}"),
                    icon: &icons::RESTART,
                    action: Action::RestartAppHost(host.path.clone()),
                });
                out.push(Entry {
                    id: format!("action:export-apphost:{}", host.path),
                    category: Category::Action,
                    title: format!("Export {name} telemetry"),
                    subtitle: "Zip with logs and environment details".to_owned(),
                    keywords: format!("apphost export telemetry zip logs traces metrics {name}"),
                    icon: &icons::DOWNLOAD,
                    action: Action::ExportAppHost(host.path.clone()),
                });
                if let Some(url) = &host.dashboard_url {
                    out.push(Entry {
                        id: format!("action:dashboard:{}", host.path),
                        category: Category::Action,
                        title: format!("Open {name} dashboard"),
                        subtitle: "Aspire web dashboard".to_owned(),
                        keywords: format!("open url browser dashboard aspire {name}"),
                        icon: &icons::EXTERNAL,
                        action: Action::OpenUrl(url.clone()),
                    });
                }
            }
            AppHostState::Stopped | AppHostState::Failed => {
                out.push(Entry {
                    id: format!("action:start-apphost:{}", host.path),
                    category: Category::Action,
                    title: format!("Start {name}"),
                    subtitle: "Aspire AppHost".to_owned(),
                    keywords: format!("apphost start run {name}"),
                    icon: &icons::PLAY,
                    action: Action::StartAppHost(host.path.clone()),
                });
            }
            AppHostState::Starting | AppHostState::Stopping => {}
        }
    }

    // Aspire resources, their web URLs, and enabled commands
    let selected_path = app.aspire.selected.clone();
    for r in app.aspire.resources.iter().filter(|r| app.settings.show_hidden_resources || !r.hidden) {
        out.push(Entry {
            id: format!("resource:{}", r.name),
            category: Category::Resource,
            title: r.display_name.clone(),
            subtitle: format!("{} · {}", r.kind, r.state),
            keywords: format!("resource aspire {} {} {}", r.name, r.kind, r.source),
            icon: &icons::RESOURCES,
            action: Action::OpenResource(r.name.clone()),
        });
        for url in r.urls.iter().filter(|u| u.is_web()) {
            out.push(Entry {
                id: format!("action:open-url:{}:{}", r.name, url.url),
                category: Category::Action,
                title: format!("Open {}", r.display_name),
                subtitle: url.url.clone(),
                keywords: format!("open url browser {} {}", r.display_name, url.url),
                icon: &icons::EXTERNAL,
                action: Action::OpenUrl(url.url.clone()),
            });
        }
        if selected_path.is_some() {
            for cmd in r.commands.iter().filter(|c| c.enabled) {
                let glyph = match cmd.name.as_str() {
                    "start" => &icons::PLAY,
                    "stop" => &icons::STOP,
                    "restart" => &icons::RESTART,
                    _ => &icons::ARROW_RIGHT,
                };
                out.push(Entry {
                    id: format!("action:resource:{}:{}", r.name, cmd.name),
                    category: Category::Action,
                    title: format!("{} {}", cmd.display_name, r.display_name),
                    subtitle: format!("Aspire resource · {}", r.kind),
                    keywords: format!("resource command {} {} {}", cmd.name, r.display_name, r.name),
                    icon: glyph,
                    action: Action::ResourceCommand(r.name.clone(), cmd.clone()),
                });
            }
        }
    }

    // Docker containers and lifecycle / port actions
    for c in &app.docker.containers {
        let status = theme::container_label(c);
        out.push(Entry {
            id: format!("container:{}", c.id),
            category: Category::Container,
            title: c.name.clone(),
            subtitle: format!("{status} · {}", c.image),
            keywords: format!("container docker {} {}", c.short_id(), c.image),
            icon: &icons::CONTAINERS,
            action: Action::OpenContainer(c.id.clone()),
        });
        match c.state {
            ContainerState::Running | ContainerState::Restarting => {
                out.push(Entry {
                    id: format!("action:stop-container:{}", c.id),
                    category: Category::Action,
                    title: format!("Stop {}", c.name),
                    subtitle: format!("Container · {}", c.image),
                    keywords: format!("stop container {}", c.name),
                    icon: &icons::STOP,
                    action: Action::ContainerAction(c.id.clone(), containers::Action::Stop),
                });
                out.push(Entry {
                    id: format!("action:restart-container:{}", c.id),
                    category: Category::Action,
                    title: format!("Restart {}", c.name),
                    subtitle: format!("Container · {}", c.image),
                    keywords: format!("restart container {}", c.name),
                    icon: &icons::RESTART,
                    action: Action::ContainerAction(c.id.clone(), containers::Action::Restart),
                });
            }
            ContainerState::Created | ContainerState::Exited => {
                out.push(Entry {
                    id: format!("action:start-container:{}", c.id),
                    category: Category::Action,
                    title: format!("Start {}", c.name),
                    subtitle: format!("Container · {}", c.image),
                    keywords: format!("start container {}", c.name),
                    icon: &icons::PLAY,
                    action: Action::ContainerAction(c.id.clone(), containers::Action::Start),
                });
            }
            ContainerState::Paused => {
                out.push(Entry {
                    id: format!("action:resume-container:{}", c.id),
                    category: Category::Action,
                    title: format!("Resume {}", c.name),
                    subtitle: format!("Container · {}", c.image),
                    keywords: format!("unpause resume container {}", c.name),
                    icon: &icons::PLAY,
                    action: Action::ContainerAction(c.id.clone(), containers::Action::Unpause),
                });
                out.push(Entry {
                    id: format!("action:stop-container:{}", c.id),
                    category: Category::Action,
                    title: format!("Stop {}", c.name),
                    subtitle: format!("Container · {}", c.image),
                    keywords: format!("stop container {}", c.name),
                    icon: &icons::STOP,
                    action: Action::ContainerAction(c.id.clone(), containers::Action::Stop),
                });
            }
            ContainerState::Dead | ContainerState::Removing => {}
        }
        if c.state == ContainerState::Running {
            let mut seen_ports = Vec::new();
            for port in c.ports.iter().filter(|p| p.protocol == "tcp") {
                if let Some(host) = port.host_port
                    && !seen_ports.contains(&host)
                {
                    seen_ports.push(host);
                    let url = format!("http://localhost:{host}");
                    out.push(Entry {
                        id: format!("action:open-port:{}:{host}", c.id),
                        category: Category::Action,
                        title: format!("Open {} (:{host})", c.name),
                        subtitle: url.clone(),
                        keywords: format!("open url browser port {} {host}", c.name),
                        icon: &icons::EXTERNAL,
                        action: Action::OpenUrl(url),
                    });
                }
            }
        }
    }

    // Images
    for img in &app.docker.images {
        out.push(Entry {
            id: format!("image:{}", img.id),
            category: Category::Image,
            title: img.display_name().to_owned(),
            subtitle: format!("{} · {}", format::bytes(img.size), format::count(img.containers, "container")),
            keywords: format!("image docker {}", innovate_core::docker::short_id(&img.id)),
            icon: &icons::IMAGES,
            action: Action::OpenImage(img.id.clone()),
        });
    }

    // Volumes
    for vol in app.docker.volumes.iter().filter(|v| app.settings.show_anonymous_volumes || !v.is_anonymous()) {
        let size = vol.size.map(format::bytes).unwrap_or_else(|| vol.driver.clone());
        out.push(Entry {
            id: format!("volume:{}", vol.name),
            category: Category::Volume,
            title: vol.display_name().to_owned(),
            subtitle: format!("{size} · {}", format::count(vol.used_by.len(), "container")),
            keywords: format!("volume docker {} {}", vol.name, vol.driver),
            icon: &icons::VOLUMES,
            action: Action::OpenVolume(vol.name.clone()),
        });
    }

    // Networks
    for net in &app.docker.networks {
        out.push(Entry {
            id: format!("network:{}", net.id),
            category: Category::Network,
            title: net.name.clone(),
            subtitle: format!("{} · {}", net.driver, format::count(net.containers.len(), "container")),
            keywords: format!("network docker {}", net.driver),
            icon: &icons::NETWORKS,
            action: Action::OpenNetwork(net.id.clone()),
        });
    }

    // Appearance & utility actions
    for (appearance, label) in [(Appearance::System, "System"), (Appearance::Light, "Light"), (Appearance::Dark, "Dark")] {
        let active = if app.settings.appearance == appearance { " · Current" } else { "" };
        out.push(Entry {
            id: format!("action:appearance:{appearance:?}"),
            category: Category::Action,
            title: format!("Appearance: {label}"),
            subtitle: format!("Theme{active}"),
            keywords: format!("theme appearance color mode {label}"),
            icon: &icons::SETTINGS,
            action: Action::SetAppearance(appearance),
        });
    }
    out.push(Entry {
        id: "action:refresh".to_owned(),
        category: Category::Action,
        title: "Refresh Docker and Aspire".to_owned(),
        subtitle: "Reload lists and statuses".to_owned(),
        keywords: "refresh reload sync docker aspire".to_owned(),
        icon: &icons::RESTART,
        action: Action::RefreshAll,
    });
    out.push(Entry {
        id: "action:doctor".to_owned(),
        category: Category::Action,
        title: "Run Aspire Doctor".to_owned(),
        subtitle: "Check .NET 11 SDK, Docker and certificates".to_owned(),
        keywords: "aspire doctor check diagnose settings".to_owned(),
        icon: &icons::HEART,
        action: Action::RunDoctor,
    });

    out
}

fn route_icon(route: Route) -> &'static Icon {
    match route {
        Route::Overview => &icons::OVERVIEW,
        Route::Projects => &icons::PROJECTS,
        Route::Resources => &icons::RESOURCES,
        Route::Console => &icons::CONSOLE,
        Route::Logs => &icons::LOGS,
        Route::Traces => &icons::TRACES,
        Route::Metrics => &icons::METRICS,
        Route::Containers => &icons::CONTAINERS,
        Route::Compose => &icons::COMPOSE,
        Route::Images => &icons::IMAGES,
        Route::Volumes => &icons::VOLUMES,
        Route::Networks => &icons::NETWORKS,
        Route::Settings => &icons::SETTINGS,
    }
}

fn route_subtitle(route: Route) -> &'static str {
    match route {
        Route::Overview => "Problems, AppHost and Docker health",
        Route::Projects => "Manage Aspire AppHosts",
        Route::Resources => "Selected AppHost resources",
        Route::Console => "Live console output",
        Route::Logs => "OpenTelemetry structured logs",
        Route::Traces => "Distributed traces",
        Route::Metrics => "OpenTelemetry metrics",
        Route::Containers => "Docker containers",
        Route::Compose => "Docker Compose projects",
        Route::Images => "Local Docker images",
        Route::Volumes => "Docker volumes",
        Route::Networks => "Docker networks",
        Route::Settings => "Preferences, environment and about",
    }
}

pub fn execute(app: &mut App, id: &str, action: &Action, tx: &mut Tx) {
    app.palette.record_recent(id);
    app.palette.close();
    match action {
        Action::Navigate(route) => app.navigate(*route),
        Action::SelectAppHost(path) => jump::app_host(app, path),
        Action::StartAppHost(path) => app.start_app_host(path),
        Action::StopAppHost(path) => app.stop_app_host(path),
        Action::RestartAppHost(path) => app.restart_app_host(path),
        Action::ExportAppHost(path) => app.ask_export_app_host(path),
        Action::OpenResource(name) => resources::show(app, name),
        Action::ResourceCommand(resource, command) => resources::run_command(app, resource, command),
        Action::OpenContainer(id) => containers::show(app, id, containers::Tab::Details),
        Action::ContainerAction(id, act) => containers::act(app, id, *act),
        Action::OpenImage(id) => images::show(app, id),
        Action::OpenVolume(name) => volumes::show(app, name),
        Action::OpenNetwork(id) => networks::show(app, id),
        Action::OpenUrl(url) => app.open_url(url, tx),
        Action::SetAppearance(appearance) => app.set_appearance(*appearance, tx),
        Action::RefreshAll => {
            app.send(DockerCommand::Refresh);
            app.send(AspireCommand::Refresh);
        }
        Action::RunDoctor => {
            app.send(AspireCommand::Doctor);
            app.navigate(Route::Settings);
        }
    }
}

/// Handles Arrows, Enter and Escape while the palette is open.
pub fn on_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !app.palette.open {
        return false;
    }
    match event.key {
        Key::Escape => {
            app.palette.close();
            true
        }
        Key::Down => {
            move_selection(app, tx, |at, count| (at + 1) % count);
            true
        }
        Key::Up => {
            move_selection(app, tx, |at, count| (at + count - 1) % count);
            true
        }
        Key::Enter => {
            let (catalog, ranked) = current_ranked(app);
            if let Some(hit) = ranked.get(app.palette.highlighted(&catalog, &ranked)) {
                let entry = &catalog[hit.index];
                let (id, action) = (entry.id.clone(), entry.action.clone());
                execute(app, &id, &action, tx);
            }
            true
        }
        _ => false,
    }
}

fn move_selection(app: &mut App, tx: &mut Tx, step: impl Fn(usize, usize) -> usize) {
    let (catalog, ranked) = current_ranked(app);
    if ranked.is_empty() {
        return;
    }
    let next = step(app.palette.highlighted(&catalog, &ranked), ranked.len());
    app.palette.selected = next;
    app.palette.selected_id = Some(catalog[ranked[next].index].id.clone());
    tx.scroll_into_view_in("palette-results", format!("palette-row-{next}"));
}

fn current_ranked(app: &App) -> (Vec<Entry>, Vec<Ranked>) {
    let catalog = entries(app);
    let ranked = rank(&app.palette.query.text, &catalog, &app.palette.recent, MAX_VISIBLE);
    (catalog, ranked)
}

// View

pub fn view(app: &App, ui: &mut Ui) {
    if !app.palette.open {
        return;
    }
    let k = ui.k;
    let (catalog, ranked) = current_ranked(app);
    let selected = app.palette.highlighted(&catalog, &ranked);

    let input = TextInput::new(&app.palette.query)
        .plain()
        .leading_icon(&icons::SEARCH)
        .placeholder("Go to a page, resource, container or action…")
        .label("Command palette")
        .width(None)
        .height(46.0)
        .trailing(Keybind::new(&["Esc"]).variant(KeybindVariant::Neutral).build(k))
        .on_edit(|s: &mut App| &mut s.palette.query)
        .on_change(|s: &mut App, _| s.palette.select_first())
        .on_key_preview(on_key)
        .build(k)
        .key("palette-input");

    let search_bar = row().w_full().px(8.0).border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak).child(input);

    let list_body = if ranked.is_empty() {
        col()
            .w_full()
            .h_full()
            .center()
            .padding(24.0)
            .gap(4.0)
            .child(text("No matching commands").font(k.ty.ui_medium).color(k.c.text_base))
            .child(text("Try a shorter name or a different keyword.").font(k.ty.text_small).color(k.c.text_muted))
    } else {
        let query_empty = app.palette.query.text.trim().is_empty();
        let has_recent = query_empty && ranked.iter().any(|r| r.recent);
        let mut items = col().w_full().padding(6.0).gap(2.0);
        let mut placed_other_heading = false;

        if has_recent {
            items = items.child(section_label(k, "Recent"));
        }
        for (row_idx, hit) in ranked.iter().enumerate() {
            if has_recent && !hit.recent && !placed_other_heading {
                placed_other_heading = true;
                items = items.child(section_label(k, "Suggestions"));
            }
            let entry = &catalog[hit.index];
            items = items.child(palette_row(entry, hit, row_idx == selected, k).key(format!("palette-row-{row_idx}")));
        }
        widgets::scroll(k, "palette-results", items)
    };

    let footer_count = if app.palette.query.text.trim().is_empty() {
        format::count(catalog.len(), "command")
    } else if ranked.len() == 1 {
        "1 match".to_owned()
    } else {
        format!("{} matches", format::thousands(ranked.len()))
    };
    let footer = row()
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(14.0)
        .center_y()
        .fill(k.c.layer_01)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(hint(k, &["↑", "↓"], "Navigate"))
        .child(hint(k, &["↵"], "Run"))
        .child(hint(k, &["Esc"], "Close"))
        .child(el().grow(1.0))
        .child(text(footer_count).font(k.ty.small).color(k.c.text_muted));

    let body = col()
        .key("palette-panel")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(search_bar)
        .child(list_body.grow(1.0).min_h(0.0).w_full())
        .child(footer);

    Dialog::new("palette", "Command palette")
        .header(false)
        .width(580.0)
        .height(430.0)
        .open(true)
        .click_outside(true)
        .on_close(|s: &mut App| s.palette.close())
        .child(body)
        .build(k, &mut ui.layer);
}

fn section_label(k: &Kit, title: &str) -> El {
    row().w_full().px(10.0).pt(6.0).pb(2.0).child(text(title).font(k.ty.small_medium).color(k.c.text_muted))
}

fn hint(k: &Kit, keys: &[&str], label: &str) -> El {
    row()
        .gap(5.0)
        .center_y()
        .child(Keybind::new(keys).variant(KeybindVariant::Neutral).build(k))
        .child(text(label).font(k.ty.small).color(k.c.text_muted))
}

fn palette_row(entry: &Entry, hit: &Ranked, selected: bool, k: &Kit) -> El {
    let title_spans: Vec<Span> = hit.title_ranges.iter().map(|r| Span::new(r.start, r.end).bold().color(k.c.text_accent)).collect();
    let sub_spans: Vec<Span> = hit.subtitle_ranges.iter().map(|r| Span::new(r.start, r.end).bold().color(k.c.text_accent)).collect();

    let title_el = text(entry.title.clone()).font(k.ty.text_small_medium).color(k.c.text_base).spans(title_spans).truncate().shrink();
    let sub_el = if entry.subtitle.is_empty() {
        el().grow(1.0)
    } else {
        text(entry.subtitle.clone()).font(k.ty.small).color(k.c.text_muted).spans(sub_spans).truncate().grow(1.0).min_w(0.0)
    };

    let glyph_color = if selected { k.c.text_accent } else { k.c.icon_muted };
    let id = entry.id.clone();
    let action = entry.action.clone();
    let badge_text = entry.category.label();

    let mut line = row()
        .w_full()
        .h(36.0)
        .px(10.0)
        .gap(10.0)
        .center_y()
        .radius(k.radius.md)
        .hover_fill(k.c.hover)
        .cursor(rune::Cursor::Pointer)
        .role("option")
        .label(format!("{}: {}", entry.category.label(), entry.title))
        .on_press(move |s: &mut App, tx: &mut Tx| execute(s, &id, &action, tx))
        .child(icon(entry.icon, 15.0).color(glyph_color))
        .child(title_el)
        .child(sub_el)
        .child(text(badge_text).font(k.ty.small).color(k.c.text_muted));

    if selected {
        line = line.fill(k.c.layer_02).border(1.0, k.c.border_weak);
    }
    line
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::backend::Backend;
    use crate::demo;

    fn sample_entry(id: &str, category: Category, title: &str, subtitle: &str) -> Entry {
        Entry {
            id: id.into(),
            category,
            title: title.into(),
            subtitle: subtitle.into(),
            keywords: String::new(),
            icon: &icons::OVERVIEW,
            action: Action::Navigate(Route::Overview),
        }
    }

    #[test]
    fn fuzzy_match_prefers_word_boundaries_and_consecutive_runs() {
        let m_boundary = fuzzy_match("bc", "blog-compose").expect("matches");
        let m_scattered = fuzzy_match("bc", "abracadabra").expect("matches");
        assert!(m_boundary.score > m_scattered.score);
        assert_eq!(m_boundary.ranges, vec![0..1, 5..6]);

        let m_exact = fuzzy_match("cache", "cache").expect("matches");
        let m_prefix = fuzzy_match("cache", "cache-ybrunmvh").expect("matches");
        assert!(m_exact.score > m_prefix.score);
        assert_eq!(m_prefix.ranges, vec![0..5]);
    }

    #[test]
    fn fuzzy_match_rejects_non_subsequences_and_handles_unicode() {
        assert!(fuzzy_match("xyz", "cache").is_none());
        let hit = fuzzy_match("caf", "Café").expect("matches");
        assert_eq!(hit.ranges, vec![0..3]);
    }

    #[test]
    fn empty_query_puts_most_recent_items_first() {
        let list = vec![
            sample_entry("a", Category::Page, "Overview", ""),
            sample_entry("b", Category::Page, "Containers", ""),
            sample_entry("c", Category::Page, "Settings", ""),
        ];
        let ranked = rank("", &list, &["c".into(), "a".into()], 10);
        let ids: Vec<&str> = ranked.iter().map(|r| list[r.index].id.as_str()).collect();
        assert_eq!(ids, ["c", "a", "b"]);
        assert!(ranked[0].recent && ranked[1].recent && !ranked[2].recent);
    }

    #[test]
    fn highlight_stays_on_its_entry_when_the_list_changes() {
        let mut list = vec![
            sample_entry("a", Category::Action, "Stop a", ""),
            sample_entry("b", Category::Action, "Stop b", ""),
            sample_entry("c", Category::Action, "Stop c", ""),
        ];
        let palette = Palette { selected: 1, selected_id: Some("b".into()), ..Palette::default() };
        list.remove(0);
        assert_eq!(palette.highlighted(&list, &rank("", &list, &[], 10)), 0, "still on b");
        list.remove(0);
        assert_eq!(palette.highlighted(&list, &rank("", &list, &[], 10)), 0, "b has gone, so the nearest row");
        assert_eq!(palette.highlighted(&[], &[]), 0);
    }

    #[test]
    fn ranking_supports_multi_word_queries_across_title_and_subtitle() {
        let app = demo::app(Backend::Null);
        let catalog = entries(&app);
        let ranked = rank("stop cache", &catalog, &[], 10);
        assert!(!ranked.is_empty());
        assert!(catalog[ranked[0].index].title.contains("Stop cache"));

        let cache_hits = rank("cache", &catalog, &[], 20);
        assert!(!cache_hits.is_empty());
        assert!(cache_hits.iter().all(|h| catalog[h.index].title.to_lowercase().contains("cache")));
    }

    #[test]
    fn catalog_includes_pages_objects_and_actions() {
        let app = demo::app(Backend::Null);
        let catalog = entries(&app);
        for cat in [
            Category::Page,
            Category::AppHost,
            Category::Resource,
            Category::Container,
            Category::Image,
            Category::Volume,
            Category::Network,
            Category::Action,
        ] {
            assert!(catalog.iter().any(|e| e.category == cat), "missing {cat:?}");
        }
        assert!(catalog.iter().any(|e| matches!(e.action, Action::SetAppearance(Appearance::Dark))));
        assert!(catalog.iter().any(|e| matches!(e.action, Action::OpenUrl(_))));
        let exports: Vec<_> = catalog
            .iter()
            .filter_map(|e| match &e.action {
                Action::ExportAppHost(path) => Some(path.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(exports, vec![demo::SHOP], "only running AppHosts offer export");
    }

    #[test]
    fn ranking_stays_fast_over_thousands_of_items() {
        let list: Vec<Entry> = (0..5_000)
            .map(|i| {
                sample_entry(
                    &format!("item:{i}"),
                    Category::Container,
                    &format!("service-worker-{i:04}"),
                    &format!("registry.internal/team/worker:{i}"),
                )
            })
            .collect();
        let start = Instant::now();
        let ranked = rank("sw 420", &list, &[], 40);
        let elapsed = start.elapsed();
        assert!(!ranked.is_empty());
        assert!(list[ranked[0].index].title.contains("420"));
        assert!(elapsed.as_millis() < 250, "ranking 5,000 items took {elapsed:?}");
    }
}
