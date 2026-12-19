use crate::app::App;
use crate::icons;
use crate::ui::{PageView, Ui, widgets};

#[derive(Default)]
pub struct State {}

pub fn sync(_app: &mut App) {}

pub fn view(_app: &App, ui: &mut Ui) -> PageView {
    PageView::new("AppHosts", widgets::empty(ui.k, &icons::PROJECTS, "AppHosts", "Not built yet.", None))
}

/// A search of `folder` found these AppHosts.
pub fn discovered(app: &mut App, folder: String, paths: Vec<String>) {
    app.aspire.discovered.insert(folder, paths);
}
