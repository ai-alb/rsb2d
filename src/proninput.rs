//! What the mouse and the keys do in the pronunciation panel, and the sample of a row (`rsb` `readbox.rs` `say`).

use std::sync::mpsc::TryRecvError;
use std::sync::Arc;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_MENU, VK_SHIFT};

use crate::boxinput::held;
use crate::pronbox::{Field, Spot};
use crate::voice::Waker;
use crate::{clipboard, field, pron, pronfile, pronscan, redraw, with_app, Action, App, Owner};

/// The most an LLM answer can be, in UTF-16 units.
const PASTE_MAX: usize = 200_000;

impl App {
    /// Opens the panel. Words selected in the text go into a row (`rsb` key `P`).
    pub fn open_pron(&mut self) {
        self.pron.open = true;
        self.pron.note = self.pron.list.load(self.settings.db(), &self.settings.folder()).err();
        self.pron.filter = Default::default();
        self.pron.done = None;
        self.pron.over = false;
        self.pron.focus = None;
        self.pron.scroll = 0.0;
        let picked = pron::picked(self.text.ed.selected());
        if let Some(word) = picked.filter(|_| self.pron.list.ready()) {
            let id = self.pron.list.place(&word);
            self.pron.focus = Some(Field::Said(id));
            self.pron.reveal = true;
        }
    }

    /// Writes the list if it changed; the voice takes the new rules for what it makes from now on.
    pub fn save_pron(&mut self) {
        match self.pron.list.save(self.settings.db()) {
            Ok(true) => {
                self.pron.note = None;
                pron::set(pron::load(self.settings.db(), None));
            }
            Ok(false) => {}
            Err(e) => self.pron.note = Some(e),
        }
    }

    /// The keys go back to the text to read.
    pub fn leave_field(&mut self) {
        self.pron.focus = None;
        self.save_pron();
    }

    fn stop_sample(&mut self) {
        self.preview.stop();
        self.pron.playing = None;
    }

    /// The button went down on the panel. `double`: it selects a word.
    pub fn pron_press(&mut self, x: f32, y: f32, double: bool) {
        let Some(Spot::In(field)) = self.pron.spot(x, y) else {
            self.leave_field();
            self.pron.pressed = self.pron.spot(x, y);
            return;
        };
        let keep = held(VK_SHIFT.0) && self.pron.focus == Some(field);
        if self.pron.focus != Some(field) {
            self.save_pron();
        }
        self.pron_point(field, x, keep);
        if double {
            if let Some(ed) = self.pron.editor(field) {
                let at = ed.caret();
                ed.select_word(at);
            }
        } else {
            self.pron.dragging = true;
        }
    }

    /// The caret of `field` goes under the pointer.
    fn pron_point(&mut self, field: Field, x: f32, keep: bool) {
        let Some(r) = self.pron.place_of(field) else { return };
        let focused = self.pron.focus == Some(field);
        self.pron.focus = Some(field);
        self.text.dark = false;
        let gfx = &self.gfx;
        if let Some(ed) = self.pron.editor(field) {
            let at = field::at(gfx, ed, r, focused, x);
            ed.go(at, keep);
        }
    }

    pub fn pron_drag(&mut self, x: f32) {
        if let Some(field) = self.pron.focus {
            self.pron_point(field, x, true);
        }
    }

    /// What is left for outside the borrow of the app is given back.
    pub fn pron_release(&mut self, hwnd: HWND, x: f32, y: f32) -> Action {
        self.pron.dragging = false;
        let Some(pressed) = self.pron.pressed.take() else { return Action::None };
        // a button acts only when let go on itself
        if self.pron.spot(x, y) != Some(pressed) {
            return Action::None;
        }
        match pressed {
            Spot::Import if self.pron.list.ready() => return Action::Import,
            Spot::Export if self.pron.list.ready() => {
                let lines = self.pron.list.lines();
                if lines.is_empty() {
                    self.pron.done = Some("No pronunciation rules to export.".to_owned());
                } else {
                    return Action::Export(lines);
                }
            }
            Spot::Prompt => {
                self.pron.done = Some(if clipboard::copy(hwnd, &pronscan::prompt_text()) {
                    "Copied the prompt. Paste it once into the LLM chat, then the words.".to_owned()
                } else {
                    "Could not use the clipboard.".to_owned()
                });
            }
            Spot::LlmCopy if self.pron.list.ready() => self.llm_copy(hwnd),
            Spot::LlmPaste if self.pron.list.ready() => self.llm_paste(hwnd),
            Spot::Llm(id) => self.llm_row(hwnd, id),
            Spot::Undo => {
                let done = self.pron.list.undo_last();
                self.listed(done);
            }
            Spot::KeepMine => {
                let done = self.pron.list.keep_mine();
                self.listed(done);
            }
            Spot::UseFile => {
                let done = self.pron.list.use_file();
                self.listed(done);
            }
            Spot::Close => {
                self.leave_field();
                self.stop_sample();
                self.pron.open = false;
            }
            Spot::Add if self.pron.list.ready() => {
                self.pron.filter = Default::default();
                let id = self.pron.list.add("", "");
                self.pron.focus = Some(Field::Word(id));
                self.pron.reveal = true;
            }
            Spot::Delete(id) => {
                if self.pron.playing == Some(id) {
                    self.stop_sample();
                }
                self.pron.list.rows.retain(|r| r.id != id);
                self.pron.list.dirty = true;
                self.save_pron();
            }
            Spot::Play(id) => {
                self.pron.list.merge.news.remove(&id);
                if self.pron.playing == Some(id) {
                    self.stop_sample();
                } else {
                    self.say(hwnd, id);
                }
            }
            Spot::Add | Spot::Import | Spot::Export | Spot::LlmCopy | Spot::LlmPaste | Spot::In(_) => {}
        }
        Action::None
    }

