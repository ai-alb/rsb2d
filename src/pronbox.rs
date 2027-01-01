//! The pronunciation list panel (`rsb` `pronbox/draw.rs`, row layout A), in the place of the settings column: one row per rule,
//! `Play | word | spoken as | LLM | Delete`, a filter, a count, and the buttons. Here: its state, layout and drawing. `proninput.rs`:
//! what the mouse and the keys do.

use std::sync::mpsc::Receiver;

use crate::draw::{rgb, Color, Gfx, Rect};
use crate::editor::Editor;
use crate::field;
use crate::panel::{self, PAD};
use crate::prons::{List, Row};
use crate::pronscan::Scan;

const SMALL: f32 = 12.0 * 1.2;
const HIGH: f32 = 27.0 * 1.2;
const GAP: f32 = 7.0;
const PLAY: f32 = 48.0;
const DELETE: f32 = 62.0;
const LLM: f32 = 44.0;
/// Panel width (`rsb`: 380, zoomed); wider than the settings column, so the text box gives way.
pub const WIDTH: f32 = 380.0 * 1.2;
const FAULT: f32 = 20.0;
const RADIUS: f32 = 6.0 * 1.2;
const BOX: Color = rgb(0x00, 0x1a, 0x20);
const FG: Color = rgb(0x93, 0xa1, 0xa1);
const MUTED: Color = rgb(0x68, 0x7b, 0x7d);
const GREY: Color = rgb(0x7d, 0x8b, 0x8c);
const EDGE: Color = rgb(0x37, 0x4e, 0x53);
const ACCENT: Color = rgb(0x2a, 0xa1, 0x98);
const RED: Color = rgb(0xdc, 0x32, 0x2f);

/// A text box of the panel.
#[derive(Clone, Copy, PartialEq)]
pub enum Field {
    Filter,
    Word(u64),
    Said(u64),
}

/// A place of the panel that the pointer acts on.
#[derive(Clone, Copy, PartialEq)]
pub enum Spot {
    Close,
    Add,
    Import,
    Export,
    Undo,
    KeepMine,
    UseFile,
    Prompt,
    LlmCopy,
    LlmPaste,
    Llm(u64),
    Play(u64),
    Delete(u64),
    In(Field),
}

#[derive(Default)]
pub struct PronBox {
    pub open: bool,
    pub list: List,
    pub filter: Editor,
    /// The box that has the keys; None: the text to read has them.
    pub focus: Option<Field>,
    /// The row whose sample plays.
    pub playing: Option<u64>,
    pub hover: Option<Spot>,
    pub pressed: Option<Spot>,
    /// A mouse selection is being dragged in the box with the keys.
    pub dragging: bool,
    /// The next frame scrolls to the row with the keys.
    pub reveal: bool,
    /// Why something failed.
    pub note: Option<String>,
    /// What the last import, export or undo did.
    pub done: Option<String>,
    /// The pointer is on the panel: `Ctrl` + `V` with no box having the keys pastes an LLM answer.
    pub over: bool,
    /// The word scan of `LLM copy`, and the lookup of a row `LLM`, while they run.
    pub scan: Option<Receiver<Result<Scan, String>>>,
    pub one: Option<Receiver<Result<Scan, String>>>,
    pub area: Rect,
    pub scroll: f32,
    /// Where things were drawn, and the part of each that can be seen.
    spots: Vec<(Rect, Rect, Spot)>,
}

