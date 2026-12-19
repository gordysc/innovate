//! The confirmation every destructive action goes through.

use std::rc::Rc;

use rune::{El, row};
use rune_kit::{Button, ButtonVariant, Checkbox, Dialog};

use super::Ui;
use crate::app::App;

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

/// A dialog's buttons: the way out, then the way forward.
pub fn footer(cancel: El, act: El) -> El {
    row().w_full().padding(16.0).gap(8.0).justify_end().child(cancel).child(act)
}