    /// The list was changed as a whole, or not.
    fn listed(&mut self, done: String) {
        self.pron.done = Some(done);
        self.pron.focus = None;
        self.pron.filter = Default::default();
        self.save_pron();
    }

    fn imported(&mut self, text: &str) {
        let done = self.pron.list.import(text);
        self.listed(done);
    }

    /// A key in the box of the panel that has the keys. True = draw again.
    pub fn pron_key(&mut self, hwnd: HWND, vk: u32) -> bool {
        let Some(at) = self.pron.focus else { return false };
        let shift = held(VK_SHIFT.0);
        // AltGr comes as Ctrl + Alt and types letters
        let ctrl = held(VK_CONTROL.0) && !held(VK_MENU.0);
        match vk {
            // Tab
            0x09 => {
                self.save_pron();
                self.pron.tab(shift);
            }
            _ => {
                let Some(ed) = self.pron.editor(at) else { return false };
                let before = ed.version();
                if !field::key(ed, hwnd, vk, shift, ctrl) {
                    return false;
                }
                let changed = ed.version() != before;
                self.pron_changed(at, changed);
            }
        }
        self.text.dark = false;
        true
    }

    pub fn pron_typed(&mut self, unit: u16) {
        let Some(at) = self.pron.focus else { return };
        // Enter, Esc: done with the box. Here, not on the key: the character would follow into the text.
        if matches!(unit, 13 | 27) {
            self.leave_field();
            return;
        }
        let Some(ed) = self.pron.editor(at) else { return };
        let before = ed.version();
        field::typed(ed, unit);
        let changed = ed.version() != before;
        self.pron_changed(at, changed);
        self.text.dark = false;
    }

    fn pron_changed(&mut self, at: Field, changed: bool) {
        if !changed {
            return;
        }
        if at == Field::Filter {
            self.pron.scroll = 0.0;
        } else {
            if let Field::Word(id) | Field::Said(id) = at {
                self.pron.list.merge.news.remove(&id);
            }
            self.pron.list.dirty = true;
            self.pron.reveal = true;
        }
    }

    /// The paragraphs of the text, for the word scan (none is a heading).
    fn paragraphs(&self) -> Vec<(bool, String)> {
        self.text.ed.text().split('\n').map(|p| (false, p.to_owned())).collect()
    }

    /// `LLM copy`: the words of the text are looked over on a thread.
    fn llm_copy(&mut self, hwnd: HWND) {
        if self.pron.scan.is_some() {
            return;
        }
        // the rows on screen count as rules
        self.save_pron();
        let Some(db) = self.settings.db() else { return };
        match pronscan::skipped(db) {
            Ok(skip) => {
                self.pron.scan = Some(pronscan::start(Waker(hwnd.0 as isize), self.settings.folder(), self.paragraphs(), skip));
                self.pron.done = Some("Looking over the words of the text\u{2026}".to_owned());
            }
            Err(e) => self.pron.note = Some(e),
        }
    }

    /// The `LLM` button of a row: a prompt for its word only.
    fn llm_row(&mut self, hwnd: HWND, id: u64) {
        let Some(row) = self.pron.list.rows.iter().find(|r| r.id == id) else { return };
        let word = row.word.text().trim().to_owned();
        if word.is_empty() {
            return;
        }
        if self.pron.one.is_some() {
            self.pron.done = Some("Still looking up the last word.".to_owned());
            return;
        }
        let key = pronscan::name(&word);
        self.pron.one = pronscan::start_one(Waker(hwnd.0 as isize), self.settings.folder(), self.paragraphs(), word);
        self.pron.done = Some(if self.pron.one.is_some() {
            self.pron.list.merge.asked = Some(key);
            "Looking up the word\u{2026}".to_owned()
        } else {
            "Select one to six words.".to_owned()
        });
    }

