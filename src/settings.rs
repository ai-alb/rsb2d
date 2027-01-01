//! The voice settings and where they are kept.

use std::ops::RangeInclusive;
use std::path::PathBuf;

use crate::db::Db;
use crate::hook;
use crate::maker;
use crate::phonon;
use crate::voice;
pub use crate::voice::{FILES, HIGHLIGHTS, PHONON_MAX, SPEED, VOLUME};

pub const SPEED_STEP: f32 = 0.05;
pub const VOLUME_STEP: f32 = 5.0;

const PHONON_KEY: &str = "voice_phonon";
const KOKORO_KEY: &str = "voice_kokoro";
const VOICE_KEY: &str = "tts_voice";
const FOLDER_KEY: &str = "tts_dir";
const SPEED_KEY: &str = "tts_speed";
const VOLUME_KEY: &str = "tts_volume";
const HIGHLIGHT_KEY: &str = "tts_highlight";
const CAPTION_KEY: &str = "caption_window";
const BAR_KEY: &str = "float_bar";
const SPEAK_KEY: &str = "speak_controls";
const PICK_KEY: &str = "pick_key";
const BOX_SIZE_KEY: &str = "box_size";
const BOX_LINE_KEY: &str = "box_line";
const BOX_FONT_KEY: &str = "box_font";

/// The text box: size in points, line height as a multiple of it (`rsb` range and default), font.
pub const BOX_SIZE: RangeInclusive<f32> = 14.0..=48.0;
pub const BOX_SIZE_STEP: f32 = 2.0;
pub const BOX_LINE: RangeInclusive<f32> = 1.0..=3.0;
pub const BOX_LINE_STEP: f32 = 0.1;
/// Name and Windows family, as the book fonts of `rsb`.
pub const BOX_FONTS: [(&str, &str); 6] = [("Sans-serif", "Segoe UI"), ("Georgia", "Georgia"), ("Palatino", "Palatino Linotype"), ("Times New Roman", "Times New Roman"), ("Verdana", "Verdana"), ("Monospace", "Consolas")];

pub struct Settings {
    db: Option<Db>,
    /// The folder the user chose; None: `tts` in the data folder.
    pub chosen: Option<PathBuf>,
    /// `voice::PARADEE`, `KOKORO` or `PHONON`.
    pub engine: usize,
    /// The Paradee or Kokoro voice: its place in `voice::VOICES`.
    pub voice: usize,
    pub speed: f32,
    pub volume: f32,
    pub highlight: usize,
    /// The caption window while another app's text is read.
    pub caption: bool,
    /// The floating bar.
    pub float_bar: bool,
    /// Controls under the pointer or the keyboard are said.
    pub speak: bool,
    /// The key that, tapped alone, switches `Click to read` (a Windows virtual-key code).
    pub pick: u16,
    pub box_size: f32,
    pub box_line: f32,
    /// Index in `BOX_FONTS`.
    pub box_font: usize,
    /// Why the settings are not kept, shown in the window.
    pub error: Option<String>,
}

/// The voice folder as stored, for a thread that has its own `db`.
pub fn folder_in(db: &Db) -> PathBuf {
    let chosen = db.setting(FOLDER_KEY).ok().flatten().filter(|v| !v.is_empty());
    chosen.map_or_else(|| Db::folder().join("tts"), PathBuf::from)
}

/// `value` on the nearest step, kept inside `range`.
pub fn stepped(value: f32, range: &RangeInclusive<f32>, step: f32) -> f32 {
    ((value / step).round() * step).clamp(*range.start(), *range.end())
}

impl Settings {
    pub fn load() -> Settings {
        let mut s = Settings { db: None, chosen: None, engine: voice::PARADEE, voice: 0, speed: 1.0, volume: 10.0, highlight: 0, caption: false, float_bar: true, speak: false, pick: hook::PICK_DEFAULT, box_size: 28.0, box_line: 1.6, box_font: 0, error: None };
        match Db::open() {
            Ok(db) => {
                if let Err(e) = s.read(&db) {
                    s.error = Some(format!("Cannot read the settings: {e}"));
                }
                s.db = Some(db);
            }
            Err(e) => s.error = Some(format!("Nothing is saved: the database could not be opened. {e}")),
        }
        s.apply();
        s
    }

    /// Hands the values to the voice.
    fn apply(&self) {
        voice::set_engine(self.engine);
        voice::set_pick(self.voice);
        voice::set_speed(self.speed);
        voice::set_volume(self.volume);
        voice::set_highlight(self.highlight);
        hook::set_pick(self.pick);
    }

    /// The database, for the pronunciation list.
    pub fn db(&self) -> Option<&Db> {
        self.db.as_ref()
    }

