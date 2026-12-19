use crate::app::App;
use crate::icons;
use crate::ui::{PageView, Ui, widgets};

#[derive(Default)]
pub struct State {}

pub fn sync(_app: &mut App) {}

pub fn view(_app: &App, ui: &mut Ui) -> PageView {
    PageView::new("Compose", widgets::empty(ui.k, &icons::COMPOSE, "Compose", "Not built yet.", None))
}