    /// `LLM paste`: the answer on the clipboard goes into the list.
    pub fn llm_paste(&mut self, hwnd: HWND) {
        if !self.pron.list.ready() {
            return;
        }
        let Some(text) = clipboard::paste(Some(hwnd), PASTE_MAX) else {
            self.pron.done = Some("The clipboard has no text.".to_owned());
            return;
        };
        match self.pron.list.paste(&text, self.settings.db()) {
            Ok(done) => self.listed(done),
            Err(e) => {
                self.save_pron();
                self.pron.note = Some(e);
            }
        }
    }

    /// A word scan or lookup has ended: its prompt goes on the clipboard.
    pub fn tend_jobs(&mut self, hwnd: HWND) {
        for whole in [true, false] {
            let job = if whole { &mut self.pron.scan } else { &mut self.pron.one };
            let Some(receive) = job else { continue };
            let found = match receive.try_recv() {
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => Err("the scan stopped".to_owned()),
                Ok(found) => found,
            };
            *job = None;
            let done = found.map_err(|e| format!("Cannot look over the words: {e}")).and_then(|found| {
                if found.words.is_empty() && whole {
                    return Ok("No words left to check in this text.".to_owned());
                }
                // a single word marks no word of an earlier copy as checked
                if let Some(db) = self.settings.db() {
                    pronscan::keep_batch(db, &found.words)?;
                }
                if !clipboard::copy(hwnd, &found.prompt) {
                    return Err("Could not use the clipboard.".to_owned());
                }
                Ok(if whole {
                    format!("Copied {} of {} words to check. Paste into an LLM, copy its answer, press LLM paste.", found.words.len(), found.total)
                } else {
                    "Copied the word. Paste it into the LLM chat, then LLM paste.".to_owned()
                })
            });
            if whole && done.is_ok() {
                self.pron.list.merge.asked = None;
            }
            self.pron.done = Some(done.unwrap_or_else(|e| e));
        }
    }

    /// Says the word of row `id`, inside its first paragraph in the text box, else inside a short sentence.
    fn say(&mut self, hwnd: HWND, id: u64) {
        let Some(row) = self.pron.list.rows.iter().find(|r| r.id == id) else { return };
        let word = row.word.text().trim().to_owned();
        if word.is_empty() {
            return;
        }
        self.voice.give_way();
        self.save_pron();
        pron::set(pron::load(self.settings.db(), None));
        let block = self.text.ed.text().split('\n').find(|p| pron::place(p, &word).is_some()).unwrap_or_default();
        let text = pron::sample(block, &word);
        // Only the word is said: the sentence stops after it and the sound starts at it. The words before it are the
        // context the model needs (a word alone is flat), and the click start cuts their sound away.
        let (text, from) = match pron::place(&text, &word) {
            Some((from, to)) => {
                let more = text[to..].chars().any(char::is_alphanumeric);
                (if more { format!("{}.", &text[..to]) } else { text }, Some(from))
            }
            None => (text, None),
        };
        self.panel.failed = None;
        self.preview.chosen = self.settings.chosen.clone();
        self.preview.start(Waker(hwnd.0 as isize), Arc::new(vec![text]), 0, from);
        self.pron.playing = Some(id);
    }

    /// The sample ends with its sentence.
    pub fn tend_sample(&mut self) {
        if let Some(e) = self.preview.poll() {
            self.pron.note = Some(e);
        }
        if self.preview.busy() && self.preview.ended() {
            self.preview.stop();
        }
        if !self.preview.busy() {
            self.pron.playing = None;
        }
    }
}

/// `Import…`: the file dialog sends messages back, so the app is not borrowed while it shows.
pub fn import(hwnd: HWND) {
    let Some(read) = pronfile::pick(&Owner(hwnd.0 as isize)) else { return };
    with_app(|a| match read {
        Ok(text) => a.imported(&text),
        Err(e) => a.pron.done = Some(e),
    });
    redraw(hwnd);
}

/// `Export…`.
pub fn export(hwnd: HWND, lines: &str) {
    let Some(written) = pronfile::save(&Owner(hwnd.0 as isize), lines) else { return };
    let count = lines.lines().count();
    with_app(|a| {
        a.pron.done = Some(match written {
            Ok(()) => format!("Exported {count} {}.", if count == 1 { "rule" } else { "rules" }),
            Err(e) => e,
        });
    });
    redraw(hwnd);
}
