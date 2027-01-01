//! The read aloud settings: voice, voice folder, speed, volume, highlight, and a sample to hear them. Laid out while it is drawn; the places
//! drawn are what the pointer is tested against. It is the right column of the window; the text box has the rest.

use crate::draw::{rgb, Color, Gfx, Rect};
use crate::settings::{self, Settings};
use crate::voice;

const ZOOM: f32 = 1.2;
const WIDTH: f32 = 320.0 * ZOOM;
pub const PAD: f32 = 14.0 * ZOOM;
/// The width of the window that the settings take.
pub const COLUMN: f32 = WIDTH + 2.0 * PAD;
const TEXT: f32 = 14.0 * ZOOM;
const SMALL: f32 = 12.0 * ZOOM;
const TITLE: f32 = 13.0 * ZOOM;
const LINE: f32 = 20.0 * ZOOM;
const BUTTON: f32 = 27.0 * ZOOM;
const RADIUS: f32 = 6.0 * ZOOM;
const BORDER: f32 = 2.0;
const KNOB: f32 = 7.0 * ZOOM;
const VALUE: f32 = 72.0 * ZOOM;

/// Solarized Dark, background brightness 60 %.
pub const GROUND: Color = rgb(0x04, 0x20, 0x28);
const BOX: Color = rgb(0x00, 0x1a, 0x20);
const FG: Color = rgb(0x93, 0xa1, 0xa1);
const MUTED: Color = rgb(0x68, 0x7b, 0x7d);
const EDGE: Color = rgb(0x37, 0x4e, 0x53);
const SEP: Color = rgb(0x17, 0x31, 0x38);
const ACCENT: Color = rgb(0x2a, 0xa1, 0x98);
const RED: Color = rgb(0xdc, 0x32, 0x2f);

#[derive(Clone, Copy, PartialEq)]
pub enum Hit {
    Choose,
    DefaultFolder,
    Speed,
    Volume,
    Highlight(usize),
    Play,
    Previous,
    Next,
    Stop,
    Pron,
}

/// What Alt + wheel changes where the pointer is.
#[derive(Clone, Copy, PartialEq)]
pub enum Row {
    Speed,
    Volume,
    Highlight,
}

#[derive(Default)]
pub struct Panel {
    hits: Vec<(Rect, Hit)>,
    rows: Vec<(Rect, Row)>,
    speed_track: Rect,
    volume_track: Rect,
    pub hover: Option<Hit>,
    pub scroll: f32,
    /// Height of everything and of the window, in points.
    height: f32,
    view: f32,
    pub missing: Vec<&'static str>,
    /// Why the sample could not be read.
    pub failed: Option<String>,
}

