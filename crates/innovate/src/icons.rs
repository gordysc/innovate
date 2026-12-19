//! Innovate's icons: 24-unit, stroked, after Lucide (ISC license, see THIRD_PARTY_NOTICES.md).

use rune::Icon;

macro_rules! icons {
    ($($name:ident = $id:literal, $body:literal;)*) => {
        $(pub static $name: Icon = Icon {
            name: $id,
            view: 24.0,
            body: concat!(
                r#"<g stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" fill="none">"#,
                $body,
                "</g>"
            ),
        };)*
        /// Every icon, for a test that they all parse.
        pub static ALL: &[&Icon] = &[$(&$name),*];
    };
}

icons! {
    OVERVIEW = "i-overview", r#"<rect x="3" y="3" width="7" height="9" rx="1.5"/><rect x="14" y="3" width="7" height="5" rx="1.5"/><rect x="14" y="12" width="7" height="9" rx="1.5"/><rect x="3" y="16" width="7" height="5" rx="1.5"/>"#;
    PROJECTS = "i-projects", r#"<path d="M4 20h16a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.7-.9L9.6 3.9A2 2 0 0 0 7.9 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#;
    RESOURCES = "i-resources", r#"<path d="M12 2.5 3.5 7.2v9.6L12 21.5l8.5-4.7V7.2Z"/><path d="M3.8 7.3 12 12l8.2-4.7"/><path d="M12 12v9.3"/>"#;
    CONSOLE = "i-console", r#"<path d="m5 17 6-5-6-5"/><path d="M13 19h7"/>"#;
    LOGS = "i-logs", r#"<path d="M4 5h16"/><path d="M4 10h16"/><path d="M4 15h10"/><path d="M4 20h7"/>"#;
    TRACES = "i-traces", r#"<path d="M3 5h9"/><path d="M7 10h11"/><path d="M11 15h6"/><path d="M14 20h7"/>"#;
    METRICS = "i-metrics", r#"<path d="M3 3v16a2 2 0 0 0 2 2h16"/><path d="m7 14 4-4 3 3 6-7"/>"#;
    CONTAINERS = "i-containers", r#"<rect x="2.5" y="7" width="19" height="11" rx="1.5"/><path d="M7 10.5v4"/><path d="M12 10.5v4"/><path d="M17 10.5v4"/>"#;
    IMAGES = "i-images", r#"<path d="m12 3 9 5-9 5-9-5Z"/><path d="m3 12.5 9 5 9-5"/><path d="m3 17 9 5 9-5"/>"#;
    VOLUMES = "i-volumes", r#"<ellipse cx="12" cy="5.5" rx="8" ry="3"/><path d="M4 5.5v13c0 1.7 3.6 3 8 3s8-1.3 8-3v-13"/><path d="M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/>"#;
    NETWORKS = "i-networks", r#"<rect x="9" y="2.5" width="6" height="6" rx="1.2"/><rect x="2.5" y="15.5" width="6" height="6" rx="1.2"/><rect x="15.5" y="15.5" width="6" height="6" rx="1.2"/><path d="M5.5 15.5V13a1 1 0 0 1 1-1h11a1 1 0 0 1 1 1v2.5"/><path d="M12 12V8.5"/>"#;
    COMPOSE = "i-compose", r#"<rect x="3" y="3" width="8" height="8" rx="1.5"/><rect x="13" y="13" width="8" height="8" rx="1.5"/><path d="M15 7h2a2 2 0 0 1 2 2"/><path d="M9 17H7a2 2 0 0 1-2-2"/>"#;
    SETTINGS = "i-settings", r#"<path d="M4 7h10"/><path d="M18 7h2"/><circle cx="16" cy="7" r="2"/><path d="M4 17h2"/><path d="M10 17h10"/><circle cx="8" cy="17" r="2"/>"#;
    SEARCH = "i-search", r#"<circle cx="11" cy="11" r="7"/><path d="m20.5 20.5-4.5-4.5"/>"#;
    PLAY = "i-play", r#"<path d="M7 4.5v15l12-7.5Z"/>"#;
    STOP = "i-stop", r#"<rect x="5.5" y="5.5" width="13" height="13" rx="2"/>"#;
    PAUSE = "i-pause", r#"<path d="M8 5v14"/><path d="M16 5v14"/>"#;
    RESTART = "i-restart", r#"<path d="M20.5 12a8.5 8.5 0 1 1-2.5-6l2.5 2.5"/><path d="M20.5 3.5v5h-5"/>"#;
    TRASH = "i-trash", r#"<path d="M4 6.5h16"/><path d="M18.5 6.5 17.7 19a2 2 0 0 1-2 1.9H8.3a2 2 0 0 1-2-1.9L5.5 6.5"/><path d="M9 6V4.5A1.5 1.5 0 0 1 10.5 3h3A1.5 1.5 0 0 1 15 4.5V6"/>"#;
    PLUS = "i-plus", r#"<path d="M12 5v14"/><path d="M5 12h14"/>"#;
    MORE = "i-more", r#"<circle cx="5.5" cy="12" r="0.9" fill="currentColor"/><circle cx="12" cy="12" r="0.9" fill="currentColor"/><circle cx="18.5" cy="12" r="0.9" fill="currentColor"/>"#;
    DOWNLOAD = "i-download", r#"<path d="M12 3.5v12"/><path d="m7 11 5 5 5-5"/><path d="M4 20.5h16"/>"#;
    EXTERNAL = "i-external", r#"<path d="M14 4h6v6"/><path d="M20 4 11 13"/><path d="M18 14v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4"/>"#;
    COPY = "i-copy", r#"<rect x="8.5" y="8.5" width="12" height="12" rx="2"/><path d="M5 15.5a1.5 1.5 0 0 1-1.5-1.5V5A1.5 1.5 0 0 1 5 3.5h9A1.5 1.5 0 0 1 15.5 5"/>"#;
    CHECK = "i-check", r#"<path d="m5 12.5 4.5 4.5L19 7.5"/>"#;
    CLOSE = "i-close", r#"<path d="m6 6 12 12"/><path d="M18 6 6 18"/>"#;
    CHEVRON_RIGHT = "i-chevron-right", r#"<path d="m9 6 6 6-6 6"/>"#;
    CHEVRON_DOWN = "i-chevron-down", r#"<path d="m6 9 6 6 6-6"/>"#;
    CHEVRONS = "i-chevrons", r#"<path d="m8 9.5 4-4 4 4"/><path d="m8 14.5 4 4 4-4"/>"#;
    ALERT = "i-alert", r#"<path d="M10.3 4 2.6 17.5A2 2 0 0 0 4.3 20.5h15.4a2 2 0 0 0 1.7-3L13.7 4a2 2 0 0 0-3.4 0Z"/><path d="M12 9v4.5"/><path d="M12 17h.01"/>"#;
    INFO = "i-info", r#"<circle cx="12" cy="12" r="9"/><path d="M12 11v5.5"/><path d="M12 7.5h.01"/>"#;
    HEART = "i-heart", r#"<path d="M3 12h4l2.5-6 4.5 12 2.5-6H21"/>"#;
    CPU = "i-cpu", r#"<rect x="5.5" y="5.5" width="13" height="13" rx="2"/><rect x="9.5" y="9.5" width="5" height="5" rx="0.8"/><path d="M9 2.5v3"/><path d="M15 2.5v3"/><path d="M9 18.5v3"/><path d="M15 18.5v3"/><path d="M2.5 9h3"/><path d="M2.5 15h3"/><path d="M18.5 9h3"/><path d="M18.5 15h3"/>"#;
    MEMORY = "i-memory", r#"<rect x="2.5" y="6" width="19" height="10" rx="1.5"/><path d="M6.5 19v-3"/><path d="M10.2 19v-3"/><path d="M13.8 19v-3"/><path d="M17.5 19v-3"/><path d="M7.5 9.5v3"/><path d="M12 9.5v3"/><path d="M16.5 9.5v3"/>"#;
    DISK = "i-disk", r#"<path d="M21.5 13h-19"/><path d="M5.6 5.5 2.5 13v4.5a2 2 0 0 0 2 2h15a2 2 0 0 0 2-2V13l-3.1-7.5a1.7 1.7 0 0 0-1.6-1H7.2a1.7 1.7 0 0 0-1.6 1Z"/><path d="M6.5 16.3h.01"/><path d="M10 16.3h.01"/>"#;
    CLOCK = "i-clock", r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3.5 2"/>"#;
    LINK = "i-link", r#"<path d="M10 13.5a4.5 4.5 0 0 0 6.8.5l2.7-2.7a4.5 4.5 0 0 0-6.4-6.4l-1.5 1.5"/><path d="M14 10.5a4.5 4.5 0 0 0-6.8-.5l-2.7 2.7a4.5 4.5 0 0 0 6.4 6.4l1.5-1.5"/>"#;
    PIN = "i-pin", r#"<path d="M12 16.5V22"/><path d="M8 3h8l-1 7 3 3.5v2H6v-2L9 10Z"/>"#;
    FILTER = "i-filter", r#"<path d="M4 6h16"/><path d="M7 12h10"/><path d="M10 18h4"/>"#;
    WRAP = "i-wrap", r#"<path d="M4 6h16"/><path d="M4 18h5"/><path d="M4 12h13a3 3 0 0 1 0 6h-4"/><path d="m15.5 15.5-2.5 2.5 2.5 2.5"/>"#;
    BROOM = "i-broom", r#"<path d="M19.5 4.5 13 11"/><path d="M10.5 8.5 15.5 13.5 11 20.5 3.5 13Z"/><path d="m7 16 2-2"/>"#;
    GRAPH = "i-graph", r#"<circle cx="5.5" cy="12" r="2.5"/><circle cx="18.5" cy="5.5" r="2.5"/><circle cx="18.5" cy="18.5" r="2.5"/><path d="m7.8 10.9 8.4-4.2"/><path d="m7.8 13.1 8.4 4.2"/>"#;
    TABLE = "i-table", r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 9.5h18"/><path d="M3 14.8h18"/><path d="M9 9.5V20"/>"#;
    PENCIL = "i-pencil", r#"<path d="m4 20 1-4.5L16.5 4a2.1 2.1 0 0 1 3 0l.5.5a2.1 2.1 0 0 1 0 3L8.5 19Z"/><path d="m14.5 6 3.5 3.5"/>"#;
    UNPLUG = "i-unplug", r#"<path d="m3 21 3.5-3.5"/><path d="m21 3-3.5 3.5"/><path d="m6.2 11.2 6.6 6.6-1.5 1.5a4.2 4.2 0 0 1-6-.3l-.3-.3a4.2 4.2 0 0 1-.3-6Z"/><path d="m17.8 12.8-6.6-6.6 1.5-1.5a4.2 4.2 0 0 1 6 .3l.3.3a4.2 4.2 0 0 1 .3 6Z"/>"#;
    LAYERS = "i-layers", r#"<path d="m12 4 9 4.5-9 4.5-9-4.5Z"/><path d="m3 14 9 4.5 9-4.5"/>"#;
    KEY = "i-key", r#"<circle cx="7.5" cy="15.5" r="4.5"/><path d="m10.8 12.2 8.7-8.7"/><path d="m16 7 3 3"/>"#;
    ARROW_RIGHT = "i-arrow-right", r#"<path d="M4.5 12h15"/><path d="m13 5.5 6.5 6.5-6.5 6.5"/>"#;
    EYE = "i-eye", r#"<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12Z"/><circle cx="12" cy="12" r="3"/>"#;
    ARROW_LEFT = "i-arrow-left", r#"<path d="M19.5 12h-15"/><path d="m11 5.5-6.5 6.5 6.5 6.5"/>"#;
    ARROW_DOWN = "i-arrow-down", r#"<path d="M12 4.5v15"/><path d="m5.5 13 6.5 6.5 6.5-6.5"/>"#;
    CHEVRON_UP = "i-chevron-up", r#"<path d="m18 15-6-6-6 6"/>"#;
    EYE_OFF = "i-eye-off", r#"<path d="M10.7 5.1A10.9 10.9 0 0 1 12 5c6.5 0 10 7 10 7a13.2 13.2 0 0 1-1.7 2.7"/><path d="M6.6 6.6A13.5 13.5 0 0 0 2 12s3.5 7 10 7a9.7 9.7 0 0 0 5.4-1.6"/><path d="M14.1 14.1a3 3 0 0 1-4.2-4.2"/><path d="m2 2 20 20"/>"#;
    ARROW_DOWN = "i-arrow-down", r#"<path d="M12 4.5v15"/><path d="m5.5 13 6.5 6.5 6.5-6.5"/>"#;
    ZAP = "i-zap", r#"<path d="M13 2 3 14h9l-1 8 10-12h-9l1-8Z"/>"#;
    TAG = "i-tag", r#"<path d="M12.586 2.586A2 2 0 0 0 11.172 2H4a2 2 0 0 0-2 2v7.172a2 2 0 0 0 .586 1.414l8.704 8.704a2.426 2.426 0 0 0 3.42 0l6.58-6.58a2.426 2.426 0 0 0 0-3.42z"/><circle cx="7.5" cy="7.5" r=".5" fill="currentColor"/>"#;
    MINUS = "i-minus", r#"<path d="M5 12h14"/>"#;
    FIT = "i-fit", r#"<path d="M8 3.5H5a1.5 1.5 0 0 0-1.5 1.5v3"/><path d="M16 3.5h3a1.5 1.5 0 0 1 1.5 1.5v3"/><path d="M20.5 16v3a1.5 1.5 0 0 1-1.5 1.5h-3"/><path d="M3.5 16v3A1.5 1.5 0 0 0 5 20.5h3"/>"#;
    FOLDER_OPEN = "i-folder-open", r#"<path d="M4 20h14.5a2 2 0 0 0 1.9-1.4l1.5-5.2a1.5 1.5 0 0 0-1.4-1.9H8.2a2 2 0 0 0-1.9 1.4L4 20Z"/><path d="M4 20a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h4.2a2 2 0 0 1 1.6.8l1.2 1.7a1 1 0 0 0 .8.5H18a2 2 0 0 1 2 2v2.5"/>"#;
    PACKAGE = "i-package", r#"<path d="M16.5 9.4 7.55 4.24"/><path d="M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z"/><path d="M3.3 7 12 12l8.7-5"/><path d="M12 22V12"/>"#;
    LOCK = "i-lock", r#"<rect x="4.5" y="11" width="15" height="10" rx="2"/><path d="M8 11V7.5a4 4 0 0 1 8 0V11"/>"#;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_since_rune_caches_by_name() {
        let mut names: Vec<_> = ALL.iter().map(|i| i.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ALL.len());
    }
}
