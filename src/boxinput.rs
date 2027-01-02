//! What the keys and the mouse do in the text box, and the reading of its text (`rsb` `readbox.rs`, `frame.rs`).

use std::sync::Arc;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};

use crate::pagemark::{self, Spot};
use crate::panel::View;
use crate::textbox::Lit;
use crate::voice::Waker;
use crate::{clipboard, pron, App};

/// The most a paste takes, in UTF-16 units.
const PASTE_MAX: usize = 1_000_000;

pub fn held(vk: u16) -> bool {
    unsafe { GetKeyState(i32::from(vk)) < 0 }
}

impl App {
    /// A key while nothing else takes it. True = draw again.
    pub fn key(&mut self, hwnd: HWND, vk: u32) -> bool {
        let shift = held(VK_SHIFT.0);
        // AltGr comes as Ctrl + Alt and types letters
        let ctrl = held(VK_CONTROL.0) && !held(VK_MENU.0);
        // the text box is not on screen: only an LLM answer is taken, over the pronunciation list
        if self.panel.view != View::Text {
            let paste = vk == 0x56 && ctrl && self.pron.open && self.pron.over;
            if paste {
                self.llm_paste(hwnd);
            }
            return paste;
        }
        let before = self.text.ed.version();
        match vk {
            // Page Up, Page Down, Up, Down
            0x21 => self.text.up_down(-self.text.page_lines(), shift),
            0x22 => self.text.up_down(self.text.page_lines(), shift),
            0x26 => self.text.up_down(-1.0, shift),
            0x28 => self.text.up_down(1.0, shift),
            // End, Home: of the line, with Ctrl of the text
            0x23 | 0x24 => {
                if ctrl {
                    let to = if vk == 0x23 { self.text.ed.text().len() } else { 0 };
                    self.text.ed.go(to, shift);
                    self.text.touched();
                } else {
                    self.text.line_end(vk == 0x23, shift);
                }
            }
            0x25 | 0x27 => {
                self.text.ed.step(vk == 0x25, shift);
                self.text.touched();
            }
            0x2E => {
                self.text.ed.delete();
                self.text.touched();
            }
            0x41 if ctrl => self.text.ed.select_all(),
            // C, X
            0x43 | 0x58 if ctrl && !self.text.ed.selected().is_empty() => {
                if clipboard::copy(hwnd, self.text.ed.selected()) && vk == 0x58 {
                    self.text.ed.replace("");
                    self.text.touched();
                }
            }
            0x56 if ctrl => {
                let Some(text) = clipboard::paste(Some(hwnd), PASTE_MAX) else { return false };
                self.text.ed.replace(&text);
                self.text.touched();
            }
            _ => return false,
        }
        self.edited(before);
        true
    }

    /// One UTF-16 unit of typed text.
    pub fn typed(&mut self, unit: u16) {
        if self.panel.view != View::Text {
            return;
        }
        let before = self.text.ed.version();
        self.text.ed.type_unit(unit);
        self.text.touched();
        self.edited(before);
    }

    /// A changed text ends its reading: the places of the sentences are no longer true.
    fn edited(&mut self, before: u32) {
        if self.text.ed.version() != before {
            self.stop_reading();
        }
    }

    pub fn box_press(&mut self, x: f32, y: f32) {
        let at = self.text.at(x, y);
        self.text.ed.go(at, held(VK_SHIFT.0));
        self.text.touched();
        self.text.dragging = true;
    }

    /// True = the selection changed.
    pub fn box_drag(&mut self, x: f32, y: f32) -> bool {
        let at = self.text.at(x, y);
        if at == self.text.ed.caret() {
            return false;
        }
        self.text.ed.go(at, true);
        self.text.touched();
        true
    }

    /// A click without a drag (`rsb` `read_from`): while reading it goes on from there, with Alt it starts there.
    pub fn box_release(&mut self, hwnd: HWND) {
        self.text.dragging = false;
        if !self.text.ed.selected().is_empty() {
            return;
        }
        let at = self.text.ed.caret();
        if self.voice.busy() {
            let (block, byte) = self.block_of(at);
            self.voice.seek(block, byte);
            self.stop_sample();
        } else if held(VK_MENU.0) {
            self.start_reading(hwnd, at, true);
        }
    }

    pub fn box_double(&mut self, x: f32, y: f32) {
        let at = self.text.at(x, y);
        self.text.ed.select_word(at);
        self.text.touched();
    }

    /// The paragraph (line of the text) that holds byte `at`, and the byte in it.
    fn block_of(&self, at: usize) -> (usize, usize) {
        let block = self.lines.partition_point(|&start| start <= at).saturating_sub(1);
        (block, at - self.lines.get(block).copied().unwrap_or(0))
    }

    /// Reads from the paragraph of byte `at`, or (`exact`) from the word there.
    fn start_reading(&mut self, hwnd: HWND, at: usize, exact: bool) {
        let text = self.text.ed.text();
        if text.trim().is_empty() {
            return;
        }
        crate::tell::hush();
        let blocks: Vec<String> = text.split('\n').map(str::to_owned).collect();
        let mut from = 0;
        self.lines = blocks
            .iter()
            .map(|b| {
                let start = from;
                from += b.len() + 1;
                start
            })
            .collect();
        let (block, byte) = self.block_of(at);
        self.preview.stop();
        self.read_at = None;
        self.panel.failed = None;
        self.voice.chosen = self.settings.chosen.clone();
        pron::set(pron::load(self.settings.db(), None));
        self.voice.start(Waker(hwnd.0 as isize), Arc::new(blocks), block, exact.then_some(byte));
    }