impl Panel {
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h)
    }

    pub fn row(&self, x: f32, y: f32) -> Option<Row> {
        self.rows.iter().find(|(r, _)| r.contains(x, y)).map(|(_, row)| *row)
    }

    /// The pointer at `x` drags the slider: the value it stands for.
    pub fn drag(&self, slider: Hit, x: f32, s: &mut Settings) {
        let (track, range, step) = match slider {
            Hit::Speed => (self.speed_track, settings::SPEED, settings::SPEED_STEP),
            Hit::Volume => (self.volume_track, settings::VOLUME, settings::VOLUME_STEP),
            _ => return,
        };
        let width = track.right - track.left;
        if width <= 0.0 {
            return;
        }
        let share = ((x - track.left) / width).clamp(0.0, 1.0);
        let value = settings::stepped(range.start() + share * (range.end() - range.start()), &range, step);
        match slider {
            Hit::Speed => s.speed = value,
            _ => s.volume = value,
        }
    }

    pub fn scroll_by(&mut self, points: f32) {
        self.scroll = (self.scroll + points).clamp(0.0, (self.height - self.view).max(0.0));
    }

    pub fn paint(&mut self, g: &mut Gfx, s: &Settings, size: (f32, f32), reading: (bool, bool)) {
        self.hits.clear();
        self.rows.clear();
        self.view = size.1;
        self.scroll_by(0.0);
        let width = WIDTH;
        let left = (size.0 - WIDTH - PAD).max(0.0);
        let right = left + width;
        let top = PAD - self.scroll;
        let mut y = top;

        g.text("Read aloud", Rect::new(left, y, right, y + LINE), TITLE, true, false, FG);
        y = split(g, left, right, y + LINE);

        g.text("Voice", Rect::new(left, y, right, y + LINE), TEXT, true, false, FG);
        y += LINE + 4.0 * ZOOM;
        g.text(voice::VOICES[0].name, Rect::new(left, y, right, y + LINE), TEXT, false, false, FG);
        y = split(g, left, right, y + LINE);

        y += g.wrapped(&s.folder().to_string_lossy(), left, y, width, SMALL, FG) + 4.0 * ZOOM;
        let (status, colour) = if self.missing.is_empty() { ("All voice files found.".to_owned(), MUTED) } else { (format!("Not in this folder: {}.", self.missing.join(", ")), RED) };
        y += g.wrapped(&status, left, y, width, SMALL, colour) + 6.0 * ZOOM;
        self.button(g, "Choose voice folder\u{2026}", Rect::new(left, y, right, y + BUTTON), Hit::Choose, false);
        y += BUTTON;
        if s.chosen.is_some() {
            y += 4.0 * ZOOM;
            self.button(g, "Use the default folder", Rect::new(left, y, right, y + BUTTON), Hit::DefaultFolder, false);
            y += BUTTON;
        }
        y += 4.0 * ZOOM;
        y += g.wrapped("A different onnxruntime.dll is used after a restart.", left, y, width, SMALL, MUTED);
        y = split(g, left, right, y);

        let row = y;
        self.speed_track = self.slider(g, "Speed", &format!("{:.2} \u{d7}", s.speed), (s.speed, settings::SPEED), left, right, y, Hit::Speed);
        y += 2.0 * LINE + 6.0 * ZOOM;
        self.rows.push((Rect::new(left, row, right, y), Row::Speed));
        y = split(g, left, right, y);

        let row = y;
        self.volume_track = self.slider(g, "Volume", &format!("{:.0} %", s.volume), (s.volume, settings::VOLUME), left, right, y, Hit::Volume);
        y += 2.0 * LINE + 6.0 * ZOOM;
        self.rows.push((Rect::new(left, row, right, y), Row::Volume));
        y = split(g, left, right, y);

        let row = y;
        g.text("Highlight", Rect::new(left, y, right, y + LINE), TEXT, true, false, FG);
        y += LINE + 6.0 * ZOOM;
        // One button per choice, two in a line, the chosen one filled.
        let gap = 6.0 * ZOOM;
        let half = (width - gap) / 2.0;
        for (i, name) in settings::HIGHLIGHTS.iter().enumerate() {
            let x = left + (i % 2) as f32 * (half + gap);
            let at = y + (i / 2) as f32 * (BUTTON + gap);
            self.button(g, name, Rect::new(x, at, x + half, at + BUTTON), Hit::Highlight(i), s.highlight == i);
        }
        y += 2.0 * BUTTON + gap;
        self.rows.push((Rect::new(left, row, right, y), Row::Highlight));
        y = split(g, left, right, y);

        // Previous, Play, Next, Stop, as the bar of `rsb`: all but Play are dim until the voice reads.
        let (busy, paused) = reading;
        let play = match (busy, paused) {
            (true, false) => "Pause",
            (true, true) => "Resume",
            _ => "Play",
        };
        let quarter = (width - 3.0 * gap) / 4.0;
        for (i, (name, hit)) in [("Previous", Hit::Previous), (play, Hit::Play), ("Next", Hit::Next), ("Stop", Hit::Stop)].into_iter().enumerate() {
            let x = left + i as f32 * (quarter + gap);
            let r = Rect::new(x, y, x + quarter, y + BUTTON);
            if busy || hit == Hit::Play {
                self.button(g, name, r, hit, false);
            } else {
                g.round_rect(r, RADIUS, BOX);
                g.round_frame(r, RADIUS, BORDER, SEP);
                g.text(name, r, TEXT, false, true, MUTED);
            }
        }
        y += BUTTON;
        y = split(g, left, right, y);
        self.button(g, "Pronunciation\u{2026}", Rect::new(left, y, right, y + BUTTON), Hit::Pron, false);
        y += BUTTON;
        if let Some(error) = &self.failed {
            y += 10.0 * ZOOM;
            y += g.wrapped(error, left, y, width, SMALL, RED);
        }

        if let Some(error) = &s.error {
            y += 10.0 * ZOOM;
            y += g.wrapped(error, left, y, width, SMALL, RED);
        }
        self.height = y - top + 2.0 * PAD;
    }

    fn button(&mut self, g: &mut Gfx, name: &str, r: Rect, hit: Hit, chosen: bool) {
        g.round_rect(r, RADIUS, if chosen { ACCENT } else { BOX });
        g.round_frame(r, RADIUS, BORDER, if chosen || self.hover == Some(hit) { ACCENT } else { EDGE });
        g.text(name, r, TEXT, chosen, true, if chosen { BOX } else { FG });
        self.hits.push((r, hit));
    }

    /// Name, then the slider with its value beside it. Gives the track.
    #[allow(clippy::too_many_arguments)]
    fn slider(&mut self, g: &mut Gfx, name: &str, shown: &str, value: (f32, std::ops::RangeInclusive<f32>), left: f32, right: f32, y: f32, hit: Hit) -> Rect {
        g.text(name, Rect::new(left, y, right, y + LINE), TEXT, true, false, FG);
        let y = y + LINE + 6.0 * ZOOM;
        let track = Rect::new(left + KNOB, y, right - VALUE - KNOB, y + LINE);
        let (v, range) = value;
        let share = ((v - range.start()) / (range.end() - range.start())).clamp(0.0, 1.0);
        let x = track.left + share * (track.right - track.left).max(0.0);
        let mid = y + LINE / 2.0;
        g.round_rect(Rect::new(track.left, mid - 2.0, track.right, mid + 2.0), 2.0, EDGE);
        g.round_rect(Rect::new(track.left, mid - 2.0, x, mid + 2.0), 2.0, ACCENT);
        g.circle(x, mid, KNOB, ACCENT);
        g.text(shown, Rect::new(right - VALUE + 8.0 * ZOOM, y, right, y + LINE), TEXT, false, false, FG);
        self.hits.push((Rect::new(left, y, track.right + KNOB, y + LINE), hit));
        track
    }
}

/// A line between two rows, with room above and below it. Gives the top of the next row.
fn split(g: &mut Gfx, left: f32, right: f32, y: f32) -> f32 {
    let at = y + 10.0 * ZOOM;
    g.round_rect(Rect::new(left, at, right, at + 1.0), 0.0, SEP);
    at + 1.0 + 10.0 * ZOOM
}
