//! Preferences saved between runs.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

/// Unknown and missing fields are tolerated, so settings survive upgrades and downgrades.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    /// Paths of AppHosts the user has opened, most recent first.
    pub app_hosts: Vec<String>,
    pub selected_app_host: Option<String>,
    pub show_hidden_resources: bool,
    pub show_anonymous_volumes: bool,
    pub wrap_logs: bool,
    pub confirm_destructive: bool,
    pub window: Option<(f32, f32)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            app_hosts: Vec::new(),
            selected_app_host: None,
            show_hidden_resources: false,
            show_anonymous_volumes: true,
            wrap_logs: false,
            confirm_destructive: true,
            window: None,
        }
    }
}

impl Settings {
    const MAX_APP_HOSTS: usize = 50;

    /// Moves `path` to the front of the remembered AppHosts.
    pub fn remember(&mut self, path: &str) {
        self.app_hosts.retain(|p| p != path);
        self.app_hosts.insert(0, path.to_owned());
        self.app_hosts.truncate(Self::MAX_APP_HOSTS);
    }

    pub fn forget(&mut self, path: &str) {
        self.app_hosts.retain(|p| p != path);
        if self.selected_app_host.as_deref() == Some(path) {
            self.selected_app_host = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_tolerate_missing_and_unknown_fields() {
        let s: Settings = serde_json::from_str(r#"{"appearance":"Dark","from_the_future":1}"#).expect("parses");
        assert_eq!(s, Settings { appearance: Appearance::Dark, ..Settings::default() });
    }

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
