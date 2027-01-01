//! The pronunciation list (`rsb` `pronbox/draw.rs`, row layout A), the main view of the window: a row to add a word, a
//! search box, one row per rule `Hear | word | spoken as | LLM | Delete`, and the buttons. Here: its state, layout and drawing. `proninput.rs`:
//! what the mouse and the keys do.

use std::sync::mpsc::Receiver;

use crate::draw::{rgb, Color, Gfx, Rect};
use crate::editor::Editor;
use crate::field;
use crate::panel::{ACCENT, BOX, EDGE, FG, MUTED, RED};
use crate::prons::{List, Row};
use crate::pronscan::Scan;

const SMALL: f32 = 12.0 * 1.2;
const HIGH: f32 = 27.0 * 1.2;
const GAP: f32 = 7.0;
const PLAY: f32 = 48.0;
const DELETE: f32 = 62.0;
const LLM: f32 = 44.0;
const FAULT: f32 = 20.0;
const RADIUS: f32 = 6.0 * 1.2;
const GREY: Color = rgb(0xa9, 0xad, 0xb6);

/// A text box of the panel.
#[derive(Clone, Copy, PartialEq)]
pub enum Field {
    Filter,
    /// The two boxes of the row that adds.
    NewWord,
    NewSaid,
    Word(u64),
    Said(u64),
}

/// A place of the panel that the pointer acts on.
#[derive(Clone, Copy, PartialEq)]
pub enum Spot {
    Hear,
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
    pub new_word: Editor,
    pub new_said: Editor,
    /// The voice has a rule that is only being heard, not stored.
    pub trial: bool,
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
            Field::NewWord => Some(&mut self.new_word),
            Field::NewSaid => Some(&mut self.new_said),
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

    /// Tab: the add row, the search box, then word, spoken as of each shown row; with Shift the other way.
    pub fn tab(&mut self, back: bool) {
        let filter = self.filter.text().trim().to_lowercase();
        let all: Vec<Field> = [Field::NewWord, Field::NewSaid, Field::Filter]
            .into_iter()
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
        g.text(name, r, SMALL, chosen, true, if chosen { FG } else { ink });
        self.put(r, seen, spot);
    }

    /// `caret_on`: the caret shows now.
    pub fn paint(&mut self, g: &mut Gfx, area: Rect, caret_on: bool) {
        self.area = area;
        self.spots.clear();
        let (left, right) = (area.left, area.right);
        let mut y = area.top;
        g.text("Pronunciation", Rect::new(left, y, right - 100.0, y + FAULT), SMALL, true, false, FG);
        let count = self.list.count();
        g.text(&format!("{count} {}", if count == 1 { "rule" } else { "rules" }), Rect::new(right - 90.0, y, right, y + FAULT), SMALL, false, false, MUTED);
        y += FAULT + GAP;

        // the add row: word, spoken as, Hear, Add
        let wide = ((right - left - 2.0 * PLAY - 3.0 * GAP) / 2.0).max(40.0);
        let word = Rect::new(left, y, left + wide, y + HIGH);
        let said = Rect::new(word.right + GAP, y, word.right + GAP + wide, y + HIGH);
        let hear = Rect::new(said.right + GAP, y, said.right + GAP + PLAY, y + HIGH);
        let add = Rect::new(right - PLAY, y, right, y + HIGH);
        for (field, r, hint) in [(Field::NewWord, word, "Word"), (Field::NewSaid, said, "Spoken as")] {
            let (focused, hover) = (self.focus == Some(field), self.hover == Some(Spot::In(field)));
            let ed = if field == Field::NewWord { &self.new_word } else { &self.new_said };
            field::paint(g, ed, r, hint, FG, focused, hover, caret_on);
            self.put(r, r, Spot::In(field));
        }
        self.button(g, "Hear", hear, hear, Spot::Hear, FG, false);
        self.button(g, "Add", add, add, Spot::Add, FG, false);
        y += HIGH + GAP;
        y += g.wrapped("A word or several, then how to say it: spelled as it sounds, or phonemes as /\u{2026}/.", left, y, right - left, SMALL, MUTED) + GAP;

        let filter = Rect::new(left, y, right, y + HIGH);
        let focused = self.focus == Some(Field::Filter);
        field::paint(g, &self.filter, filter, "Search\u{2026}", FG, focused, self.hover == Some(Spot::In(Field::Filter)), caret_on);
        self.put(filter, filter, Spot::In(Field::Filter));
        y += HIGH + GAP;

        // The buttons and the notes keep the bottom; the rows have what is between.
        let asking = self.list.merge.asking();
        let messages = if self.done.is_some() || self.note.is_some() { 2.0 * FAULT } else { 0.0 };
        let below = 2.0 * (HIGH + GAP) + messages + if asking { HIGH + GAP } else { 0.0 };
        let bottom = (area.bottom - below).max(y + HIGH);
        self.rows(g, Rect::new(left, y, right, bottom), caret_on);
        let mut y = bottom + GAP;
        let third = (right - left - 2.0 * GAP) / 3.0;
        let at = |i: f32, y: f32| Rect::new(left + i * (third + GAP), y, left + i * (third + GAP) + third, y + HIGH);
        let import = at(0.0, y);
        let export = at(1.0, y);
        let undo = at(2.0, y);
        self.button(g, "Import\u{2026}", import, import, Spot::Import, FG, false);
        self.button(g, "Export\u{2026}", export, export, Spot::Export, FG, false);
        let label = if self.list.merge.imported { "Undo last import" } else { "Undo last paste" };
        if self.list.merge.can_undo() {
            self.button(g, label, undo, undo, Spot::Undo, FG, false);
        } else {
            g.round_rect(undo, RADIUS, BOX);
            g.text(label, undo, SMALL, false, true, MUTED);
        }
        y += HIGH + GAP;
        self.button(g, "Copy prompt", at(0.0, y), at(0.0, y), Spot::Prompt, FG, false);
        if self.scan.is_some() {
            g.round_rect(at(1.0, y), RADIUS, BOX);
            g.text("Working\u{2026}", at(1.0, y), SMALL, false, true, MUTED);
        } else {
            self.button(g, "LLM copy", at(1.0, y), at(1.0, y), Spot::LlmCopy, FG, false);
        }
        self.button(g, "LLM paste", at(2.0, y), at(2.0, y), Spot::LlmPaste, FG, false);
        y += HIGH + GAP;
        if asking {
            let (keep, theirs) = (at(0.0, y), at(1.0, y));
            self.button(g, "Keep mine", keep, keep, Spot::KeepMine, FG, false);
            self.button(g, "Use file", theirs, theirs, Spot::UseFile, FG, false);
            y += HIGH + GAP;
        }
        if let Some(done) = self.done.clone() {
            y += g.wrapped(&done, left, y, right - left, SMALL, FG) + GAP;
        }
        if let Some(why) = self.note.clone() {
            g.wrapped(&why, left, y, right - left, SMALL, RED);
        }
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
                self.button(g, "Hear", play, seen(play), Spot::Play(id), FG, on);
            } else {
                g.round_rect(play, RADIUS, BOX);
                g.text("Hear", play, SMALL, false, true, MUTED);
            }
            if has_word {
                self.button(g, "LLM", llm, seen(llm), Spot::Llm(id), FG, false);
            } else {
                g.round_rect(llm, RADIUS, BOX);
                g.text("LLM", llm, SMALL, false, true, MUTED);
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
