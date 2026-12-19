//! Starts the app: arguments, logging, the window and the backends behind it.

use std::sync::Arc;
use std::time::Duration;

use innovate_core::{Event, EventSink};
use jiff::Timestamp;
use rune::{AppHandle, AppSpec, Chrome, WindowGeometry};

use crate::app::{App, Route, color_scheme};
use crate::backend::Backend;
use crate::{demo, store, theme, ui};

const APP_ID: &str = "dev.innovate.Innovate";
pub const DEFAULT_SIZE: (f32, f32) = (1280.0, 800.0);
pub const MIN_SIZE: (f32, f32) = (860.0, 520.0);
const ICON: &[u8] = include_bytes!("../assets/icon.png");
const FONTS: &[&[u8]] = &[include_bytes!("../assets/fonts/Geist.ttf"), include_bytes!("../assets/fonts/GeistMono.ttf")];

/// States worth a snapshot, for `--scene` and the tests.
pub const SCENES: &[(&str, fn(&mut App))] = &[
    ("overview", |s| s.navigate(Route::Overview)),
    ("projects", |s| s.navigate(Route::Projects)),
    ("resources", |s| s.navigate(Route::Resources)),
    ("console", |s| s.navigate(Route::Console)),
    ("logs", |s| s.navigate(Route::Logs)),
    ("traces", |s| s.navigate(Route::Traces)),
    ("metrics", |s| s.navigate(Route::Metrics)),
    ("containers", |s| s.navigate(Route::Containers)),
    ("compose", |s| s.navigate(Route::Compose)),
    ("images", |s| s.navigate(Route::Images)),
    ("volumes", |s| s.navigate(Route::Volumes)),
    ("networks", |s| s.navigate(Route::Networks)),
    ("settings", |s| s.navigate(Route::Settings)),
    ("container-details", |s| demo::open_container(s, crate::pages::containers::Tab::Details)),
    ("container-logs", |s| demo::open_container(s, crate::pages::containers::Tab::Logs)),
    ("container-stats", |s| demo::open_container(s, crate::pages::containers::Tab::Stats)),
    ("activity", demo::activity),
    ("console-paused", demo::console_paused),
    ("console-empty", demo::console_empty),
    ("logs-inspector", demo::logs_inspector),
    ("logs-paused", demo::logs_paused),
    ("logs-unavailable", demo::logs_unavailable),
    ("trace-waterfall", demo::trace_waterfall),
    ("traces-empty", demo::traces_empty),
    ("metrics-counter", demo::metrics_counter),
    ("metrics-gauge", demo::metrics_gauge),
    ("metrics-loading", demo::metrics_loading),
    ("metrics-empty", demo::metrics_empty),
    ("metrics-unavailable", demo::metrics_unavailable),
    ("resources-parameters", demo::resources_parameters),
    ("console-picker", demo::console_picker),
    ("container-inspect", demo::container_inspect),
    ("container-logs-search", demo::container_logs_search),
    ("container-terminal", demo::container_terminal),
    ("container-terminal-stopped", demo::container_terminal_stopped),
    ("container-run", demo::container_run),
    ("container-run-pulling", demo::container_run_pulling),
    ("container-rename", demo::container_rename),
    ("container-bulk", demo::container_bulk),
    ("containers-empty", demo::containers_empty),
    ("containers-loading", demo::containers_loading),
    ("compose-no-config", demo::compose_no_config),
    ("compose-empty", demo::compose_empty),
    ("compose-unavailable", demo::compose_unavailable),
    ("image-details", |s| demo::open_image(s, crate::pages::images::Tab::Details)),
    ("image-layers", |s| demo::open_image(s, crate::pages::images::Tab::Layers)),
    ("image-config", |s| demo::open_image(s, crate::pages::images::Tab::Config)),
    ("image-json", |s| demo::open_image(s, crate::pages::images::Tab::Json)),
    ("image-pull", demo::open_image_pull),
    ("image-prune", demo::open_image_prune),
    ("volume-details", demo::open_volume),
    ("volume-create", demo::open_volume_create),
    ("volume-prune", demo::open_volume_prune),
    ("volumes-unmeasured", demo::open_volumes_unmeasured),
    ("network-details", demo::open_network),
    ("network-builtin", demo::open_network_builtin),
    ("network-create", demo::open_network_create),
    ("images-empty", demo::open_images_empty),
    ("volumes-loading", demo::open_volumes_loading),
    ("networks-unavailable", demo::open_networks_unavailable),
    ("overview-healthy", demo::overview_healthy),
    ("overview-first-run", demo::overview_first_run),
    ("overview-prune-cache", demo::overview_prune_cache),
    ("palette", demo::palette),
    ("palette-search", demo::palette_search),
    ("settings-notices", demo::settings_notices),
    ("projects-missing-tools", demo::projects_missing_tools),
    ("projects-empty", demo::projects_empty),
    ("projects-loading", demo::projects_loading),
    ("projects-starting", demo::projects_starting),
    ("projects-new-dialog", demo::projects_new_dialog),
    ("projects-integration-dialog", demo::projects_integration_dialog),
    ("projects-discover-dialog", demo::projects_discover_dialog),
    ("projects-export-dialog", demo::projects_export_dialog),
    ("resources-graph", demo::resources_graph),
    ("resources-inspector", demo::resources_inspector),
    ("resources-graph-inspector", demo::resources_graph_inspector),
    ("resources-empty", demo::resources_empty),
    ("resources-starting", demo::resources_starting),
    ("resources-failed", demo::resources_failed),
    ("resources-loading", demo::resources_loading),
];

