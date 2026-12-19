use crate::app::{App, Watches};
use crate::icons;
use crate::ui::{PageView, Ui, widgets};

#[derive(Default)]
pub struct State {}

pub fn sync(_app: &mut App) {}

pub fn view(_app: &App, ui: &mut Ui) -> PageView {
    PageView::new("Metrics", widgets::empty(ui.k, &icons::METRICS, "Metrics", "Not built yet.", None))
}

pub fn watches(_app: &App, _want: &mut Watches) {}

pub fn show_for_resource(app: &mut App, _name: &str) {
    app.navigate(crate::app::Route::Metrics);
}
