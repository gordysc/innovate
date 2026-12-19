use crate::app::{App, Watches};
use crate::icons;
use crate::ui::{PageView, Ui, widgets};

#[derive(Default)]
pub struct State {}

pub fn sync(_app: &mut App) {}

pub fn view(_app: &App, ui: &mut Ui) -> PageView {
    PageView::new("Images", widgets::empty(ui.k, &icons::IMAGES, "Images", "Not built yet.", None))
}

pub fn watches(_app: &App, _want: &mut Watches) {}
