//! What the user picks for the voice (speed, volume, highlight, engine, Kokoro voice), the fixed lists behind the picks, and the runtime.
//! Moved from `voice.rs`, which hands all of it on.

use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::OnceLock;

use ort::environment::Environment;

/// Samples per second of the model's audio.
pub const RATE: usize = 24_000;
/// A Kokoro voice: its style file, its sounds and its names.
pub struct Choice {
    pub table: &'static str,
    /// American sounds (`us_gold.json`, `us_silver.json`), not British ones.
    pub american: bool,
    pub label: &'static str,
    pub name: &'static str,
}

/// Kokoro's voices; the first is also the Windows voice and the one of `Speak controls`.
pub static VOICES: [Choice; 2] = [
    Choice { table: "kokoro\\bf_isabella.bin", american: false, label: "Isabella", name: "Isabella (UK English, female)" },
    Choice { table: "kokoro\\af_heart.bin", american: true, label: "Heart", name: "Heart (US English, female)" },
];
/// What the dialog lets the user set (html `#rsp`, `#rvl`).
pub const SPEED: RangeInclusive<f32> = 1.0..=1.5;
/// The fastest `Phonon` goes: its model cannot be made much faster.
pub const PHONON_MAX: f32 = 1.2;
pub const VOLUME: RangeInclusive<f32> = 0.0..=100.0;
/// Speed (the model's `speed` input) is read when a call is asked for (one ahead), volume when its sound starts. Defaults: speed 1.0,
/// volume 10 % (html `DEF`); the user's own values are kept in the database (`settings.rs`).
static SPEED_NOW: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static VOLUME_NOW: AtomicU32 = AtomicU32::new(10.0f32.to_bits());

pub fn speed() -> f32 {
    f32::from_bits(SPEED_NOW.load(Ordering::Relaxed))
}

pub fn volume() -> f32 {
    f32::from_bits(VOLUME_NOW.load(Ordering::Relaxed))
}

pub fn set_speed(value: f32) {
    SPEED_NOW.store(value.clamp(*SPEED.start(), *SPEED.end()).to_bits(), Ordering::Relaxed);
}

/// How the word being read is marked (html `#hls`, CSS 1845, JS 2494): soft block 40 %, underline, strong block 75 %, off.
pub const HIGHLIGHTS: [&str; 4] = ["Soft block (current)", "Underline", "Strong block", "Off"];
static HIGHLIGHT_NOW: AtomicUsize = AtomicUsize::new(0);

pub fn highlight() -> usize {
    HIGHLIGHT_NOW.load(Ordering::Relaxed)
}

pub fn set_highlight(value: usize) {
    HIGHLIGHT_NOW.store(value.min(HIGHLIGHTS.len() - 1), Ordering::Relaxed);
}

static VOICE_NOW: AtomicUsize = AtomicUsize::new(0);

/// The chosen Kokoro voice: its place in `VOICES`.
pub fn pick() -> usize {
    VOICE_NOW.load(Ordering::Relaxed)
}

pub fn set_pick(value: usize) {
    VOICE_NOW.store(value.min(VOICES.len() - 1), Ordering::Relaxed);
}

/// The engines the window can read with.
pub const KOKORO: usize = 0;
pub const PHONON: usize = 1;
static ENGINE_NOW: AtomicUsize = AtomicUsize::new(KOKORO);

pub fn engine() -> usize {
    ENGINE_NOW.load(Ordering::Relaxed)
}

pub fn set_engine(value: usize) {
    ENGINE_NOW.store(value.min(PHONON), Ordering::Relaxed);
}

pub fn set_volume(value: f32) {
    VOLUME_NOW.store(value.clamp(*VOLUME.start(), *VOLUME.end()).to_bits(), Ordering::Relaxed);
}
/// The files the voice needs in its folder.
pub const FILES: [&str; 7] = ["onnxruntime.dll", "config.json", "gb_gold.json", "gb_silver.json", "g2p.onnx", "g2p.json", "en-tags.json"];
/// The American dictionaries, in place of the two British ones in `FILES`.
pub const US_FILES: [&str; 2] = ["us_gold.json", "us_silver.json"];
/// ONNX Runtime allows one environment per process: it is made once and kept.
static ENV: OnceLock<Environment> = OnceLock::new();

/// The runtime of the first folder used stays loaded until the app closes.
pub(crate) fn environment(dll: &Path) -> Result<&'static Environment, String> {
    // The reading thread and the word scan (`pronscan.rs`) may both ask first: one loads, the other waits.
    static LOADING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = LOADING.lock();
    if let Some(env) = ENV.get() {
        return Ok(env);
    }
    // Loaded by full path, so that an older copy in the Windows folder is never picked up.
    let env = ort::init_from(dll).map_err(|e| e.to_string())?.build().map_err(|e| e.to_string())?;
    Ok(ENV.get_or_init(|| env))
}
