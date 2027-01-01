//! The top of the window (reading bar, then the buttons for other apps and the two views) and what `Text` and `Settings`
//! put under it. Laid out while it is drawn; the places drawn are what the pointer is tested against.

use crate::draw::{rgb, Color, Gfx, Rect};
use crate::settings::{self, Settings};
use crate::voice;

pub const PAD: f32 = 16.0;
const TEXT: f32 = 14.0;
const SMALL: f32 = 13.0;
const LINE: f32 = 22.0;
const BUTTON: f32 = 34.0;
const GAP: f32 = 6.0;
const RADIUS: f32 = 7.0;
const BORDER: f32 = 1.5;
const KNOB: f32 = 7.0;
const VALUE: f32 = 52.0;

/// Own look: neutral dark with one blue accent.
pub const GROUND: Color = rgb(0x16, 0x17, 0x1a);
pub const BOX: Color = rgb(0x20, 0x22, 0x27);
pub const FG: Color = rgb(0xe4, 0xe5, 0xe8);
pub const MUTED: Color = rgb(0x8b, 0x8f, 0x99);
pub const EDGE: Color = rgb(0x34, 0x37, 0x3f);
pub const ACCENT: Color = rgb(0x4c, 0x7d, 0xf0);
pub const RED: Color = rgb(0xe5, 0x53, 0x4b);