/// The launch size for a live window: `saved`, clamped to at least [`MIN_SIZE`], or [`DEFAULT_SIZE`].
pub fn restored_window_size(saved: Option<(f32, f32)>) -> (f32, f32) {
    match saved {
        Some((w, h)) if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 => (w.max(MIN_SIZE.0), h.max(MIN_SIZE.1)),
        _ => DEFAULT_SIZE,
    }
}

/// Normal logical size reported by the window system, ignoring maximized, full-screen and zero sizes.
pub fn logical_window_size(geometry: WindowGeometry) -> Option<(f32, f32)> {
    if geometry.maximized || geometry.full_screen {
        return None;
    }
    let (pw, ph) = geometry.physical_size;
    let scale = geometry.scale_factor;
    if pw == 0 || ph == 0 || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let w = (f64::from(pw) / scale).round() as f32;
    let h = (f64::from(ph) / scale).round() as f32;
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w.max(MIN_SIZE.0), h.max(MIN_SIZE.1)))
}

pub fn spec() -> AppSpec<App> {
    AppSpec {
        min_size: Some(MIN_SIZE),
        scenes: SCENES,
        fonts: FONTS,
        families: ("Geist", "Geist Mono"),
        on_key: Some(ui::on_key),
        ..AppSpec::new("Innovate", DEFAULT_SIZE, || demo::app(Backend::Null), ui::view)
    }
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_env("INNOVATE_LOG").unwrap_or_else(|_| "warn,innovate=info".into()))
        .with_writer(std::io::stderr)
        .init();

    let chrome = Chrome { full_size_content: true, traffic_lights: Some((16.0, 25.0)), drag_regions: true };
    // Snapshots show the demo, so they look the same on every machine.
    if rune::is_headless() {
        return rune::App::new(spec()).chrome(chrome).run();
    }

    rune::set_app_id(APP_ID);
    if let Err(error) = rune::set_app_icon(ICON) {
        tracing::debug!(%error, "this system takes its icon from the installed app instead");
    }
    if std::env::args().any(|a| a == "--demo") {
        return demo::engine::run(chrome);
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            tracing::error!(%error, "could not start the background runtime");
            std::process::exit(1);
        }
    };

    let path = store::settings_path();
    let settings = path.as_deref().map(store::load).unwrap_or_default();
    let scheme = color_scheme(settings.appearance);
    let mut app_spec = spec();
    app_spec.size = restored_window_size(settings.window);

    // The backends need the window's handle, and the window needs the backends' senders, so
    // events wait here until the window is up.
    let (events, mut waiting) = tokio::sync::mpsc::unbounded_channel::<Event>();
    let sink: EventSink = Arc::new(move |event| drop(events.send(event)));
    let docker = innovate_docker::spawn(runtime.handle(), Arc::clone(&sink));
    let aspire = innovate_aspire::spawn(runtime.handle(), Arc::clone(&sink));

    let app = app_spec
        .with_init(move || {
            let mut app = App::new(settings, Backend::Live { docker, aspire }, Timestamp::now());
            app.settings_path = path;
            app.events = Some(sink);
            app
        })
        .on_window_geometry(|s, geometry, _| {
            if let Some(size) = logical_window_size(geometry) {
                s.note_window_size(size);
            }
            false
        })
        .on_close(|s, _| s.save_window_size())
        .on_quit(|s, _| s.save_window_size());
    let handle: AppHandle<App> = app.handle();
    let clock = handle.clone();
    runtime.spawn(async move {
        while let Some(event) = waiting.recv().await {
            // One update for everything that's arrived, so a burst costs one frame.
            let mut batch = vec![event];
            while let Ok(event) = waiting.try_recv() {
                batch.push(event);
            }
            handle.update(move |s, _| batch.into_iter().for_each(|event| s.apply(event)));
        }
    });
    runtime.spawn(async move {
        let mut seconds = tokio::time::interval(Duration::from_secs(1));
        loop {
            seconds.tick().await;
            clock.update(|s, _| s.tick(Timestamp::now()));
        }
    });

    app.chrome(chrome).color_scheme(scheme).run();
    // Backends may be mid-request; nothing they're doing is worth waiting for.
    runtime.shutdown_background();
}

