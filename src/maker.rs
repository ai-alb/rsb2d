//! Loads what makes the sound from the voice folder: for the reading of the window and for the pipe (`pipe.rs`). The window reads
//! with the chosen engine (`design.md` D48); the pipe and the spoken controls always use Paradee.

use std::path::Path;

use ort::session::Session;

use crate::chunks::{self, Chunk, Maker, Sentence};
use crate::g2p::{self, Json};
use crate::names::Names;
use crate::onnxpatch;
use crate::phonemize::Phonemizer;
use crate::phonon::{self, Phonon};
use crate::voice::{self, environment, FILES};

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

impl Engine {
    pub fn load(folder: &Path, voice: i64) -> Result<Engine, String> {
        match voice::engine() {
            voice::PHONON => phonon::load(folder).map(|p| Engine::Phonon(Box::new(p))),
            voice::KOKORO => load_kokoro(folder, voice).map(|m| Engine::Clauses(Box::new(m))),
            _ => load(folder, voice).map(|m| Engine::Clauses(Box::new(m))),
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

pub fn load(folder: &Path, voice: i64) -> Result<Maker, String> {
    build(folder, &folder.join(FILES[1]), voice, None)
}

fn load_kokoro(folder: &Path, voice: i64) -> Result<Maker, String> {
    let Some(choice) = voice::VOICES.iter().find(|c| c.id == voice) else { return Err("no such voice".to_owned()) };
    let dir = folder.join(KOKORO_FOLDER);
    let table = dir.join(choice.file);
    let bytes = std::fs::read(&table).map_err(|e| format!("{}: {e}", table.display()))?;
    if bytes.is_empty() || bytes.len() % (STYLE * 4) != 0 {
        return Err(format!("not a Kokoro voice file: {}", table.display()));
    }
    let style = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    build(folder, &dir.join(KOKORO_MODEL), voice, Some(style))
}

/// `model`: Paradee's or Kokoro's; the other files are shared. `style`: Kokoro's table, None for Paradee.
fn build(folder: &Path, model: &Path, voice: i64, style: Option<Vec<f32>>) -> Result<Maker, String> {
    let [dll, _, config, gold, silver, names_model, names_json, tags] = FILES.map(|name| folder.join(name));
    for file in [&dll, &config, &gold, &silver, &names_model, &names_json, &tags, &model.to_path_buf()] {
        if !file.is_file() {
            return Err(format!("file not found: {}", file.display()));
        }
    }
    let read = |file: &Path| std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()));
    let phonemizer = Phonemizer::load(&read(&gold)?, &read(&silver)?, &read(&tags)?)?;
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
    let names = Names::load(env, &names_model, &read(&names_json)?)?;
    Ok(Maker { session, names, phonemizer, vocab, voice, style })
}