/// What is under the top of the window.
#[derive(Clone, Copy, PartialEq, Default)]
pub enum View {
    #[default]
    Pron,
    Text,
    Settings,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Hit {
    Choose,
    DefaultFolder,
    SpeedDown,
    SpeedUp,
    Volume,
    Highlight(usize),
    Play,
    Previous,
    Next,
    Stop,
    ReadSelection,
    ClickRead,
    ShowText,
    ShowSettings,
    Close,
}

/// What Alt + wheel changes where the pointer is.
#[derive(Clone, Copy, PartialEq)]
pub enum Row {
    Speed,
    Volume,
    Highlight,
}

/// What the buttons of the top show.
#[derive(Clone, Copy)]
pub struct State {
    pub busy: bool,
    pub paused: bool,
    /// `Click to read` waits for its click.
    pub armed: bool,
}

#[derive(Default)]
pub struct Panel {
    hits: Vec<(Rect, Hit)>,
    rows: Vec<(Rect, Row)>,
    volume_track: Rect,
    pub view: View,
    pub hover: Option<Hit>,
    /// Of the settings.
    pub scroll: f32,
    /// Height of the settings and of their room.
    height: f32,
    room: f32,
    pub missing: Vec<&'static str>,
    /// Why something could not be read.
    pub failed: Option<String>,
}

impl Panel {
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h)
    }

    pub fn row(&self, x: f32, y: f32) -> Option<Row> {
        self.rows.iter().find(|(r, _)| r.contains(x, y)).map(|(_, row)| *row)
    }

    /// The pointer at `x` drags the volume slider.
    pub fn drag(&self, x: f32, s: &mut Settings) {
        let width = self.volume_track.right - self.volume_track.left;
        if width <= 0.0 {
            return;
        }
        let share = ((x - self.volume_track.left) / width).clamp(0.0, 1.0);
        let range = settings::VOLUME;
        s.volume = settings::stepped(range.start() + share * (range.end() - range.start()), &range, settings::VOLUME_STEP);
    }

    pub fn scroll_by(&mut self, points: f32) {
        self.scroll = (self.scroll + points).clamp(0.0, (self.height - self.room).max(0.0));
    }

    /// Draws the top, and the view's own part. Gives the room left for the text box or the pronunciation list.
    pub fn paint(&mut self, g: &mut Gfx, s: &Settings, size: (f32, f32), state: State) -> Rect {
        self.hits.clear();
        self.rows.clear();
        let (left, right) = (PAD, (size.0 - PAD).max(PAD + 100.0));
        let mut y = PAD;
        y = self.bar(g, s, left, right, y, state);

        let quarter = (right - left - 3.0 * GAP) / 4.0;
        let four = [
            ("Read selection", Hit::ReadSelection, false),
            ("Click to read", Hit::ClickRead, state.armed),
            ("Text", Hit::ShowText, self.view == View::Text),
            ("Settings", Hit::ShowSettings, self.view == View::Settings),
        ];
        for (i, (name, hit, chosen)) in four.into_iter().enumerate() {
            let x = left + i as f32 * (quarter + GAP);
            self.button(g, name, Rect::new(x, y, x + quarter, y + BUTTON), hit, chosen);
        }
        y += BUTTON + GAP;

        let missing = (!self.missing.is_empty()).then(|| format!("Voice files are missing: open Settings. ({})", self.missing.join(", ")));
        for why in [missing, self.failed.clone(), s.error.clone()].into_iter().flatten() {
            y += g.wrapped(&why, left, y, right - left, SMALL, RED) + GAP;
        }
        g.round_rect(Rect::new(left, y + 2.0, right, y + 3.0), 0.0, EDGE);
        y += 5.0 + GAP;

        let bottom = (size.1 - PAD).max(y + 60.0);
        if self.view != View::Pron {
            let name = if self.view == View::Text { "Text" } else { "Settings" };
            g.text(name, Rect::new(left, y, right - 90.0, y + BUTTON), TEXT, true, false, FG);
            self.button(g, "Close", Rect::new(right - 80.0, y, right, y + BUTTON), Hit::Close, false);
            y += BUTTON + GAP;
        }
        let area = Rect::new(left, y, right, bottom.max(y + 60.0));
        if self.view == View::Settings {
            self.settings(g, s, area);
        }
        area
    }

    /// `Play` `Previous` `Next` `Stop`, speed, volume. Gives the top of the next row.
    fn bar(&mut self, g: &mut Gfx, s: &Settings, left: f32, right: f32, y: f32, state: State) -> f32 {
        let play = match (state.busy, state.paused) {
            (true, false) => "Pause",
            (true, true) => "Resume",
            _ => "Play",
        };
        let mut x = left;
        for (name, hit, width) in [(play, Hit::Play, 72.0), ("Previous", Hit::Previous, 78.0), ("Next", Hit::Next, 54.0), ("Stop", Hit::Stop, 54.0)] {
            let r = Rect::new(x, y, x + width, y + BUTTON);
            // all but Play are dim until the voice reads
            if state.busy || hit == Hit::Play {
                self.button(g, name, r, hit, false);
            } else {
                g.round_rect(r, RADIUS, BOX);
                g.text(name, r, TEXT, false, true, MUTED);
            }
            x += width + GAP;
        }
        x += GAP;
        let speed = x;
        self.button(g, "\u{2212}", Rect::new(x, y, x + 30.0, y + BUTTON), Hit::SpeedDown, false);
        x += 30.0;
        g.text(&format!("{:.2}\u{d7}", s.speed), Rect::new(x, y, x + 56.0, y + BUTTON), TEXT, false, true, FG);
        x += 56.0;
        self.button(g, "+", Rect::new(x, y, x + 30.0, y + BUTTON), Hit::SpeedUp, false);
        x += 30.0;
        self.rows.push((Rect::new(speed, y, x, y + BUTTON), Row::Speed));
        x += 2.0 * GAP;

        let track = Rect::new(x + KNOB, y, (right - VALUE - KNOB).max(x + KNOB + 30.0), y + BUTTON);
        let range = settings::VOLUME;
        let share = ((s.volume - range.start()) / (range.end() - range.start())).clamp(0.0, 1.0);
        let at = track.left + share * (track.right - track.left);
        let mid = y + BUTTON / 2.0;
        g.round_rect(Rect::new(track.left, mid - 2.0, track.right, mid + 2.0), 2.0, EDGE);
        g.round_rect(Rect::new(track.left, mid - 2.0, at, mid + 2.0), 2.0, ACCENT);
        g.circle(at, mid, KNOB, ACCENT);
        g.text(&format!("{:.0} %", s.volume), Rect::new(track.right + KNOB + 4.0, y, right, y + BUTTON), SMALL, false, false, MUTED);
        self.volume_track = track;
        let whole = Rect::new(x, y, track.right + KNOB, y + BUTTON);
        self.hits.push((whole, Hit::Volume));
        self.rows.push((Rect::new(x, y, right, y + BUTTON), Row::Volume));
        y + BUTTON + GAP
    }

    fn settings(&mut self, g: &mut Gfx, s: &Settings, area: Rect) {
        self.room = area.bottom - area.top;
        self.scroll_by(0.0);
        let (left, right) = (area.left, area.right);
        let width = right - left;
        let top = area.top - self.scroll;
        let mut y = top;
        let first = self.hits.len();
        g.clip(area);

        g.text("Voice", Rect::new(left, y, right, y + LINE), TEXT, true, false, FG);
        y += LINE;
        g.text(voice::VOICES[0].name, Rect::new(left, y, right, y + LINE), TEXT, false, false, FG);
        y += LINE + GAP;
        y += g.wrapped(&s.folder().to_string_lossy(), left, y, width, SMALL, FG) + GAP;
        let (status, colour) = if self.missing.is_empty() { ("All voice files found.".to_owned(), MUTED) } else { (format!("Not in this folder: {}.", self.missing.join(", ")), RED) };
        y += g.wrapped(&status, left, y, width, SMALL, colour) + GAP;
        self.button(g, "Choose voice folder\u{2026}", Rect::new(left, y, left + 220.0, y + BUTTON), Hit::Choose, false);
        if s.chosen.is_some() {
            self.button(g, "Use the default folder", Rect::new(left + 220.0 + GAP, y, left + 440.0 + GAP, y + BUTTON), Hit::DefaultFolder, false);
        }
        y += BUTTON + GAP;
        y += g.wrapped("A different onnxruntime.dll is used after a restart.", left, y, width, SMALL, MUTED) + 3.0 * GAP;

        let row = y;
        g.text("Highlight", Rect::new(left, y, right, y + LINE), TEXT, true, false, FG);
        y += LINE + GAP;
        // One button per choice, two in a line, the chosen one filled.
        for (i, name) in settings::HIGHLIGHTS.iter().enumerate() {
            let x = left + (i % 2) as f32 * (170.0 + GAP);
            let at = y + (i / 2) as f32 * (BUTTON + GAP);
            self.button(g, name, Rect::new(x, at, x + 170.0, at + BUTTON), Hit::Highlight(i), s.highlight == i);
        }
        y += 2.0 * BUTTON + GAP;
        self.rows.push((Rect::new(left, row.max(area.top), right, y.min(area.bottom)), Row::Highlight));
        g.unclip();
        // what is scrolled out of sight takes no click
        for (r, _) in &mut self.hits[first..] {
            r.top = r.top.max(area.top);
            r.bottom = r.bottom.min(area.bottom);
        }
        self.height = y - top;
    }

    fn button(&mut self, g: &mut Gfx, name: &str, r: Rect, hit: Hit, chosen: bool) {
        g.round_rect(r, RADIUS, if chosen { ACCENT } else { BOX });
        g.round_frame(r, RADIUS, BORDER, if chosen || self.hover == Some(hit) { ACCENT } else { EDGE });
        g.text(name, r, TEXT, chosen, true, FG);
        self.hits.push((r, hit));
    }
}