    /// The Play button: pause or go on while the voice reads, else read from the top of the box.
    pub fn play(&mut self, hwnd: HWND) {
        if self.voice.busy() {
            self.toggle_pause();
        } else {
            self.start_reading(hwnd, self.text.first_seen(), false);
        }
    }

    /// Pause or go on. Going on ends a sample, also one still loading: it would take the reading's sound (R44).
    pub fn toggle_pause(&mut self) {
        self.voice.toggle_pause();
        if !self.voice.paused() {
            self.stop_sample();
        }
    }

    /// Another app's text, read to its end with nothing more to come: the engine and its model are let go (R46).
    pub fn finish_other(&mut self) {
        if self.other && self.voice.busy() && !self.reading() {
            self.halt();
        }
    }

    /// Text of another app: it takes the place of the box's text and is read from its start.
    pub fn read_other(&mut self, hwnd: HWND, text: &str) {
        self.halt();
        self.text.ed.select_all();
        self.text.ed.replace(text);
        self.text.ed.go(0, false);
        self.text.touched();
        self.other = true;
        self.start_reading(hwnd, 0, false);
    }

    /// Stops, and drops any text of another app that is still on its way.
    pub fn stop_reading(&mut self) {
        crate::other::newer();
        self.halt();
    }

    /// Ends the reading only: a newer ask that is on its way is still read.
    fn halt(&mut self) {
        self.other = false;
        self.more = None;
        self.nvim = None;
        crate::other::forget_next();
        self.voice.stop();
        self.read_at = None;
        pagemark::show(None);
        // the floating bar's play / pause icon; only marked for painting, so safe inside the borrow of the app
        if let Some(bar) = self.bar {
            let _ = unsafe { InvalidateRect(Some(bar), None, false) };
        }
    }

    /// At the end of another app's lines in view: on to the next ones.
    pub fn read_on(&mut self, hwnd: HWND) {
        if self.other && self.voice.ended() && !crate::other::fetching() {
            // kept until the next screen is read: a jump back while it is taken must still come to it
            if let Some(more) = &self.more {
                match more.copy() {
                    Some(copy) => crate::other::next(hwnd, copy),
                    // the app no longer gives its text: the reading ends here
                    None => self.more = None,
                }
            }
        }
    }

    /// There is no next screen: the marks and the engine go.
    pub fn end_next(&mut self) {
        self.more = None;
        self.mark_page();
        self.finish_other();
    }

    /// Something is being read or paused, or the next screen is on its way. A finished reading waits with the voice
    /// still busy: that does not count.
    pub fn reading(&self) -> bool {
        self.voice.busy() && (!self.voice.ended() || self.more.is_some() || crate::other::fetching())
    }

    /// The reading thread has something new.
    pub fn on_voice(&mut self) {
        self.tend_sample();
        if let Some(r) = self.voice.announce() {
            let base = self.lines.get(r.block).copied().unwrap_or(0);
            let (from, to) = (base + r.from, base + r.to);
            // the first sentence, or one after Previous / Next: always; else only while the last one is still on screen
            let follow = r.first || self.read_at.is_some_and(|(a, b)| self.text.shows(a, b));
            self.read_at = Some((from, to));
            if follow {
                self.text.follow(from, to, r.first);
            }
        }
        if let Some(e) = self.voice.poll() {
            self.panel.failed = Some(e);
        }
        if !self.voice.busy() {
            self.read_at = None;
        }
    }

    /// Text of another app: the sentence and the word go to the marks on its page.
    pub fn mark_page(&self) {
        if !self.other {
            return;
        }
        let way = self.settings.highlight;
        let word = self.voice.word().map(|(block, r)| {
            let base = self.lines.get(block).copied().unwrap_or(0);
            (base + r.start, base + r.end)
        });
        pagemark::show(self.read_at.filter(|_| way < 3 && self.reading()).map(|sentence| Spot { sentence, word, way }));
    }

    /// nvim's cursor goes to the line of the word being said, which it underlines unless `Highlight` is off.
    pub fn follow_nvim(&mut self) {
        if !self.other || self.nvim.is_none() {
            return;
        }
        let word = self.voice.word().map(|(block, r)| {
            let base = self.lines.get(block).copied().unwrap_or(0);
            (base + r.start, base + r.end)
        });
        let Some(from) = word.map(|w| w.0).or_else(|| self.read_at.map(|(from, _)| from)) else { return };
        let to = word.map(|w| w.1).filter(|_| self.settings.highlight < 3);
        if let Some(place) = &mut self.nvim {
            place.follow(self.text.ed.text(), from, to);
        }
    }

    /// The word being said, or its sentence when the model gave no word times.
    pub fn lit(&self) -> Option<Lit> {
        let way = self.settings.highlight;
        if way >= 3 {
            return None;
        }
        let word = self.voice.word().map(|(block, r)| {
            let base = self.lines.get(block).copied().unwrap_or(0);
            (base + r.start, base + r.end)
        });
        word.or_else(|| self.read_at.filter(|_| self.voice.wordless())).map(|(a, b)| (a, b, way))
    }
}
