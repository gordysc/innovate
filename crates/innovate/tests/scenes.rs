//! Every scene lays out, in both themes, at the usual size and the smallest.

use innovate::launch::{SCENES, spec};
use rune::{App, Env};

#[test]
fn every_scene_draws_at_every_size_in_both_themes() {
    for (name, scene) in SCENES {
        for size in [(1280.0, 800.0), (860.0, 520.0)] {
            for dark in [true, false] {
                let mut runtime = App::new(spec()).headless_runtime(size, Env::new(dark, 1.0));
                runtime.update(|s, _| scene(s));
                runtime.frame(0.0);
                runtime.frame(1.0);
                assert!(runtime.find("page").is_some(), "{name} at {size:?} has no page");
            }
        }
    }
}

#[test]
fn the_sidebar_navigates() {
    let mut runtime = App::new(spec()).headless_runtime((1280.0, 800.0), Env::new(true, 1.0));
    runtime.frame(0.0);
    let (x, y) = runtime.find("nav-Images").expect("the sidebar lists images");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.0);
    assert_eq!(runtime.state.route, innovate::app::Route::Images);
}
