//! One module for each page, each with the same four parts:
//!
//! - `State`: what the page remembers. It implements `Default` and lives in [`Pages`].
//! - `view(&App, &mut Ui) -> PageView`: draws it.
//! - `sync(&mut App)`: recomputes what `view` reads from the data, such as filtered, sorted rows.
//! - `watches(&App, &mut Watches)`: asks for the streams it needs while it shows. Optional.

pub mod compose;
pub mod console;
pub mod containers;
pub mod images;
pub mod logs;
pub mod metrics;
pub mod networks;
pub mod overview;
pub mod projects;
pub mod resources;
pub mod settings;
pub mod traces;
pub mod volumes;

use innovate_core::OpId;

use crate::app::{App, Route, Watches};
use crate::ui::{PageView, Ui};

#[derive(Default)]
pub struct Pages {
    pub overview: overview::State,
    pub projects: projects::State,
    pub resources: resources::State,
    pub console: console::State,
    pub logs: logs::State,
    pub traces: traces::State,
    pub metrics: metrics::State,
    pub containers: containers::State,
    pub compose: compose::State,
    pub images: images::State,
    pub volumes: volumes::State,
    pub networks: networks::State,
    pub settings: settings::State,
}

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    match app.route {
        Route::Overview => overview::view(app, ui),
        Route::Projects => projects::view(app, ui),
        Route::Resources => resources::view(app, ui),
        Route::Console => console::view(app, ui),
        Route::Logs => logs::view(app, ui),
        Route::Traces => traces::view(app, ui),
        Route::Metrics => metrics::view(app, ui),
        Route::Containers => containers::view(app, ui),
        Route::Compose => compose::view(app, ui),
        Route::Images => images::view(app, ui),
        Route::Volumes => volumes::view(app, ui),
        Route::Networks => networks::view(app, ui),
        Route::Settings => settings::view(app, ui),
    }
}

/// Recomputes the page on screen. The others catch up when they're next shown.
pub fn sync(app: &mut App) {
    match app.route {
        Route::Overview => overview::sync(app),
        Route::Projects => projects::sync(app),
        Route::Resources => resources::sync(app),
        Route::Console => console::sync(app),
        Route::Logs => logs::sync(app),
        Route::Traces => traces::sync(app),
        Route::Metrics => metrics::sync(app),
        Route::Containers => containers::sync(app),
        Route::Compose => compose::sync(app),
        Route::Images => images::sync(app),
        Route::Volumes => volumes::sync(app),
        Route::Networks => networks::sync(app),
        Route::Settings => settings::sync(app),
    }
}

/// Adds what the page on screen needs streamed.
pub fn watches(app: &App, want: &mut Watches) {
    match app.route {
        Route::Overview | Route::Compose => want.stats = true,
        Route::Containers => containers::watches(app, want),
        Route::Images => images::watches(app, want),
        Route::Metrics => metrics::watches(app, want),
        _ => {}
    }
}

/// Offers a finished operation to the pages, which may be waiting on it. True when one dealt with
/// the result, so no toast repeats it.
pub fn finished(app: &mut App, op: OpId, result: &Result<Option<String>, String>) -> bool {
    overview::finished(app, op, result) || containers::finished(app, op, result) || images::finished(app, op, result)
}
