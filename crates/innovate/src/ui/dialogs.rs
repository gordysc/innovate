//! The confirmation every destructive action goes through, and shared app dialogs.

use std::rc::Rc;

use rune::{El, Tx, col, icon, row};
use rune_kit::{Button, ButtonVariant, Callout, Checkbox, Dialog};

use super::Ui;
use crate::app::{App, app_host_name};
use crate::icons;

/// A question, and what to do when the answer is yes. Ask it with [`App::ask`].
#[derive(Clone)]
pub struct Confirm {
    pub title: String,
    /// What will be lost, plainly.
    pub body: String,
    /// The button that does it, named for what it does: `Remove`, not `OK`.
    pub verb: &'static str,
    /// A checkbox, such as "Also remove its anonymous volumes", and whether it's ticked.
    pub option: Option<(&'static str, bool)>,
    /// Called with the checkbox's value.
    pub action: Rc<dyn Fn(&mut App, bool)>,
}

impl Confirm {
    pub fn new(title: impl Into<String>, body: impl Into<String>, verb: &'static str, action: impl Fn(&mut App, bool) + 'static) -> Self {
        Self { title: title.into(), body: body.into(), verb, option: None, action: Rc::new(action) }
    }

    pub fn option(mut self, label: &'static str, ticked: bool) -> Self {
        self.option = Some((label, ticked));
        self
    }
}

pub fn confirm(app: &App, ui: &mut Ui) {
    let Some(confirm) = &app.confirm else { return };
    let k = ui.k;
    let mut dialog = Dialog::alert("confirm", confirm.title.clone())
        .description(confirm.body.clone())
        .width(420.0)
        .fit()
        .open(true)
        .on_close(|s: &mut App| s.confirm = None);
    if let Some((label, ticked)) = confirm.option {
        let tick = Checkbox::new(ticked).label(label).on_toggle(|s: &mut App| {
            if let Some((_, ticked)) = s.confirm.as_mut().and_then(|c| c.option.as_mut()) {
                *ticked = !*ticked;
            }
        });
        dialog = dialog.child(row().w_full().px(16.0).pb(4.0).child(tick.build(k).key("confirm-option")));
    }
    let act = Button::new(confirm.verb).variant(ButtonVariant::Danger).on_press(|s: &mut App| {
        if let Some(confirm) = s.confirm.take() {
            (confirm.action)(s, confirm.option.is_some_and(|(_, ticked)| ticked));
            s.changed();
        }
    });
    dialog
        .child(footer(
            Button::new("Cancel").variant(ButtonVariant::Ghost).on_press(|s: &mut App| s.confirm = None).build(k).key("confirm-cancel"),
            act.build(k).key("confirm-yes"),
        ))
        .build(k, &mut ui.layer);
}

/// Explains what an Aspire telemetry export contains before opening the native save dialog.
pub fn export_telemetry(app: &App, ui: &mut Ui) {
    let Some(path) = &app.export_host else { return };
    let k = ui.k;
    let name = app_host_name(path);
    let host_path = path.clone();

    let warning = Callout::warning()
        .title("May contain secrets")
        .description("The zip archive includes logs and environment details, which may hold tokens, passwords or connection strings. Check it before sharing.")
        .build(k)
        .key("export-telemetry-warning");

    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut App| s.export_host = None)
        .build(k)
        .key("export-telemetry-cancel");
    let save = Button::new("Choose file…")
        .variant(ButtonVariant::Contrast)
        .leading_with(|c| icon(&icons::DOWNLOAD, 14.0).color(c))
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.export_host = None;
            s.export_app_host(&host_path, tx);
        })
        .build(k)
        .key("export-telemetry-save");

    Dialog::new("export-telemetry", format!("Export {name} telemetry"))
        .description("Saves resources, console output, structured logs, traces and metrics to a zip archive.")
        .width(460.0)
        .fit()
        .open(true)
        .on_close(|s: &mut App| s.export_host = None)
        .child(col().w_full().px(16.0).pb(4.0).child(warning))
        .child(footer(cancel, save))
        .build(k, &mut ui.layer);
}

/// A dialog's buttons: the way out, then the way forward.
pub fn footer(cancel: El, act: El) -> El {
    row().w_full().padding(16.0).gap(8.0).justify_end().child(cancel).child(act)
}
