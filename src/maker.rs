//! Loads what makes the sound from the voice folder: for the reading of the window and for the pipe (`pipe.rs`). The window reads
//! with the chosen engine (`design.md` D48); the pipe and the spoken controls always use Kokoro's `Isabella`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ort::environment::Environment;
use ort::ep::cuda::{preload_dylibs, ConvAlgorithmSearch};
use ort::ep::{ArenaExtendStrategy, CUDA};
use ort::session::Session;
use ort::value::Tensor;

use crate::chunks::{Chunk, Maker, Sentence};
use crate::g2p::{self, Json};
use crate::names::Names;
use crate::phonemize::Phonemizer;
use crate::phonon::{self, Phonon};
use crate::voice::{self, environment, FILES, US_FILES};

/// Kokoro's own files, in `kokoro` inside the voice folder: the timestamped model and one style table per voice. Its sounds,
/// dictionaries and `config.json` lie in the voice folder itself.
pub const KOKORO_FOLDER: &str = "kokoro";
pub const KOKORO_MODEL: &str = "model.onnx";
/// Numbers in one row of a Kokoro style table.
pub const STYLE: usize = 256;
/// ONNX Runtime's CUDA part: with it in the voice folder (and NVIDIA's DLLs beside it) Kokoro runs on the GPU.
const CUDA_PROVIDER: &str = "onnxruntime_providers_cuda.dll";

/// What the last loaded Kokoro runs on, for `Settings`.
static DEVICE: Mutex<Option<String>> = Mutex::new(None);

pub fn device() -> Option<String> {
    DEVICE.lock().unwrap_or_else(PoisonError::into_inner).clone()
}
/// The model a reading uses.
pub enum Engine {
    /// Kokoro: one clause per call.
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
    // Phonon has one voice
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
            _ => load_kokoro(folder, voice).map(|m| Engine::Clauses(Box::new(m))),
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

/// Kokoro's model: on the GPU when the CUDA files are there, start and run, else on the CPU. `DEVICE` says which, and why.
fn session(env: &Environment, folder: &Path, model: &Path) -> Result<(Session, bool), String> {
    let (session, gpu, device) = if folder.join(CUDA_PROVIDER).is_file() {
        match cuda_session(env, folder, model).and_then(|mut session| try_run(&mut session).map(|()| session)) {
            Ok(session) => (session, true, "Kokoro runs on the GPU (CUDA).".to_owned()),
            Err(why) => (cpu_session(env, model)?, false, cuda_failed(&why)),
        }
    } else {
        (cpu_session(env, model)?, false, "Kokoro runs on the CPU: the CUDA files are not in the voice folder.".to_owned())
    };
    note(device);
    Ok((session, gpu))
}

fn note(device: String) {
    *DEVICE.lock().unwrap_or_else(PoisonError::into_inner) = Some(device);
}

fn cuda_failed(why: &str) -> String {
    format!("Kokoro runs on the CPU: CUDA failed. {}", why.lines().next().unwrap_or_default())
}

/// A run on the GPU failed (the short run at load can pass and a longer one not): the same model on the CPU from here on, and
/// `Settings` says why.
pub fn to_cpu(folder: &Path, why: &str) -> Result<Session, String> {
    let env = environment(&folder.join(FILES[0]))?;
    let session = cpu_session(env, &folder.join(KOKORO_FOLDER).join(KOKORO_MODEL))?;
    note(cuda_failed(why));
    Ok(session)
}

/// One short run: a card can load the model and still fail at its first run (cuDNN refuses a step of it).
fn try_run(session: &mut Session) -> Result<(), String> {
    // a pad, four sounds, a pad
    let ids = Tensor::from_array(([1usize, 6], vec![0i64, 50, 50, 50, 50, 0])).map_err(|e| e.to_string())?;
    let style = Tensor::from_array(([1usize, STYLE], vec![0.0f32; STYLE])).map_err(|e| e.to_string())?;
    let speed = Tensor::from_array(([1usize], vec![1.0f32])).map_err(|e| e.to_string())?;
    session.run(ort::inputs!["input_ids" => ids, "style" => style, "speed" => speed]).map(|_| ()).map_err(|e| e.to_string())
}

fn cpu_session(env: &Environment, model: &Path) -> Result<Session, String> {
    Session::builder(env).map_err(|e| e.to_string())?.commit_from_file(model).map_err(|e| e.to_string())
}

fn cuda_session(env: &Environment, folder: &Path, model: &Path) -> Result<Session, String> {
    // by full path, before the provider asks for them by name
    preload_dylibs(Some(folder), Some(folder)).map_err(|e| e.to_string())?;
    let cuda = CUDA::default()
        // every clause has its own length: the default search would time all ways again for each new one
        .with_conv_algorithm_search(ConvAlgorithmSearch::Default)
        // a small card: take no more of its memory than is asked for
        .with_arena_extend_strategy(ArenaExtendStrategy::SameAsRequested)
        .build()
        .error_on_failure();
    let builder = Session::builder(env).map_err(|e| e.to_string())?;
    builder.with_execution_providers([cuda]).map_err(|e| e.to_string())?.commit_from_file(model).map_err(|e| e.to_string())
}

/// Kokoro as `Isabella`, for the Windows voice and `Speak controls`.
pub fn load(folder: &Path) -> Result<Maker, String> {
    load_kokoro(folder, 0)
}

fn load_kokoro(folder: &Path, voice: usize) -> Result<Maker, String> {
    let choice = voice::VOICES.get(voice).ok_or_else(|| "no such voice".to_owned())?;
    let file = folder.join(choice.table);
    let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    if bytes.is_empty() || bytes.len() % (STYLE * 4) != 0 {
        return Err(format!("not a Kokoro voice file: {}", file.display()));
    }
    let style = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    build(folder, &folder.join(KOKORO_FOLDER).join(KOKORO_MODEL), choice.american, style)
}

/// `style`: the table of the chosen voice.
fn build(folder: &Path, model: &Path, american: bool, style: Vec<f32>) -> Result<Maker, String> {
    let [dll, config, mut gold, mut silver, names_model, names_json, tags] = FILES.map(|name| folder.join(name));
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
    let (session, gpu) = session(env, folder, model)?;
    let names = Names::load(env, &names_model, &read(&names_json)?, american)?;
    Ok(Maker { session, gpu, folder: folder.to_path_buf(), names, phonemizer, vocab, style })
}
