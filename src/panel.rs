//! The top of the window (reading bar, then the buttons for other apps and the two views) and what `Text` and `Settings`
//! put under it. Laid out while it is drawn; the places drawn are what the pointer is tested against.

use crate::draw::{rgb, Color, Gfx, Rect};
use crate::icons::{self, Seg};
use crate::settings::{self, Settings};
use crate::voice;
use crate::hook;

pub const PAD: f32 = 14.0;
const TEXT: f32 = 13.0;
const SMALL: f32 = 12.0;
const LINE: f32 = 22.0;
/// Height of a button and of a one-line box.
pub const BUTTON: f32 = 32.0;
/// Room of a group round its buttons, and between them.
const IN: f32 = 3.0;
const BETWEEN: f32 = 2.0;
const GAP: f32 = 6.0;
const APART: f32 = 8.0;
pub const RADIUS: f32 = 8.0;
const BORDER: f32 = 1.0;
const KNOB: f32 = 6.0;
const ICON: f32 = 18.0;

/// Own look, "Slate blue".
pub const GROUND: Color = rgb(0x14, 0x18, 0x1f);
pub const BOX: Color = rgb(0x1c, 0x22, 0x2c);
pub const FG: Color = rgb(0xe3, 0xe8, 0xf0);
pub const MUTED: Color = rgb(0x8a, 0x96, 0xa8);
pub const EDGE: Color = rgb(0x2b, 0x33, 0x40);
pub const ACCENT: Color = rgb(0x4f, 0x86, 0xe8);
pub const ON_ACCENT: Color = rgb(0xff, 0xff, 0xff);
pub const RED: Color = rgb(0xe5, 0x67, 0x5f);

/// A box that holds buttons or a slider.
pub fn group(g: &Gfx, r: Rect) {
    g.round_rect(r, RADIUS + IN, BOX);
    g.round_frame(r, RADIUS + IN, BORDER, EDGE);
}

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
    Caption(bool),
    Bar(bool),
    /// The floating bar on or off, from the top bar.
    ToggleBar,
    Speak(bool),
    TextSmaller,
    TextLarger,
    LinesCloser,
    LinesApart,
    Font(usize),
    /// `voice::KOKORO` or `PHONON`.
    Engine(usize),
    /// A Kokoro voice, by its place in `voice::VOICES`.
    Speaker(usize),
    InstallVoice,
    RemoveVoice,
    PickKey,
    PickDefault,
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

