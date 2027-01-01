//! Loads what makes the sound from the voice folder: for the reading of the window and for the pipe (`pipe.rs`). The window reads
//! with the chosen engine; the pipe and the spoken controls always use Paradee.

use std::path::Path;

use ort::session::Session;

use crate::chunks::{self, Chunk, Maker, Sentence};
use crate::g2p::{self, Json};
use crate::names::Names;
use crate::onnxpatch;
use crate::phonemize::Phonemizer;
use crate::phonon::{self, Phonon};
use crate::voice::{self, environment, FILES};

/// The model a reading uses.
pub enum Engine {
    Paradee(Box<Maker>),
    Phonon(Box<Phonon>),
}

impl Engine {
    pub fn load(folder: &Path, voice: i64) -> Result<Engine, String> {
        if voice::phonon() {
            phonon::load(folder).map(|p| Engine::Phonon(Box::new(p)))
        } else {
            load(folder, voice).map(|m| Engine::Paradee(Box::new(m)))
        }
    }

    pub fn make(&mut self, list: &[Sentence], from: usize, speed: f32) -> Result<Chunk, String> {
        match self {
            Engine::Paradee(m) => m.make(list, from, speed),
            Engine::Phonon(p) => p.make(list, from, speed),
        }
    }

    pub fn jump(&mut self, list: &[Sentence], from: usize, byte: usize, speed: f32) -> Result<Chunk, String> {
        match self {
            Engine::Paradee(m) => m.jump(list, from, byte, speed),
            Engine::Phonon(p) => p.jump(list, from, byte, speed),
        }
    }
}

pub fn load(folder: &Path, voice: i64) -> Result<Maker, String> {
    let files = FILES.map(|name| folder.join(name));
    for file in &files {
        if !file.is_file() {
            return Err(format!("file not found: {}", file.display()));
        }
    }
    let [dll, model, config, gold, silver, names_model, names_json, tags] = files;
    let read = |file: &Path| std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()));
    let phonemizer = Phonemizer::load(&read(&gold)?, &read(&silver)?, &read(&tags)?)?;
    let Json::Obj(mut config) = g2p::parse(&mut read(&config)?.chars().peekable(), 0) else { return Err("config.json is not readable".to_owned()) };
    let Some(Json::Obj(vocab)) = config.remove("vocab") else { return Err("config.json has no vocab".to_owned()) };
    let env = environment(&dll)?;
    let mut builder = Session::builder(env).map_err(|e| e.to_string())?;
    // The model with its token lengths as an output (`onnxpatch`); the plain file when that fails.
    let patched = std::fs::read(&model).ok().and_then(|bytes| onnxpatch::with_output(&bytes, chunks::DURATIONS).ok());
    let session = match patched.map(|bytes| builder.commit_from_memory(&bytes)) {
        Some(Ok(session)) => session,
        _ => builder.commit_from_file(&model).map_err(|e| e.to_string())?,
    };
    let names = Names::load(env, &names_model, &read(&names_json)?)?;
    Ok(Maker { session, names, phonemizer, vocab, voice })
}
