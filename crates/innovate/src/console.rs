//! Console output kept for a log view: a bounded buffer of lines and the text parsed from them.

use std::collections::VecDeque;

use innovate_core::LogLine;
use jiff::tz::TimeZone;
use rune_kit::AnsiLog;

/// Lines kept for each source. Older ones fall off.
pub const MAX_LINES: usize = 20_000;

/// What a [`Console`] shows of its lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConsoleFilter {
    /// Only this resource's lines. `None` shows every resource and prefixes each line with its name.
    pub resource: Option<String>,
    /// Only lines containing this text, ignoring case.
    pub query: String,
    pub timestamps: bool,
}

/// Lines from one [`innovate_core::LogSource`], and the [`AnsiLog`] a `LogView` draws.
pub struct Console {
    lines: VecDeque<LogLine>,
    filter: ConsoleFilter,
    log: AnsiLog,
}

impl Default for Console {
    fn default() -> Self {
        Self { lines: VecDeque::new(), filter: ConsoleFilter::default(), log: AnsiLog::with_max_lines(MAX_LINES) }
    }
}

impl Console {
    pub fn log(&self) -> &AnsiLog {
        &self.log
    }

    pub fn lines(&self) -> &VecDeque<LogLine> {
        &self.lines
    }

    pub fn filter(&self) -> &ConsoleFilter {
        &self.filter
    }

    pub fn push(&mut self, lines: impl IntoIterator<Item = LogLine>) {
        for line in lines {
            if self.lines.len() == MAX_LINES {
                self.lines.pop_front();
            }
            append(&mut self.log, &self.filter, &line);
            self.lines.push_back(line);
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.log.clear();
    }

    /// Changes what shows, rebuilding the text only when the filter really changed.
    pub fn set_filter(&mut self, filter: ConsoleFilter) {
        if filter == self.filter {
            return;
        }
        self.filter = filter;
        self.log = AnsiLog::with_max_lines(MAX_LINES);
        for line in &self.lines {
            append(&mut self.log, &self.filter, line);
        }
    }
}

fn append(log: &mut AnsiLog, filter: &ConsoleFilter, line: &LogLine) {
    if filter.resource.is_some() && filter.resource != line.resource {
        return;
    }
    if !filter.query.is_empty() && !line.text.to_lowercase().contains(&filter.query.to_lowercase()) {
        return;
    }
    if filter.timestamps
        && let Some(at) = line.at
    {
        log.push(&format!("\x1b[2m{}\x1b[0m ", at.to_zoned_datetime(TimeZone::system()).strftime("%H:%M:%S%.3f")));
    }
    if filter.resource.is_none()
        && let Some(resource) = &line.resource
    {
        log.push(&format!("\x1b[{}m{resource:<14}\x1b[0m ", resource_colour(resource)));
    }
    // Only a program that set no colour of its own gets red for stderr.
    if line.stderr && !line.text.contains('\x1b') {
        log.push(&format!("\x1b[31m{}\x1b[0m\n", line.text));
    } else {
        // The reset stops an unterminated colour from running into the next line.
        log.push(&format!("{}\x1b[0m\n", line.text));
    }
}

/// A steady ANSI colour for a resource's name.
fn resource_colour(name: &str) -> u8 {
    const COLOURS: [u8; 6] = [34, 35, 36, 32, 33, 94];
    let hash = name.bytes().fold(0_usize, |h, b| h.wrapping_mul(31).wrapping_add(usize::from(b)));
    COLOURS[hash % COLOURS.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(resource: &str, text: &str) -> LogLine {
        LogLine { resource: Some(resource.into()), text: text.into(), ..LogLine::default() }
    }

    #[test]
    fn filters_by_resource_and_text_and_back() {
        let mut c = Console::default();
        c.push([line("web", "Listening"), line("cache", "Ready"), line("web", "GET /")]);
        assert!(c.log().plain_text().contains("cache"), "every resource is named when all show");

        c.set_filter(ConsoleFilter { resource: Some("web".into()), ..ConsoleFilter::default() });
        assert_eq!(c.log().plain_text(), "Listening\nGET /\n");

        c.set_filter(ConsoleFilter { resource: Some("web".into()), query: "listen".into(), ..ConsoleFilter::default() });
        c.push([line("web", "Still listening"), line("web", "nope")]);
        assert_eq!(c.log().plain_text(), "Listening\nStill listening\n");
    }

    #[test]
    fn old_lines_fall_off() {
        let mut c = Console::default();
        c.push((0..MAX_LINES + 5).map(|i| line("web", &i.to_string())));
        assert_eq!(c.lines().len(), MAX_LINES);
        assert_eq!(c.lines().front().map(|l| l.text.as_str()), Some("5"));
    }
}
