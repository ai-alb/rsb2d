//! Which view is under the top of the window, and the row that adds a pronunciation.

use windows::Win32::Foundation::HWND;

use crate::install;
use crate::panel::View;
use crate::pronbox::Field;
use crate::prons::{self, filled};
use crate::{pron, App};

impl App {
    /// Shows `view`. Coming to the pronunciation list, words selected in the text go into the add row (`rsb` key `P`).
    pub fn show_view(&mut self, view: View) {
        let picked = pron::picked(self.text.ed.selected()).filter(|_| self.panel.view == View::Text);
        if self.panel.view == View::Pron && view != View::Pron {
            self.leave_field();
            self.stop_sample();
        }
        self.panel.view = view;
        if view == View::Settings {
            self.panel.voice_dlls = install::dlls();
            self.panel.voice_installed = install::installed();
        }
        self.panel.scroll = 0.0;
        self.pron.open = view == View::Pron;
        self.pron.over = false;
        if view != View::Pron {
            return;
        }
        if !self.pron.list.ready() {
            self.load_pron();
        }
        if let Some(word) = picked {
            self.pron.new_word = filled(&word);
            self.pron.new_said = Default::default();
            self.pron.focus = Some(Field::NewSaid);
        }
    }

    /// Reads the list, and the sounds of the voice in the folder; again after the folder changed.
    pub fn load_pron(&mut self) {
        self.pron.note = self.pron.list.load(self.settings.db(), &self.settings.folder()).err();
    }

    /// The word and what it is spoken as, of the add row; None = one of them is empty, and that box gets the keys.
    fn new_rule(&mut self) -> Option<(String, String)> {
        let word = self.pron.new_word.text().split_whitespace().collect::<Vec<_>>().join(" ");
        let said = self.pron.new_said.text().trim().to_owned();
        if word.is_empty() || said.is_empty() {
            self.pron.focus = Some(if word.is_empty() { Field::NewWord } else { Field::NewSaid });
            return None;
        }
        if let Some(why) = prons::fault(&word, &said, self.pron.list.known.as_ref()) {
            self.pron.note = Some(why);
            return None;
        }
        self.pron.note = None;
        Some((word, said))
    }

    /// `Add` / Enter: the rule goes into the list; a word already there takes the new reading.
    pub fn add_new(&mut self) {
        if !self.pron.list.ready() {
            return;
        }
        let Some((word, said)) = self.new_rule() else { return };
        let id = self.pron.list.place(&word);
        if let Some(row) = self.pron.list.rows.iter_mut().find(|r| r.id == id) {
            row.said = filled(&said);
        }
        self.pron.list.dirty = true;
        self.pron.filter = Default::default();
        self.pron.new_word = Default::default();
        self.pron.new_said = Default::default();
        self.pron.focus = Some(Field::NewWord);
        self.save_pron();
    }

    /// `Hear` of the add row: with the new reading if there is one, else the word as it is said now.
    pub fn hear_new(&mut self, hwnd: HWND) {
        let word = self.pron.new_word.text().split_whitespace().collect::<Vec<_>>().join(" ");
        if self.pron.new_said.text().trim().is_empty() {
            self.say_word(hwnd, &word, String::new());
        } else if let Some((word, said)) = self.new_rule() {
            self.say_word(hwnd, &word, format!("{word} = {said}\n"));
        }
    }
}
