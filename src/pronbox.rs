//! The pronunciation list (`rsb` `pronbox/draw.rs`, row layout A), the main view of the window: a row to add a word, a
//! search box, one row per rule `Hear | word | spoken as | LLM | Delete`, and the buttons. Here: its state, layout and drawing. `proninput.rs`:
//! what the mouse and the keys do.

use std::sync::mpsc::Receiver;

use crate::draw::{rgb, Color, Gfx, Rect};
use crate::editor::Editor;
use crate::field;
use crate::icons::{self, Seg};
use crate::panel::{group, ACCENT, BOX, BUTTON, EDGE, FG, MUTED, ON_ACCENT, RADIUS, RED};
use crate::prons::{List, Row};
use crate::pronscan::Scan;

const SMALL: f32 = 13.0;
const HIGH: f32 = BUTTON;
const GAP: f32 = 6.0;
const FAULT: f32 = 20.0;
const ICON: f32 = 18.0;
const GREY: Color = rgb(0x8a, 0x96, 0xa8);
/// Room above and below a row, and at its sides.
const ROW: (f32, f32) = (4.0, 8.0);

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

    fn tint(&self, spot: Spot) -> bool {
        self.hover == Some(spot)
    }

    /// An icon alone, its name as tooltip. `chosen`: filled.
    #[allow(clippy::too_many_arguments)]
    fn icon_button(&mut self, g: &mut Gfx, icon: &'static [Seg], name: &str, r: Rect, seen: Rect, spot: Spot, ink: Color, chosen: bool) {
        if chosen {
            g.round_rect(r, RADIUS, ACCENT);
        } else if self.tint(spot) {
            g.round_rect(r, RADIUS, EDGE);
        }
        g.icon(icon, r, ICON, if chosen { ON_ACCENT } else { ink });
        g.tip(seen, name);
        self.put(r, seen, spot);
    }

    /// A box with an icon and a word.
    fn word_button(&mut self, g: &mut Gfx, icon: &'static [Seg], name: &str, tip: &str, r: Rect, spot: Spot) {
        g.round_rect(r, RADIUS, if self.tint(spot) { EDGE } else { BOX });
        g.round_frame(r, RADIUS, 1.0, EDGE);
        g.icon(icon, Rect::new(r.left + 10.0, r.top, r.left + 26.0, r.bottom), 16.0, FG);
        g.text(name, Rect::new(r.left + 32.0, r.top, r.right, r.bottom), SMALL, false, false, FG);
        g.tip(r, tip);
        self.put(r, r, spot);
    }

    fn text_button(&mut self, g: &mut Gfx, name: &str, r: Rect, spot: Spot) {
        g.round_rect(r, RADIUS, if self.tint(spot) { EDGE } else { BOX });
        g.round_frame(r, RADIUS, 1.0, EDGE);
        g.text(name, r, SMALL, false, true, FG);
        self.put(r, r, spot);
    }

    /// `caret_on`: the caret shows now.
    pub fn paint(&mut self, g: &mut Gfx, area: Rect, caret_on: bool) {
        self.area = area;
        self.spots.clear();
        let (left, right) = (area.left, area.right);
        let mut y = area.top;

        // the add row: word, spoken as, Hear, Add
        let wide = ((right - left - 2.0 * HIGH - 3.0 * GAP) / 2.0).max(40.0);
        let word = Rect::new(left, y, left + wide, y + HIGH);
        let said = Rect::new(word.right + GAP, y, word.right + GAP + wide, y + HIGH);
        let hear = Rect::new(said.right + GAP, y, said.right + GAP + HIGH, y + HIGH);
        let add = Rect::new(right - HIGH, y, right, y + HIGH);
        for (field, r, hint) in [(Field::NewWord, word, "Word"), (Field::NewSaid, said, "Spoken as")] {
            let (focused, hover) = (self.focus == Some(field), self.tint(Spot::In(field)));
            let ed = if field == Field::NewWord { &self.new_word } else { &self.new_said };
            field::paint(g, ed, r, hint, FG, focused, hover, true, caret_on);
            self.put(r, r, Spot::In(field));
        }
        g.tip(said, "Spelled as it sounds, or phonemes as /\u{2026}/");
        g.round_rect(hear, RADIUS, BOX);
        g.round_frame(hear, RADIUS, 1.0, EDGE);
        self.icon_button(g, icons::VOLUME, "Hear", hear, hear, Spot::Hear, FG, false);
        self.icon_button(g, icons::PLUS, "Add", add, add, Spot::Add, FG, true);
        y += HIGH + 10.0;

        let search = Rect::new(left, y, right, y + HIGH);
        let focused = self.focus == Some(Field::Filter);
        g.round_rect(search, RADIUS, BOX);
        g.round_frame(search, RADIUS, 1.0, if focused || self.tint(Spot::In(Field::Filter)) { ACCENT } else { EDGE });
        g.icon(icons::SEARCH, Rect::new(left + 10.0, y, left + 26.0, y + HIGH), 16.0, MUTED);
        let filter = Rect::new(left + 26.0, y, right, y + HIGH);
        field::paint(g, &self.filter, filter, "Search", FG, focused, false, false, caret_on);
        self.put(filter, filter, Spot::In(Field::Filter));
        y += HIGH + 10.0;

        // The buttons and the notes keep the bottom; the rows have what is between.
        let asking = self.list.merge.asking();
        let messages = if self.done.is_some() || self.note.is_some() { 2.0 * FAULT } else { 0.0 };
        let tools = HIGH + 6.0;
        let below = 10.0 + tools + messages + if asking { HIGH + GAP } else { 0.0 };
        let bottom = (area.bottom - below).max(y + HIGH);
        self.rows(g, Rect::new(left, y, right, bottom), caret_on);
        let mut y = bottom + 10.0;

        group(g, Rect::new(left, y, left + 3.0 * HIGH + 10.0, y + tools));
        let at = |i: f32| Rect::new(left + 3.0 + i * (HIGH + 2.0), y + 3.0, left + 3.0 + i * (HIGH + 2.0) + HIGH, y + 3.0 + HIGH);
        self.icon_button(g, icons::DOWNLOAD, "Import", at(0.0), at(0.0), Spot::Import, FG, false);
        self.icon_button(g, icons::UPLOAD, "Export", at(1.0), at(1.0), Spot::Export, FG, false);
        let label = if self.list.merge.imported { "Undo last import" } else { "Undo last paste" };
        if self.list.merge.can_undo() {
            self.icon_button(g, icons::ARROW_BACK_UP, label, at(2.0), at(2.0), Spot::Undo, FG, false);
        } else {
            g.icon(icons::ARROW_BACK_UP, at(2.0), ICON, MUTED);
            g.tip(at(2.0), label);
        }

        let mut x = right;
        for (icon, name, tip, spot) in [
            (icons::CLIPBOARD, "Paste", "Paste the LLM answer", Spot::LlmPaste),
            (icons::COPY, "Words", "Copy words for the LLM", Spot::LlmCopy),
            (icons::MESSAGE, "Prompt", "Copy the LLM prompt", Spot::Prompt),
        ] {
            let working = spot == Spot::LlmCopy && self.scan.is_some();
            let name = if working { "Working\u{2026}" } else { name };
            let r = Rect::new(x - (44.0 + g.width(name, SMALL)), y + 3.0, x, y + 3.0 + HIGH);
            x = r.left - GAP;
            if working {
                g.round_rect(r, RADIUS, BOX);
                g.text(name, r, SMALL, false, true, MUTED);
            } else {
                self.word_button(g, icon, name, tip, r, spot);
            }
        }
        y += tools + GAP;
        if asking {
            let keep = Rect::new(left, y, left + 110.0, y + HIGH);
            let theirs = Rect::new(keep.right + GAP, y, keep.right + GAP + 110.0, y + HIGH);
            self.text_button(g, "Keep mine", keep, Spot::KeepMine);
            self.text_button(g, "Use file", theirs, Spot::UseFile);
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
            let h = HIGH + 2.0 * ROW.0 + 1.0 + if faults[i].is_some() || self.list.merge.news.contains(&row.id) { FAULT } else { 0.0 };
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
        let wide = ((view.right - view.left - 2.0 * ROW.1 - 3.0 * HIGH - 4.0 * GAP) / 2.0).max(40.0);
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
            let seen = |r: Rect| Rect::new(r.left, r.top.max(view.top), r.right, r.bottom.min(view.bottom).max(r.top.max(view.top)));
            let line = y + h - 1.0;
            g.round_rect(Rect::new(view.left, line, view.right, line + 1.0), 0.0, EDGE);
            let y = y + ROW.0;
            let play = Rect::new(view.left + ROW.1, y, view.left + ROW.1 + HIGH, y + HIGH);
            let word = Rect::new(play.right + GAP, y, play.right + GAP + wide, y + HIGH);
            let said = Rect::new(word.right + GAP, y, word.right + GAP + wide, y + HIGH);
            let delete = Rect::new(view.right - ROW.1 - HIGH, y, view.right - ROW.1, y + HIGH);
            let llm = Rect::new(delete.left - GAP - HIGH, y, delete.left - GAP, y + HIGH);
            // a row shows plain words; the box comes with the pointer or the keys
            for (field, r) in [(Field::Word(id), word), (Field::Said(id), said)] {
                let focused = self.focus == Some(field);
                if focused || self.tint(Spot::In(field)) {
                    g.round_rect(r, RADIUS, BOX);
                    g.round_frame(r, RADIUS, 1.0, ACCENT);
                }
            }
            let row = &self.list.rows[i];
            field::paint(g, &row.word, word, "word", FG, self.focus == Some(Field::Word(id)), false, false, caret_on);
            field::paint(g, &row.said, said, "spoken as", ink, self.focus == Some(Field::Said(id)), false, false, caret_on);
            self.put(word, seen(word), Spot::In(Field::Word(id)));
            self.put(said, seen(said), Spot::In(Field::Said(id)));
            if has_word {
                let on = self.playing == Some(id);
                self.icon_button(g, icons::VOLUME, "Hear", play, seen(play), Spot::Play(id), FG, on);
                self.icon_button(g, icons::SPARKLES, "Ask LLM", llm, seen(llm), Spot::Llm(id), FG, false);
            } else {
                g.icon(icons::VOLUME, play, ICON, MUTED);
                g.icon(icons::SPARKLES, llm, ICON, MUTED);
            }
            // destructive: red at rest
            self.icon_button(g, icons::TRASH, "Delete", delete, seen(delete), Spot::Delete(id), RED, false);
            let under = Rect::new(view.left + ROW.1, y + HIGH + 2.0, view.right, y + HIGH + 2.0 + FAULT);
            if let Some(fault) = &faults[i] {
                g.text(fault, under, SMALL, false, false, RED);
            } else if self.list.merge.news.contains(&id) {
                g.text("new", under, SMALL, true, false, ACCENT);
            }
        }
        g.unclip();
    }
}
