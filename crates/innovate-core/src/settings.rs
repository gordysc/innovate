//! Preferences saved between runs.
//!
//! This is only the data. The app crate's `store` module decides where the file lives and reads
//! and writes it as JSON.

use serde::{Deserialize, Serialize};

use crate::aspire::{Condition, Resource};

/// Which colour theme to draw the app in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Appearance {
    /// Follow the operating system's light or dark setting.
    #[default]
    System,
    /// Always light.
    Light,
    /// Always dark.
    Dark,
}

/// Everything the user can change in Settings, saved between runs.
///
/// Unknown and missing fields are tolerated, so settings survive upgrades and downgrades.
// `#[serde(default)]` fills any field missing from the saved JSON from `Settings::default()`
// below. Unknown fields are skipped, which is serde's default behaviour.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The colour theme.
    pub appearance: Appearance,
    /// Paths of AppHosts the user has opened, most recent first.
    pub app_hosts: Vec<String>,
    /// The AppHost chosen last time, so it is selected again at launch.
    pub selected_app_host: Option<String>,
    /// Whether the Resources and Overview pages include plumbing resources such as the dashboard.
    pub show_hidden_resources: bool,
    /// Whether the Resources and Overview pages include parameters and connection strings, which hold
    /// values and don't run.
    pub show_parameters: bool,
    /// Whether the Volumes page lists anonymous volumes: ones Docker named itself with a long hex ID.
    pub show_anonymous_volumes: bool,
    /// Whether console and log lines wrap instead of scrolling sideways.
    pub wrap_logs: bool,
    /// Whether destructive actions ask first.
    pub confirm_destructive: bool,
    /// A window size as `(width, height)`. Nothing reads or writes it yet.
    pub window: Option<(f32, f32)>,
}

// Written by hand rather than derived because some defaults aren't `false` or empty:
// `show_anonymous_volumes` and `confirm_destructive` start on.
impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            app_hosts: Vec::new(),
            selected_app_host: None,
            show_hidden_resources: false,
            show_parameters: false,
            show_anonymous_volumes: true,
            wrap_logs: false,
            confirm_destructive: true,
            window: None,
        }
    }
}

impl Settings {
    /// Whether the pages that list resources include this one. A parameter that still needs its value
    /// always shows, because the AppHost is waiting for someone to give it one.
    pub fn shows(&self, resource: &Resource) -> bool {
        (self.show_hidden_resources || !resource.hidden)
            && (self.show_parameters || !resource.is_parameter() || resource.condition() != Condition::Healthy)
    }

    /// How many AppHosts to remember. The oldest ones are dropped past this.
    const MAX_APP_HOSTS: usize = 50;

    /// Moves `path` to the front of the remembered AppHosts.
    pub fn remember(&mut self, path: &str) {
        // `retain` keeps only the items the closure says yes to, so this removes any earlier
        // copy of `path` before it is added again at the front.
        self.app_hosts.retain(|p| p != path);
        self.app_hosts.insert(0, path.to_owned());
        self.app_hosts.truncate(Self::MAX_APP_HOSTS);
    }

    /// Removes `path` from the remembered AppHosts, and deselects it if it was the selected one.
    pub fn forget(&mut self, path: &str) {
        self.app_hosts.retain(|p| p != path);
        // `as_deref` turns `&Option<String>` into `Option<&str>`, which can be compared with `path`.
        if self.selected_app_host.as_deref() == Some(path) {
            self.selected_app_host = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A saved file with a new field, and without most old ones, still loads.
    #[test]
    fn settings_tolerate_missing_and_unknown_fields() {
        let s: Settings = serde_json::from_str(r#"{"appearance":"Dark","from_the_future":1}"#).expect("parses");
        assert_eq!(s, Settings { appearance: Appearance::Dark, ..Settings::default() });
    }

    /// Remembering an AppHost twice keeps one copy, at the front, and forgetting clears the selection.
    #[test]
    fn remembering_moves_to_the_front_without_duplicates() {
        let mut s = Settings::default();
        for p in ["a", "b", "a"] {
            s.remember(p);
        }
        assert_eq!(s.app_hosts, ["a", "b"]);
        s.selected_app_host = Some("a".into());
        s.forget("a");
        assert_eq!((s.app_hosts.len(), s.selected_app_host), (1, None));
    }
}