/// The kit the window is drawn with, for tests.
pub fn kit(dark: bool) -> rune_kit::Kit {
    theme::kit(dark)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_window_size_clamps_to_minimum_and_rejects_invalid_values() {
        assert_eq!(restored_window_size(None), DEFAULT_SIZE);
        assert_eq!(restored_window_size(Some((1440.0, 920.0))), (1440.0, 920.0));
        assert_eq!(restored_window_size(Some((400.0, 300.0))), MIN_SIZE);
        assert_eq!(restored_window_size(Some((1200.0, 300.0))), (1200.0, MIN_SIZE.1));
        assert_eq!(restored_window_size(Some((0.0, 800.0))), DEFAULT_SIZE);
        assert_eq!(restored_window_size(Some((-100.0, 800.0))), DEFAULT_SIZE);
        assert_eq!(restored_window_size(Some((f32::NAN, 800.0))), DEFAULT_SIZE);
        assert_eq!(restored_window_size(Some((f32::INFINITY, 800.0))), DEFAULT_SIZE);
    }

    #[test]
    fn logical_window_size_scales_and_ignores_maximized_fullscreen_and_minimized() {
        let geom = |phys, scale, max, fs| WindowGeometry::from_parts(phys, scale, true, max, fs);
        assert_eq!(logical_window_size(geom((2880, 1800), 2.0, false, false)), Some((1440.0, 900.0)));
        assert_eq!(logical_window_size(geom((1600, 1000), 1.25, false, false)), Some((1280.0, 800.0)));
        assert_eq!(logical_window_size(geom((600, 400), 1.0, false, false)), Some(MIN_SIZE));
        assert_eq!(logical_window_size(geom((2560, 1440), 1.0, true, false)), None);
        assert_eq!(logical_window_size(geom((2560, 1440), 1.0, false, true)), None);
        assert_eq!(logical_window_size(geom((0, 0), 1.0, false, false)), None);
        assert_eq!(logical_window_size(geom((1280, 800), 0.0, false, false)), None);
    }
}
