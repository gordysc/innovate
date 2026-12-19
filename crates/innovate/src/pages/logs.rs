use crate::app::App;
use crate::icons;
use crate::ui::{PageView, Ui, widgets};

#[derive(Default)]
pub struct State {}

pub fn sync(_app: &mut App) {}

pub fn view(_app: &App, ui: &mut Ui) -> PageView {
    PageView::new("Structured logs", widgets::empty(ui.k, &icons::LOGS, "Structured logs", "Not built yet.", None))
}

pub fn show_for_resource(app: &mut App, _name: &str) {
    app.navigate(crate::app::Route::Logs);
}