    fn read(&mut self, db: &Db) -> rusqlite::Result<()> {
        // Empty: the default folder.
        self.chosen = db.setting(FOLDER_KEY)?.filter(|v| !v.is_empty()).map(PathBuf::from);
        let number = |v: Option<String>| v.and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite());
        if let Some(v) = number(db.setting(SPEED_KEY)?) {
            self.speed = v.clamp(*SPEED.start(), *SPEED.end());
        }
        if let Some(v) = number(db.setting(VOLUME_KEY)?) {
            self.volume = v.clamp(*VOLUME.start(), *VOLUME.end());
        }
        if let Some(v) = db.setting(HIGHLIGHT_KEY)?.and_then(|v| v.parse::<usize>().ok()) {
            self.highlight = v.min(HIGHLIGHTS.len() - 1);
        }
        let on = |v: Option<String>| v.is_some_and(|v| v == "1");
        self.engine = if on(db.setting(PHONON_KEY)?) {
            voice::PHONON
        } else if on(db.setting(KOKORO_KEY)?) {
            voice::KOKORO
        } else {
            voice::PARADEE
        };
        self.limit_speed();
        if let Some(v) = db.setting(VOICE_KEY)?.and_then(|v| v.parse::<usize>().ok()) {
            self.voice = v.min(voice::VOICES.len() - 1);
        }
        self.caption = db.setting(CAPTION_KEY)?.is_some_and(|v| v == "1");
        self.float_bar = db.setting(BAR_KEY)?.is_none_or(|v| v == "1");
        self.speak = db.setting(SPEAK_KEY)?.is_some_and(|v| v == "1");
        if let Some(v) = number(db.setting(BOX_SIZE_KEY)?) {
            self.box_size = v.clamp(*BOX_SIZE.start(), *BOX_SIZE.end());
        }
        if let Some(v) = number(db.setting(BOX_LINE_KEY)?) {
            self.box_line = v.clamp(*BOX_LINE.start(), *BOX_LINE.end());
        }
        if let Some(v) = db.setting(BOX_FONT_KEY)?.and_then(|v| v.parse::<usize>().ok()) {
            self.box_font = v.min(BOX_FONTS.len() - 1);
        }
        if let Some(v) = db.setting(PICK_KEY)?.and_then(|v| v.parse::<u16>().ok()).filter(|&v| hook::key_name(v).is_some()) {
            self.pick = v;
        }
        Ok(())
    }

    /// The speeds of the chosen engine.
    pub fn speed_range(&self) -> RangeInclusive<f32> {
        *SPEED.start()..=if self.engine == voice::PHONON { PHONON_MAX } else { *SPEED.end() }
    }

    /// Pulls the speed into the range of the chosen engine.
    pub fn limit_speed(&mut self) {
        self.speed = self.speed.min(*self.speed_range().end());
    }

    pub fn save(&mut self) {
        self.apply();
        let Some(db) = &self.db else { return };
        let folder = self.chosen.as_ref().map_or_else(String::new, |f| f.to_string_lossy().into_owned());
        let flag = |on: bool| if on { "1" } else { "0" };
        let (speed, volume, highlight, pick) = (self.speed.to_string(), self.volume.to_string(), self.highlight.to_string(), self.pick.to_string());
        let chosen_voice = self.voice.to_string();
        let (size, line, font) = (self.box_size.to_string(), self.box_line.to_string(), self.box_font.to_string());
        let done = db.set_settings(&[
            (FOLDER_KEY, &folder),
            (VOICE_KEY, &chosen_voice),
            (PHONON_KEY, flag(self.engine == voice::PHONON)),
            (KOKORO_KEY, flag(self.engine == voice::KOKORO)),
            (SPEED_KEY, &speed),
            (VOLUME_KEY, &volume),
            (HIGHLIGHT_KEY, &highlight),
            (CAPTION_KEY, flag(self.caption)),
            (BAR_KEY, flag(self.float_bar)),
            (SPEAK_KEY, flag(self.speak)),
            (PICK_KEY, &pick),
            (BOX_SIZE_KEY, &size),
            (BOX_LINE_KEY, &line),
            (BOX_FONT_KEY, &font),
        ]);
        self.error = done.err().map(|e| format!("Cannot save the settings: {e}"));
    }

    pub fn folder(&self) -> PathBuf {
        self.chosen.clone().unwrap_or_else(|| Db::folder().join("tts"))
    }

    /// The folder of the chosen engine's files. Kokoro also uses files of the voice folder, so it names that one.
    pub fn engine_folder(&self) -> PathBuf {
        if self.engine == voice::PHONON { self.folder().join(phonon::FOLDER) } else { self.folder() }
    }

    /// The files of the chosen engine that its folder lacks.
    pub fn missing(&self) -> Vec<&'static str> {
        let folder = self.engine_folder();
        let lacks = |name: &&str| !folder.join(name).is_file();
        let mut out: Vec<&'static str> = match self.engine {
            voice::PHONON => phonon::FILES.into_iter().filter(lacks).collect(),
            voice::KOKORO => {
                // not Paradee's model; then Kokoro's own
                let mut out: Vec<&'static str> = FILES.into_iter().filter(|&n| n != FILES[1]).filter(lacks).collect();
                if !folder.join(maker::KOKORO_FOLDER).join(maker::KOKORO_MODEL).is_file() {
                    out.push("kokoro\\model.onnx");
                }
                out.extend(voice::VOICES[self.voice].tables.iter().copied().filter(lacks));
                out
            }
            _ => FILES.into_iter().filter(lacks).collect(),
        };
        // American sounds have their own dictionaries, in place of the British ones
        if self.engine != voice::PHONON && voice::VOICES[self.voice].american {
            out.retain(|name| !name.starts_with("gb_"));
            out.extend(voice::US_FILES.into_iter().filter(lacks));
        }
        // `Speak controls` always speaks with Paradee
        if self.engine != voice::PARADEE && self.speak {
            let paradee = self.folder();
            // one entry: its files lie in the voice folder, and share names with `Phonon`'s
            if FILES.iter().any(|name| !paradee.join(name).is_file()) {
                out.push("the Paradee files that Speak controls needs, in the voice folder itself");
            }
        }
        out
    }
}