/// The engine buttons, in order.
const ENGINES: [(&str, usize); 2] = [("Kokoro", voice::KOKORO), ("Phonon", voice::PHONON)];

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
    /// `Click to read` is on.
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
    /// Installing or removing is under way.
    pub voice_busy: bool,
    /// Windows lists the voice. Asked when `Settings` opens.
    pub voice_installed: bool,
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
        let mut y = self.bar(g, s, left, right, PAD, state);
        y = self.engines(g, s, left, y);

        let missing = (!self.missing.is_empty()).then(|| format!("Voice files are missing: open Settings. ({})", self.missing.join(", ")));
        for why in [missing, self.failed.clone(), s.error.clone()].into_iter().flatten() {
            y += g.wrapped(&why, left, y, right - left, SMALL, RED) + GAP;
        }
        let bottom = (size.1 - PAD).max(y + 60.0);
        if self.view != View::Pron {
            let name = if self.view == View::Text { "Text" } else { "Settings" };
            g.text(name, Rect::new(left, y, right - BUTTON - GAP, y + BUTTON), TEXT, true, false, FG);
            self.icon_button(g, icons::X, "Close", Rect::new(right - BUTTON, y, right, y + BUTTON), Hit::Close, false);
            y += BUTTON + GAP;
        }
        if self.view == View::Text {
            y = self.text_look(g, s, left, right, y);
        }
        let area = Rect::new(left, y, right, bottom.max(y + 60.0));
        if self.view == View::Settings {
            self.settings(g, s, area);
        }
        area
    }

    /// Four groups in one line: previous, play, next, stop; speed; volume; the buttons for other apps and the two views.
    /// Gives the top of what comes next.
    fn bar(&mut self, g: &mut Gfx, s: &Settings, left: f32, right: f32, y: f32, state: State) -> f32 {
        let high = BUTTON + 2.0 * IN;
        let (top, bottom) = (y + IN, y + IN + BUTTON);
        let square = |x: f32| Rect::new(x, top, x + BUTTON, bottom);

        let (play, play_name) = match (state.busy, state.paused) {
            (true, false) => (icons::PLAYER_PAUSE, "Pause"),
            (true, true) => (icons::PLAYER_PLAY, "Resume"),
            _ => (icons::PLAYER_PLAY, "Play"),
        };
        let wide = BUTTON + 8.0;
        let end = left + 2.0 * IN + 3.0 * BUTTON + wide + 3.0 * BETWEEN;
        group(g, Rect::new(left, y, end, y + high));
        let mut x = left + IN;
        for (icon, name, hit) in [(icons::PLAYER_SKIP_BACK, "Previous", Hit::Previous), (play, play_name, Hit::Play), (icons::PLAYER_SKIP_FORWARD, "Next", Hit::Next), (icons::PLAYER_STOP, "Stop", Hit::Stop)] {
            let r = Rect::new(x, top, x + if hit == Hit::Play { wide } else { BUTTON }, bottom);
            if hit == Hit::Play {
                self.icon_button(g, icon, name, r, hit, true);
            } else if state.busy {
                self.icon_button(g, icon, name, r, hit, false);
            } else {
                // all but Play are dim until the voice reads
                g.icon(icon, r, ICON, MUTED);
                g.tip(r, name);
            }
            x = r.right + BETWEEN;
        }

        x = end + APART;
        const VALUE: f32 = 44.0;
        let speed = Rect::new(x, y, x + 2.0 * IN + 2.0 * BUTTON + VALUE + 2.0 * BETWEEN, y + high);
        group(g, speed);
        self.icon_button(g, icons::MINUS, "Slower", square(x + IN), Hit::SpeedDown, false);
        let value = Rect::new(x + IN + BUTTON + BETWEEN, top, x + IN + BUTTON + BETWEEN + VALUE, bottom);
        g.text(&format!("{:.2}\u{d7}", s.speed), value, TEXT, false, true, FG);
        g.tip(value, "Speed (Alt + wheel)");
        self.icon_button(g, icons::PLUS, "Faster", square(value.right + BETWEEN), Hit::SpeedUp, false);
        self.rows.push((speed, Row::Speed));

        let others = right - (2.0 * IN + 5.0 * BUTTON + 4.0 * BETWEEN);
        group(g, Rect::new(others, y, right, y + high));
        let five = [
            (icons::TEXT_SCAN_2, "Read selection", Hit::ReadSelection, false),
            (icons::POINTER, "Click to read", Hit::ClickRead, state.armed),
            (icons::PICTURE_IN_PICTURE, "Floating bar", Hit::ToggleBar, s.float_bar),
            (icons::FILE_TEXT, "Text", Hit::ShowText, self.view == View::Text),
            (icons::SETTINGS, "Settings", Hit::ShowSettings, self.view == View::Settings),
        ];
        for (i, (icon, name, hit, chosen)) in five.into_iter().enumerate() {
            self.icon_button(g, icon, name, square(others + IN + i as f32 * (BUTTON + BETWEEN)), hit, chosen);
        }

        // the volume has what is between
        let x = speed.right + APART;
        let speaker = Rect::new(x, top, x + ICON, bottom);
        g.icon(icons::VOLUME, speaker, ICON, MUTED);
        let track = Rect::new(speaker.right + APART + KNOB, top, (others - APART - KNOB).max(speaker.right + APART + KNOB + 30.0), bottom);
        let range = settings::VOLUME;
        let share = ((s.volume - range.start()) / (range.end() - range.start())).clamp(0.0, 1.0);
        let at = track.left + share * (track.right - track.left);
        let mid = (top + bottom) / 2.0;
        g.round_rect(Rect::new(track.left, mid - 2.0, track.right, mid + 2.0), 2.0, EDGE);
        g.round_rect(Rect::new(track.left, mid - 2.0, at, mid + 2.0), 2.0, ACCENT);
        g.circle(at, mid, KNOB, ACCENT);
        self.volume_track = track;
        let whole = Rect::new(speaker.left, top, track.right + KNOB, bottom);
        self.hits.push((Rect::new(track.left - KNOB, top, track.right + KNOB, bottom), Hit::Volume));
        self.rows.push((whole, Row::Volume));
        g.tip(whole, format!("Volume {:.0} % (Alt + wheel)", s.volume));
        y + high + APART + 2.0
    }

    /// The voice that reads, under the top in every view: one button each. Gives the top of what comes next.
    fn engines(&mut self, g: &mut Gfx, s: &Settings, left: f32, y: f32) -> f32 {
        const WIDE: f32 = 80.0;
        let high = BUTTON + 2.0 * IN;
        let engines = 2.0 * IN + ENGINES.len() as f32 * WIDE + (ENGINES.len() - 1) as f32 * BETWEEN;
        group(g, Rect::new(left, y, left + engines, y + high));
        for (i, (name, on)) in ENGINES.into_iter().enumerate() {
            let x = left + IN + i as f32 * (WIDE + BETWEEN);
            self.button(g, name, Rect::new(x, y + IN, x + WIDE, y + IN + BUTTON), Hit::Engine(on), s.engine == on);
        }
        if s.engine == voice::KOKORO {
            let start = left + engines + APART;
            let voices = voice::VOICES.len() as f32;
            group(g, Rect::new(start, y, start + 2.0 * IN + voices * WIDE + (voices - 1.0) * BETWEEN, y + high));
            for (i, voice) in voice::VOICES.iter().enumerate() {
                let x = start + IN + i as f32 * (WIDE + BETWEEN);
                self.button(g, voice.label, Rect::new(x, y + IN, x + WIDE, y + IN + BUTTON), Hit::Speaker(i), s.voice == i);
            }
        }
        y + high + APART
    }

    /// How the text box looks, above it: size and line spacing on the line of the title (`y` is just under it), then the
    /// fonts, as many in a line as fit. Gives the top of the box.
    fn text_look(&mut self, g: &mut Gfx, s: &Settings, left: f32, right: f32, y: f32) -> f32 {
        const VALUE: f32 = 80.0;
        const WIDE: f32 = 130.0;
        let title = y - BUTTON - GAP;
        let size = format!("Size {:.0}", s.box_size);
        let lines = format!("Lines {:.1}", s.box_line);
        let mut x = left + 50.0;
        for (value, minus, plus, names) in [(size, Hit::TextSmaller, Hit::TextLarger, ["Smaller text", "Larger text"]), (lines, Hit::LinesCloser, Hit::LinesApart, ["Lines closer", "Lines apart"])] {
            self.icon_button(g, icons::MINUS, names[0], Rect::new(x, title, x + BUTTON, title + BUTTON), minus, false);
            let shown = Rect::new(x + BUTTON, title, x + BUTTON + VALUE, title + BUTTON);
            g.text(&value, shown, TEXT, false, true, FG);
            g.tip(shown, if minus == Hit::TextSmaller { "Text size (Ctrl + wheel over the text)" } else { "Line spacing" });
            self.icon_button(g, icons::PLUS, names[1], Rect::new(shown.right, title, shown.right + BUTTON, title + BUTTON), plus, false);
            x = shown.right + BUTTON + 2.0 * APART;
        }
        let in_line = (((right - left + GAP) / (WIDE + GAP)) as usize).max(1);
        for (i, (name, _)) in settings::BOX_FONTS.iter().enumerate() {
            let x = left + (i % in_line) as f32 * (WIDE + GAP);
            let at = y + (i / in_line) as f32 * (BUTTON + GAP);
            self.button(g, name, Rect::new(x, at, x + WIDE, at + BUTTON), Hit::Font(i), s.box_font == i);
        }
        y + settings::BOX_FONTS.len().div_ceil(in_line) as f32 * (BUTTON + GAP)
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
        y += GAP;
        for (i, (name, on)) in ENGINES.into_iter().enumerate() {
            let x = left + i as f32 * (170.0 + GAP);
            self.button(g, name, Rect::new(x, y, x + 170.0, y + BUTTON), Hit::Engine(on), s.engine == on);
        }
        y += BUTTON + GAP;
        if s.engine == voice::KOKORO {
            for (i, voice) in voice::VOICES.iter().enumerate() {
                let x = left + i as f32 * (140.0 + GAP);
                self.button(g, voice.label, Rect::new(x, y, x + 140.0, y + BUTTON), Hit::Speaker(i), s.voice == i);
            }
            y += BUTTON + GAP;
        }
        let about = if s.engine == voice::PHONON { "Your own cloned voice. Its speed stops at 1.2x." } else { voice::VOICES[s.voice].name };
        y += g.wrapped(about, left, y, width, SMALL, MUTED) + GAP;
        y += g.wrapped(&s.engine_folder().to_string_lossy(), left, y, width, SMALL, FG) + GAP;
        let (status, colour) = if self.missing.is_empty() { ("All voice files found.".to_owned(), MUTED) } else { (format!("Not in this folder: {}.", self.missing.join(", ")), RED) };
        y += g.wrapped(&status, left, y, width, SMALL, colour) + GAP;
        if s.engine == voice::KOKORO {
            if let Some(line) = crate::maker::device() {
                y += g.wrapped(&line, left, y, width, SMALL, MUTED) + GAP;
            }
        }
        if let Some(line) = crate::timing::last() {
            y += g.wrapped(&line, left, y, width, SMALL, FG) + GAP;
        }
        self.button(g, "Choose voice folder\u{2026}", Rect::new(left, y, left + 220.0, y + BUTTON), Hit::Choose, false);
        if s.chosen.is_some() {
            self.button(g, "Use the default folder", Rect::new(left + 220.0 + GAP, y, left + 440.0 + GAP, y + BUTTON), Hit::DefaultFolder, false);
        }
        y += BUTTON + GAP;
        if s.engine != voice::PHONON {
            y += g.wrapped("A different onnxruntime.dll is used after a restart.", left, y, width, SMALL, MUTED);
        }
        y += 3.0 * GAP;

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

        y += 2.0 * GAP;
        g.text("Click to read key", Rect::new(left, y, right, y + LINE), TEXT, true, false, FG);
        y += LINE + GAP;
        let waiting = hook::waiting();
        let key = if waiting { "\u{2026}".to_owned() } else { hook::key_name(s.pick).unwrap_or_default() };
        self.button(g, &key, Rect::new(left, y, left + 170.0, y + BUTTON), Hit::PickKey, waiting);
        // takes the user's choice away: red at rest
        let r = Rect::new(left + 170.0 + GAP, y, left + 340.0 + GAP, y + BUTTON);
        g.round_rect(r, RADIUS, BOX);
        g.round_frame(r, RADIUS, BORDER, RED);
        g.text("Reset to default", r, TEXT, false, true, RED);
        self.hits.push((r, Hit::PickDefault));
        y += BUTTON + GAP;
        let (about, colour) = match (waiting, hook::refused()) {
            (true, true) => ("That key writes or moves. Use F keys, Ctrl, Shift, Right Alt, Pause, Scroll Lock or Insert.", RED),
            (true, false) => ("Press the new key (Esc cancels).", MUTED),
            _ => ("Tap it alone in any program to switch Click to read on or off.", MUTED),
        };
        y += g.wrapped(about, left, y, width, SMALL, colour) + GAP;

        y += 2.0 * GAP;
        g.text("Floating bar", Rect::new(left, y, right, y + LINE), TEXT, true, false, FG);
        y += LINE + GAP;
        for (i, (name, on)) in [("Off", false), ("On", true)].into_iter().enumerate() {
            let x = left + i as f32 * (170.0 + GAP);
            self.button(g, name, Rect::new(x, y, x + 170.0, y + BUTTON), Hit::Bar(on), s.float_bar == on);
        }
        y += BUTTON + GAP;

        y += 2.0 * GAP;
        g.text("Speak controls", Rect::new(left, y, right, y + LINE), TEXT, true, false, FG);
        y += LINE + GAP;
        for (i, (name, on)) in [("Off", false), ("On", true)].into_iter().enumerate() {
            let x = left + i as f32 * (170.0 + GAP);
            self.button(g, name, Rect::new(x, y, x + 170.0, y + BUTTON), Hit::Speak(on), s.speak == on);
        }
        y += BUTTON + GAP;
        y += g.wrapped("Says the button, link or menu item the pointer rests on, or the keyboard comes to.", left, y, width, SMALL, MUTED) + GAP;

        y += 2.0 * GAP;
        g.text("Caption window", Rect::new(left, y, right, y + LINE), TEXT, true, false, FG);
        y += LINE + GAP;
        for (i, (name, on)) in [("Off", false), ("On", true)].into_iter().enumerate() {
            let x = left + i as f32 * (170.0 + GAP);
            self.button(g, name, Rect::new(x, y, x + 170.0, y + BUTTON), Hit::Caption(on), s.caption == on);
        }
        y += BUTTON + GAP;
        y += g.wrapped("A small window at the bottom of the screen with the sentence being read from another app.", left, y, width, SMALL, MUTED) + GAP;

        y += 2.0 * GAP;
        g.text("Windows voice", Rect::new(left, y, right, y + LINE), TEXT, true, false, FG);
        y += LINE;
        let state = if self.voice_installed { "Installed: other programs can use this voice." } else { "Not installed." };
        y += g.wrapped(state, left, y, width, SMALL, MUTED) + GAP;
        if crate::pipe::broken() {
            y += g.wrapped("Other programs cannot reach the voice: its connection could not be opened. Restart the app.", left, y, width, SMALL, RED) + GAP;
        }
        if self.voice_busy {
            y += g.wrapped("Working\u{2026}", left, y, width, SMALL, FG) + GAP;
        } else {
            self.button(g, "Install", Rect::new(left, y, left + 170.0, y + BUTTON), Hit::InstallVoice, false);
            if self.voice_installed {
                // takes something out of Windows: red at rest
                let r = Rect::new(left + 170.0 + GAP, y, left + 340.0 + GAP, y + BUTTON);
                g.round_rect(r, RADIUS, BOX);
                g.round_frame(r, RADIUS, BORDER, RED);
                g.text("Remove", r, TEXT, false, true, RED);
                self.hits.push((r, Hit::RemoveVoice));
            }
            y += BUTTON + GAP;
        }
        y += g.wrapped("Install downloads the voice files from GitHub and asks for administrator rights.", left, y, width, SMALL, MUTED) + GAP;
        g.unclip();
        // what is scrolled out of sight takes no click
        for (r, _) in &mut self.hits[first..] {
            r.top = r.top.max(area.top);
            r.bottom = r.bottom.min(area.bottom);
        }
        self.height = y - top;
    }

    /// A button of a group: the icon alone, its name as tooltip. `chosen`: filled.
    fn icon_button(&mut self, g: &mut Gfx, icon: &'static [Seg], name: &str, r: Rect, hit: Hit, chosen: bool) {
        if chosen {
            g.round_rect(r, RADIUS, ACCENT);
        } else if self.hover == Some(hit) {
            g.round_rect(r, RADIUS, EDGE);
        }
        g.icon(icon, r, ICON, if chosen { ON_ACCENT } else { FG });
        g.tip(r, name);
        self.hits.push((r, hit));
    }

    fn button(&mut self, g: &mut Gfx, name: &str, r: Rect, hit: Hit, chosen: bool) {
        g.round_rect(r, RADIUS, if chosen { ACCENT } else { BOX });
        g.round_frame(r, RADIUS, BORDER, if chosen || self.hover == Some(hit) { ACCENT } else { EDGE });
        g.text(name, r, TEXT, chosen, true, FG);
        self.hits.push((r, hit));
    }
}
