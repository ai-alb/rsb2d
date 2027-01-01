//! Loads what makes the sound from the voice folder: for the reading of the window and for the pipe (`pipe.rs`). The window reads
//! with the chosen engine (`design.md` D48); the pipe and the spoken controls always use Paradee.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ort::session::Session;

use crate::chunks::{self, Chunk, Maker, Sentence};
use crate::g2p::{self, Json};
use crate::names::Names;
use crate::onnxpatch;
use crate::phonemize::Phonemizer;
use crate::phonon::{self, Phonon};
use crate::voice::{self, environment, FILES, ISABELLA_ROW, US_FILES};

/// Kokoro's own files, in `kokoro` inside the voice folder: the timestamped model and one style table per voice. Its sounds,
/// dictionaries and `config.json` are the ones Paradee uses.
pub const KOKORO_FOLDER: &str = "kokoro";
pub const KOKORO_MODEL: &str = "model.onnx";
/// Numbers in one row of a Kokoro style table.
pub const STYLE: usize = 256;
/// The model a reading uses.
pub enum Engine {
    /// Paradee or Kokoro: one clause per call.
    Clauses(Box<Maker>),
    Phonon(Box<Phonon>),
}

/// The engine of the last reading: its folder, which engine, which voice.
type Kept = Option<(PathBuf, usize, usize, Arc<Mutex<Engine>>)>;

/// The engine for a reading. It stays loaded for the next one: Kokoro's model takes a second or so to load.
pub fn kept(folder: &Path, voice: usize) -> Result<Arc<Mutex<Engine>>, String> {
    static KEPT: Mutex<Kept> = Mutex::new(None);
    // held while loading: quick clicks must not each load a model
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let engine = voice::engine();
    // Paradee and Phonon have one voice each
    let voice = if engine == voice::KOKORO { voice } else { 0 };
    if let Some((f, e, v, made)) = kept.as_ref() {
        if f == folder && *e == engine && *v == voice && !made.is_poisoned() {
            return Ok(made.clone());
        }
    }
    // the old one goes first: two models at once take twice the memory
    *kept = None;
    let made = Arc::new(Mutex::new(Engine::load(folder, engine, voice)?));
    *kept = Some((folder.to_path_buf(), engine, voice, made.clone()));
    Ok(made)
}

impl Engine {
    fn load(folder: &Path, engine: usize, voice: usize) -> Result<Engine, String> {
        match engine {
            voice::PHONON => phonon::load(folder).map(|p| Engine::Phonon(Box::new(p))),
            voice::KOKORO => load_kokoro(folder, voice).map(|m| Engine::Clauses(Box::new(m))),
            _ => load(folder).map(|m| Engine::Clauses(Box::new(m))),
        }
    }

    pub fn make(&mut self, list: &[Sentence], from: usize, speed: f32) -> Result<Chunk, String> {
        match self {
            Engine::Clauses(m) => m.make(list, from, speed),
            Engine::Phonon(p) => p.make(list, from, speed),
        }
    }

    pub fn jump(&mut self, list: &[Sentence], from: usize, byte: usize, speed: f32) -> Result<Chunk, String> {
        match self {
            Engine::Clauses(m) => m.jump(list, from, byte, speed),
            Engine::Phonon(p) => p.jump(list, from, byte, speed),
        }
    }
}

/// Paradee, as `bf_isabella`.
pub fn load(folder: &Path) -> Result<Maker, String> {
    build(folder, &folder.join(FILES[1]), false, None)
}

fn load_kokoro(folder: &Path, voice: usize) -> Result<Maker, String> {
    let choice = voice::VOICES.get(voice).ok_or_else(|| "no such voice".to_owned())?;
    let mut style: Vec<f32> = Vec::new();
    for (n, name) in choice.tables.iter().enumerate() {
        let file = folder.join(name);
        let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        if bytes.is_empty() || bytes.len() % (STYLE * 4) != 0 || (n > 0 && bytes.len() != style.len() * 4) {
            return Err(format!("not a Kokoro voice file: {}", file.display()));
        }
        let table = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        if n == 0 {
            style = table.collect();
        } else {
            // the average of the tables so far and this one
            for (sum, v) in style.iter_mut().zip(table) {
                *sum += (v - *sum) / (n + 1) as f32;
            }
        }
    }
    build(folder, &folder.join(KOKORO_FOLDER).join(KOKORO_MODEL), choice.american, Some(style))
}

/// `model`: Paradee's or Kokoro's; the other files are shared. `style`: Kokoro's table, None for Paradee.
fn build(folder: &Path, model: &Path, american: bool, style: Option<Vec<f32>>) -> Result<Maker, String> {
    let [dll, _, config, mut gold, mut silver, names_model, names_json, tags] = FILES.map(|name| folder.join(name));
    if american {
        [gold, silver] = US_FILES.map(|name| folder.join(name));
    }
    for file in [&dll, &config, &gold, &silver, &names_model, &names_json, &tags, &model.to_path_buf()] {
        if !file.is_file() {
            return Err(format!("file not found: {}", file.display()));
        }
    }
    let read = |file: &Path| std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()));
    let mut phonemizer = Phonemizer::load(&read(&gold)?, &read(&silver)?, &read(&tags)?)?;
    if american {
        phonemizer.set_american();
    }
    let Json::Obj(mut config) = g2p::parse(&mut read(&config)?.chars().peekable(), 0) else { return Err("config.json is not readable".to_owned()) };
    let Some(Json::Obj(vocab)) = config.remove("vocab") else { return Err("config.json has no vocab".to_owned()) };
    let env = environment(&dll)?;
    let mut builder = Session::builder(env).map_err(|e| e.to_string())?;
    // Paradee with its token lengths as an output (`onnxpatch`); the plain file when that fails. Kokoro has the output.
    let patched = if style.is_some() { None } else { std::fs::read(model).ok().and_then(|bytes| onnxpatch::with_output(&bytes, chunks::DURATIONS).ok()) };
    let session = match patched.map(|bytes| builder.commit_from_memory(&bytes)) {
        Some(Ok(session)) => session,
        _ => builder.commit_from_file(model).map_err(|e| e.to_string())?,
    };
    let names = Names::load(env, &names_model, &read(&names_json)?, american)?;
    Ok(Maker { session, names, phonemizer, vocab, voice: ISABELLA_ROW, style })
}
