//! Interactive headless tests for Overview, the command palette and Settings.

use innovate::app::Route;
use innovate::launch::spec;
use innovate_core::settings::Appearance;
use rune::{App, Env, Key, KeyEvent, Mods};

fn key(k: Key) -> KeyEvent {
    KeyEvent { key: k, mods: Mods::default() }
}

fn cmd(ch: char) -> KeyEvent {
    KeyEvent { key: Key::Command(ch), mods: Mods { cmd: true, ..Mods::default() } }
}

#[test]
fn command_palette_opens_with_shortcut_navigates_with_arrows_and_executes_on_enter() {
    let mut runtime = App::new(spec()).headless_runtime((1280.0, 800.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    assert!(!runtime.state.palette.is_open());

    // Open with Ctrl/Cmd+K.
    runtime.key(cmd('k'));
    runtime.frame(0.0);
    assert!(runtime.state.palette.is_open());
    assert!(runtime.find("palette-panel").is_some());

    // Close with Escape.
    runtime.key(key(Key::Escape));
    runtime.frame(0.0);
    assert!(!runtime.state.palette.is_open());

    // Reopen, search for Settings, move with arrows, and run with Enter.
    runtime.update(|s, _| s.palette.open_with("settings"));
    runtime.frame(0.0);
    assert_eq!(runtime.state.palette.selected(), 0);

    runtime.key(key(Key::Down));
    runtime.frame(0.0);
    assert_eq!(runtime.state.palette.selected(), 1);

    runtime.key(key(Key::Up));
    runtime.frame(0.0);
    assert_eq!(runtime.state.palette.selected(), 0);

    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    assert!(!runtime.state.palette.is_open());
    assert_eq!(runtime.state.route, Route::Settings);
    assert_eq!(runtime.state.palette.recent().first().map(String::as_str), Some("page:Settings"));
}

#[test]
fn overview_problem_links_to_unhealthy_container() {
    let mut runtime = App::new(spec()).headless_runtime((1280.0, 800.0), Env::new(true, 1.0));
    runtime.update(|s, _| s.navigate(Route::Overview));
    runtime.frame(0.0);

    // Problem 3 in the demo is the unhealthy container `blog-db-1`.
    let (x, y) = runtime.find("problem-3").expect("container problem row");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.0);
    assert_eq!(runtime.state.route, Route::Containers);
    assert!(runtime.state.pages.containers.open.is_some());
}

#[test]
fn settings_toggles_and_appearance_take_effect_at_once() {
    let mut runtime = App::new(spec()).headless_runtime((1280.0, 800.0), Env::new(true, 1.0));
    runtime.update(|s, _| s.navigate(Route::Settings));
    runtime.frame(0.0);

    let before_wrap = runtime.state.settings.wrap_logs;
    let (x, y) = runtime.find("pref-wrap").expect("wrap logs switch");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.0);
    assert_eq!(runtime.state.settings.wrap_logs, !before_wrap);

    let before_confirm = runtime.state.settings.confirm_destructive;
    let (x, y) = runtime.find("pref-confirm").expect("confirm switch");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.0);
    assert_eq!(runtime.state.settings.confirm_destructive, !before_confirm);

    let before_hidden = runtime.state.settings.show_hidden_resources;
    let (x, y) = runtime.find("pref-hidden").expect("hidden resources switch");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.0);
    assert_eq!(runtime.state.settings.show_hidden_resources, !before_hidden);

    let before_anon = runtime.state.settings.show_anonymous_volumes;
    let (x, y) = runtime.find("pref-anon-volumes").expect("anonymous volumes switch");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.0);
    assert_eq!(runtime.state.settings.show_anonymous_volumes, !before_anon);

    // Appearance via palette action also updates immediately.
    runtime.update(|s, _| s.palette.open_with("Appearance: Dark"));
    runtime.frame(0.0);
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    assert_eq!(runtime.state.settings.appearance, Appearance::Dark);
}

#[test]
fn build_cache_prune_button_shows_only_when_reclaimable_and_opens_confirm() {
    let mut runtime = App::new(spec()).headless_runtime((1280.0, 800.0), Env::new(true, 1.0));
    runtime.update(|s, _| s.navigate(Route::Overview));
    runtime.frame(0.0);
    runtime.update(|_, tx| tx.scroll_into_view_in("overview-scroll", "disk-prune-build-cache"));
    runtime.frame(0.0);

    let (x, y) = runtime.find("disk-prune-build-cache").expect("prune button visible with reclaimable cache");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.0);
    assert!(runtime.state.confirm.is_some());
    assert!(runtime.find("confirm-yes").is_some());

    // Dismiss and clear reclaimable build cache: button disappears.
    runtime.update(|s, _| {
        s.confirm = None;
        if let Some(disk) = s.docker.disk.as_mut() {
            disk.build_cache.reclaimable = 0;
        }
        s.changed();
    });
    runtime.frame(0.0);
    assert!(runtime.find("disk-prune-build-cache").is_none());
}

#[test]
fn export_telemetry_opens_dialog_from_apphosts_and_palette() {
    let mut runtime = App::new(spec()).headless_runtime((1280.0, 800.0), Env::new(true, 1.0));
    runtime.update(|s, _| s.navigate(Route::Projects));
    runtime.frame(0.0);

    let (x, y) = runtime.find("host-export-telemetry").expect("export button on running AppHost");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.0);
    assert!(runtime.state.export_host.is_some());
    assert!(runtime.find("export-telemetry-warning").is_some());
    assert!(runtime.find("export-telemetry-save").is_some());

    // Close dialog, then open it again via the command palette from Overview.
    runtime.update(|s, _| {
        s.export_host = None;
        s.navigate(Route::Overview);
        s.palette.open_with("export shop");
    });
    runtime.frame(0.0);
    runtime.key(key(Key::Enter));
    runtime.frame(0.0);
    assert!(!runtime.state.palette.is_open());
    assert!(runtime.state.export_host.is_some());
    assert!(runtime.find("export-telemetry-warning").is_some());
}