impl PronBox {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.open && self.area.contains(x, y)
    }

    pub fn spot(&self, x: f32, y: f32) -> Option<Spot> {
        // what was drawn stays in `spots` after the panel is closed
        self.spots.iter().filter(|_| self.open).find(|(_, seen, _)| seen.contains(x, y)).map(|s| s.2)
    }

    /// The whole box of `field` as last drawn.
    pub fn place_of(&self, field: Field) -> Option<Rect> {
        self.spots.iter().find(|s| s.2 == Spot::In(field)).map(|s| s.0)
    }

    pub fn editor(&mut self, field: Field) -> Option<&mut Editor> {
        match field {
            Field::Filter => Some(&mut self.filter),
            Field::Word(id) => self.list.rows.iter_mut().find(|r| r.id == id).map(|r| &mut r.word),
            Field::Said(id) => self.list.rows.iter_mut().find(|r| r.id == id).map(|r| &mut r.said),
        }
    }

    /// The row passes the filter, or has the keys.
    fn shown(&self, row: &Row, filter: &str) -> bool {
        filter.is_empty()
            || matches!(self.focus, Some(Field::Word(id) | Field::Said(id)) if id == row.id)
            || row.word.text().to_lowercase().contains(filter)
            || row.said.text().to_lowercase().contains(filter)
    }

    /// Tab: word, spoken as, word of the next shown row; with Shift the other way.
    pub fn tab(&mut self, back: bool) {
        let filter = self.filter.text().trim().to_lowercase();
        let all: Vec<Field> = std::iter::once(Field::Filter)
            .chain(self.list.rows.iter().filter(|r| self.shown(r, &filter)).flat_map(|r| [Field::Word(r.id), Field::Said(r.id)]))
            .collect();
        let Some(now) = all.iter().position(|f| Some(*f) == self.focus) else { return };
        let to = (now + if back { all.len() - 1 } else { 1 }) % all.len();
        self.focus = Some(all[to]);
        self.reveal = true;
    }

    fn put(&mut self, whole: Rect, seen: Rect, spot: Spot) {
        self.spots.push((whole, seen, spot));
    }

    fn button(&mut self, g: &mut Gfx, name: &str, r: Rect, seen: Rect, spot: Spot, ink: Color, chosen: bool) {
        g.round_rect(r, RADIUS, if chosen { ACCENT } else { BOX });
        // destructive: red at rest
        let edge = if matches!(spot, Spot::Delete(_)) { RED } else { EDGE };
        g.round_frame(r, RADIUS, 2.0, if chosen || self.hover == Some(spot) { ACCENT } else { edge });
        g.text(name, r, SMALL, false, true, if chosen { BOX } else { ink });
        self.put(r, seen, spot);
    }

    /// `error`: why the reading of the text failed. `caret_on`: the caret shows now.
    pub fn paint(&mut self, g: &mut Gfx, area: Rect, error: Option<&str>, caret_on: bool) {
        self.area = area;
        self.spots.clear();
        g.round_rect(area, 0.0, panel::GROUND);
        let (left, right) = (area.left + PAD, area.right - PAD);
        let mut y = area.top + PAD;
        g.text("Pronunciation", Rect::new(left, y, right - 80.0, y + HIGH), SMALL, true, false, FG);
        let close = Rect::new(right - 70.0, y, right, y + HIGH);
        self.button(g, "Close", close, close, Spot::Close, FG, false);
        y += HIGH + GAP;
        let filter = Rect::new(left, y, right, y + HIGH);
        let focused = self.focus == Some(Field::Filter);
        field::paint(g, &self.filter, filter, "Filter\u{2026}", FG, focused, self.hover == Some(Spot::In(Field::Filter)), caret_on);
        self.put(filter, filter, Spot::In(Field::Filter));
        y += HIGH + GAP;
        let count = self.list.count();
        g.text(&format!("{count} {}", if count == 1 { "rule" } else { "rules" }), Rect::new(left, y, right, y + FAULT), SMALL, false, false, MUTED);
        y += FAULT + GAP;

        // The buttons, the notes and the hint keep the bottom; the rows have what is between.
        let asking = self.list.merge.asking();
        let bottom = area.bottom - PAD - 209.0 - if asking { HIGH + GAP } else { 0.0 };
        self.rows(g, Rect::new(left, y, right, bottom.max(y + HIGH)), caret_on);
        let mut y = bottom.max(y + HIGH) + GAP;
        // Copy the rules, copy the words to check, paste the answer.
        let third = (right - left - 2.0 * GAP) / 3.0;
        let at = |i: f32| Rect::new(left + i * (third + GAP), y, left + i * (third + GAP) + third, y + HIGH);
        self.button(g, "Copy prompt", at(0.0), at(0.0), Spot::Prompt, FG, false);
        if self.scan.is_some() {
            g.round_rect(at(1.0), RADIUS, BOX);
            g.text("Working\u{2026}", at(1.0), SMALL, false, true, MUTED);
        } else {
            self.button(g, "LLM copy", at(1.0), at(1.0), Spot::LlmCopy, FG, false);
        }
        self.button(g, "LLM paste", at(2.0), at(2.0), Spot::LlmPaste, FG, false);
        y += HIGH + GAP;
        let half = (right - left - GAP) / 2.0;
        let two = |y: f32| (Rect::new(left, y, left + half, y + HIGH), Rect::new(right - half, y, right, y + HIGH));
        let (add, undo) = two(y);
        self.button(g, "Add a word", add, add, Spot::Add, FG, false);
        let label = if self.list.merge.imported { "Undo last import" } else { "Undo last paste" };
        if self.list.merge.can_undo() {
            self.button(g, label, undo, undo, Spot::Undo, FG, false);
        } else {
            g.round_rect(undo, RADIUS, BOX);
            g.text(label, undo, SMALL, false, true, EDGE);
        }
        y += HIGH + GAP;
        let (import, export) = two(y);
        self.button(g, "Import\u{2026}", import, import, Spot::Import, FG, false);
        self.button(g, "Export\u{2026}", export, export, Spot::Export, FG, false);
        y += HIGH + GAP;
        if let Some(done) = self.done.clone() {
            y += g.wrapped(&done, left, y, right - left, SMALL, FG) + GAP;
        }
        if asking {
            let (keep, theirs) = two(y);
            self.button(g, "Keep mine", keep, keep, Spot::KeepMine, FG, false);
            self.button(g, "Use file", theirs, theirs, Spot::UseFile, FG, false);
            y += HIGH + GAP;
        }
        if let Some(why) = self.note.clone().or_else(|| error.map(str::to_owned)) {
            y += g.wrapped(&why, left, y, right - left, SMALL, RED) + GAP;
        }
        let hint = "A word or several, then how to say it: spelled as it sounds, or phonemes as /\u{2026}/.";
        g.wrapped(hint, left, y, right - left, SMALL, MUTED);
    }

    fn rows(&mut self, g: &mut Gfx, view: Rect, caret_on: bool) {
        let faults = self.list.faults();
        let filter = self.filter.text().trim().to_lowercase();
        // Top of each shown row from the start of the list.
        let mut tops = Vec::new();
        let mut height = 0.0;
        for (i, row) in self.list.rows.iter().enumerate() {
            if !self.shown(row, &filter) {
                continue;
            }
            let h = HIGH + GAP + if faults[i].is_some() || self.list.merge.news.contains(&row.id) { FAULT } else { 0.0 };
            tops.push((i, height, h));
            height += h;
        }
        let room = view.bottom - view.top;
        if std::mem::take(&mut self.reveal) {
            if let Some(Field::Word(id) | Field::Said(id)) = self.focus {
                if let Some(&(_, top, h)) = tops.iter().find(|t| self.list.rows[t.0].id == id) {
                    self.scroll = self.scroll.min(top).max(top + h - room);
                }
            }
        }
        self.scroll = self.scroll.clamp(0.0, (height - room).max(0.0));
        let wide = ((view.right - view.left - PLAY - LLM - DELETE - 4.0 * GAP) / 2.0).max(40.0);
        g.clip(view);
        for (i, top, h) in tops {
            let y = view.top + top - self.scroll;
            if y + h < view.top || y > view.bottom {
                continue;
            }
            let row = &self.list.rows[i];
            let id = row.id;
            let has_word = !row.word.text().trim().is_empty();
            let said_text = row.said.text().trim_start();
            // A respelling is grey (the voice guesses its sound), phonemes are not; a fault is red.
            let ink = if faults[i].is_some() {
                RED
            } else if said_text.starts_with('/') {
                FG
            } else {
                GREY
            };
            let seen = |r: Rect| Rect::new(r.left, r.top.max(view.top), r.right, r.bottom.min(view.bottom));
            let play = Rect::new(view.left, y, view.left + PLAY, y + HIGH);
            let word = Rect::new(play.right + GAP, y, play.right + GAP + wide, y + HIGH);
            let said = Rect::new(word.right + GAP, y, word.right + GAP + wide, y + HIGH);
            let delete = Rect::new(view.right - DELETE, y, view.right, y + HIGH);
            let llm = Rect::new(delete.left - GAP - LLM, y, delete.left - GAP, y + HIGH);
            let focus = self.focus;
            let hover = self.hover;
            field::paint(g, &row.word, word, "word", FG, focus == Some(Field::Word(id)), hover == Some(Spot::In(Field::Word(id))), caret_on);
            field::paint(g, &row.said, said, "spoken as", ink, focus == Some(Field::Said(id)), hover == Some(Spot::In(Field::Said(id))), caret_on);
            self.put(word, seen(word), Spot::In(Field::Word(id)));
            self.put(said, seen(said), Spot::In(Field::Said(id)));
            if has_word {
                let on = self.playing == Some(id);
                self.button(g, "Play", play, seen(play), Spot::Play(id), FG, on);
            } else {
                g.round_rect(play, RADIUS, BOX);
                g.text("Play", play, SMALL, false, true, EDGE);
            }
            if has_word {
                self.button(g, "LLM", llm, seen(llm), Spot::Llm(id), FG, false);
            } else {
                g.round_rect(llm, RADIUS, BOX);
                g.text("LLM", llm, SMALL, false, true, EDGE);
            }
            self.button(g, "Delete", delete, seen(delete), Spot::Delete(id), RED, false);
            let under = Rect::new(view.left, y + HIGH + 2.0, view.right, y + HIGH + 2.0 + FAULT);
            if let Some(fault) = &faults[i] {
                g.text(fault, under, SMALL, false, false, RED);
            } else if self.list.merge.news.contains(&id) {
                g.text("new", under, SMALL, true, false, ACCENT);
            }
        }
        g.unclip();
    }
}
