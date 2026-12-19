//! Notices that come and go at the window's corner.

use innovate_core::NoticeLevel;
use rune::icon;
use rune_kit::{Toast, ToastRegion};

use super::Ui;
use crate::app::App;
use crate::icons;

pub fn view(app: &App, ui: &mut Ui) {
    if app.toasts.is_empty() {
        return;
    }
    let k = ui.k;
    let region = app.toasts.iter().fold(ToastRegion::new().pin(None, None, Some(20.0), Some(20.0)).gap(8.0), |region, item| {
        let (glyph, ink) = match item.notice.level {
            NoticeLevel::Info => (&icons::INFO, k.c.info.icon),
            NoticeLevel::Success => (&icons::CHECK, k.c.success.icon),
            NoticeLevel::Warning => (&icons::ALERT, k.c.warning.icon),
            NoticeLevel::Error => (&icons::ALERT, k.c.danger.icon),
        };
        let id = item.id;
        let mut toast = Toast::new(format!("toast-{id}"), item.notice.title.clone())
            .wrap_title(true)
            .width(360.0)
            .lead(icon(glyph, 16.0).color(ink))
            .on_close(move |s: &mut App| s.toasts.retain(|t| t.id != id));
        if let Some(detail) = &item.notice.detail {
            toast = toast.description(detail.clone());
        }
        region.toast(toast.build(k))
    });
    ui.layer.push(region.build(k));
}
