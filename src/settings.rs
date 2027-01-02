//! The voice settings and where they are kept.

use std::ops::RangeInclusive;
use std::path::PathBuf;

use crate::db::Db;
use crate::hook;
use crate::maker;
use crate::voice;
pub use crate::voice::{FILES, HIGHLIGHTS, SPEED, VOLUME};

pub const SPEED_STEP: f32 = 0.05;
pub const VOLUME_STEP: f32 = 5.0;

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
/// Name and Windows family: two of the book fonts of `rsb` (`design.md` D62).
pub const BOX_FONTS: [(&str, &str); 2] = [("Sans-serif", "Segoe UI"), ("Times New Roman", "Times New Roman")];

pub struct Settings {
    db: Option<Db>,
    /// The folder the user chose; None: `tts` in the data folder.
    pub chosen: Option<PathBuf>,
    /// The Kokoro voice: its place in `voice::VOICES`.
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
        let mut s = Settings { db: None, chosen: None, voice: 0, speed: 1.0, volume: 10.0, highlight: 0, caption: false, float_bar: true, speak: false, pick: hook::PICK_DEFAULT, box_size: 28.0, box_line: 1.6, box_font: 0, error: None };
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
        voice::set_pick(self.voice);
        voice::set_speed(self.speed);
        voice::set_volume(self.volume);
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
        if let Some(v) = db.setting(BOX_FONT_KEY)? {
            // stored by name; `3` is Times New Roman as the longer list of before stored it, by place
            self.box_font = BOX_FONTS.iter().position(|f| f.0 == v).unwrap_or(usize::from(v == "3"));
        }
        if let Some(v) = db.setting(PICK_KEY)?.and_then(|v| v.parse::<u16>().ok()).filter(|&v| hook::key_name(v).is_some()) {
            self.pick = v;
        }
        Ok(())
    }

    pub fn save(&mut self) {
        self.apply();
        let Some(db) = &self.db else { return };
        let folder = self.chosen.as_ref().map_or_else(String::new, |f| f.to_string_lossy().into_owned());
        let flag = |on: bool| if on { "1" } else { "0" };
        let (speed, volume, highlight, pick) = (self.speed.to_string(), self.volume.to_string(), self.highlight.to_string(), self.pick.to_string());
        let chosen_voice = self.voice.to_string();
        let (size, line, font) = (self.box_size.to_string(), self.box_line.to_string(), BOX_FONTS[self.box_font].0.to_owned());
        let done = db.set_settings(&[
            (FOLDER_KEY, &folder),
            (VOICE_KEY, &chosen_voice),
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

    /// The files of the chosen voice that the voice folder lacks.
    pub fn missing(&self) -> Vec<&'static str> {
        self.kokoro_missing(self.voice)
    }

    /// The files of Kokoro voice `voice` that the voice folder lacks.
    fn kokoro_missing(&self, voice: usize) -> Vec<&'static str> {
        let folder = self.folder();
        let lacks = |name: &&str| !folder.join(name).is_file();
        let choice = &voice::VOICES[voice.min(voice::VOICES.len() - 1)];
        let mut out: Vec<&'static str> = FILES.into_iter().filter(lacks).collect();
        if !folder.join(maker::KOKORO_FOLDER).join(maker::KOKORO_MODEL).is_file() {
            out.push("kokoro\\model.onnx");
        }
        out.extend(Some(choice.table).filter(lacks));
        out.extend(Some(maker::CUDA_PROVIDER).filter(lacks));
        // American sounds have their own dictionaries, in place of the British ones
        if choice.american {
            out.retain(|name| !name.starts_with("gb_"));
            out.extend(voice::US_FILES.into_iter().filter(lacks));
        }
        out
    }
}
