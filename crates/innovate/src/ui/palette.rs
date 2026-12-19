//! The command palette: type to go anywhere or do anything.

use rune::{TextEdit, Tx};

use super::Ui;
use crate::app::App;

#[derive(Default)]
pub struct Palette {
    pub query: TextEdit,
    open: bool,
}

impl Palette {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, _tx: &mut Tx) {
        self.open = true;
        self.query.replace_text_recorded("");
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn toggle(&mut self, tx: &mut Tx) {
        if self.open { self.close() } else { self.open(tx) }
    }
}

pub fn view(_app: &App, _ui: &mut Ui) {}
