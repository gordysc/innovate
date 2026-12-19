use crate::app::App;
use crate::icons;
use crate::ui::{PageView, Ui, widgets};

#[derive(Default)]
pub struct State {}

pub fn sync(_app: &mut App) {}

pub fn view(_app: &App, ui: &mut Ui) -> PageView {
    PageView::new("Networks", widgets::empty(ui.k, &icons::NETWORKS, "Networks", "Not built yet.", None))
}
