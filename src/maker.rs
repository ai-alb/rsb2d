//! Loads what makes the sound from the voice folder: for the reading of the window and for the pipe (`pipe.rs`). The window reads
//! with the chosen engine (`design.md` D48); the pipe and the spoken controls always use Kokoro's `Isabella`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ort::environment::Environment;
use ort::ep::cuda::{preload_dylibs, ConvAlgorithmSearch};
use ort::ep::{ArenaExtendStrategy, CUDA};
use ort::session::Session;
use ort::util::preload_dylib;
use ort::value::Tensor;

use crate::chunks::{Chunk, Maker, Sentence};
use crate::g2p::{self, Json};
use crate::names::Names;
use crate::phonemize::Phonemizer;
use crate::phonon::{self, Phonon};
use crate::timing;
use crate::voice::{self, environment, FILES, US_FILES};

/// Kokoro's own files, in `kokoro` inside the voice folder: the timestamped model and one style table per voice. Its sounds,
/// dictionaries and `config.json` lie in the voice folder itself.
pub const KOKORO_FOLDER: &str = "kokoro";
pub const KOKORO_MODEL: &str = "model.onnx";
/// Numbers in one row of a Kokoro style table.
pub const STYLE: usize = 256;
/// ONNX Runtime's CUDA part: with it in the voice folder (and NVIDIA's DLLs beside it) Kokoro runs on the GPU.
const CUDA_PROVIDER: &str = "onnxruntime_providers_cuda.dll";

/// cuDNN's DLLs that `ort`'s preload leaves out.
const CUDNN_REST: [&str; 2] = ["cudnn_engines_tensor_ir64_9.dll", "cudnn_ext64_9.dll"];
/// Sounds in the run that tries the GPU: as long as a usual clause, since a short one can pass where this fails.
const TRY_SOUNDS: usize = 75;

/// What the window's Kokoro runs on, for `Settings`.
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
pub fn kept(folder: &Path, voice: impl FnOnce() -> usize) -> Result<Arc<Mutex<Engine>>, String> {
    static KEPT: Mutex<Kept> = Mutex::new(None);
    // held while loading: quick clicks must not each load a model
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let engine = voice::engine();
    // Phonon has one voice
    // asked under the lock: of two loads in the background the later one must not bring back an old choice
    let voice = if engine == voice::KOKORO { voice() } else { 0 };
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

/// Loads the chosen engine in the background (app start, engine or voice switch), so the first reading need not wait for it. A fault is left for
/// that reading to tell.
pub fn preload(folder: PathBuf) {
    std::thread::spawn(move || {
        let _ = kept(&folder, voice::pick);
    });
}

impl Engine {
    fn load(folder: &Path, engine: usize, voice: usize) -> Result<Engine, String> {
        match engine {
            voice::PHONON => phonon::load(folder).map(|p| Engine::Phonon(Box::new(p))),
            _ => load_kokoro(folder, voice, true).map(|m| Engine::Clauses(Box::new(m))),
        }
    }

    /// `split`: Kokoro makes the first clause only; `more` makes the next (Phonon always makes the sentence).
    pub fn make(&mut self, list: &[Sentence], from: usize, speed: f32, split: bool) -> Result<Chunk, String> {
        match self {
            Engine::Clauses(m) => m.make(list, from, speed, split),
            Engine::Phonon(p) => p.make(list, from, speed),
        }
    }

    pub fn more(&mut self, list: &[Sentence], from: usize, clause: usize, speed: f32) -> Result<Chunk, String> {
        match self {
            Engine::Clauses(m) => m.more(list, from, clause, speed),
            Engine::Phonon(_) => Err("no clause to read".to_owned()),
        }
    }

    pub fn jump(&mut self, list: &[Sentence], from: usize, byte: usize, speed: f32) -> Result<Chunk, String> {
        match self {
            Engine::Clauses(m) => m.jump(list, from, byte, speed),
            Engine::Phonon(p) => p.jump(list, from, byte, speed),
        }
    }
}

/// Kokoro's model: on the GPU when the CUDA files are there, start and run, else on the CPU. `DEVICE` says which, and why, if
/// `shown`: the window's own model, not the one of the pipe or `Speak controls`.
fn session(env: &Environment, folder: &Path, model: &Path, shown: bool) -> Result<(Session, bool), String> {
    let (session, gpu, device) = if folder.join(CUDA_PROVIDER).is_file() {
        match gpu_session(env, folder, model) {
            Ok((session, way)) => (session, true, format!("Kokoro runs on the GPU (CUDA, way {way}).")),
            Err(why) => (cpu_session(env, model)?, false, cuda_failed(&why)),
        }
    } else {
        (cpu_session(env, model)?, false, "Kokoro runs on the CPU: the CUDA files are not in the voice folder.".to_owned())
    };
    if shown {
        note(device);
    }
    Ok((session, gpu))
}

fn note(device: String) {
    *DEVICE.lock().unwrap_or_else(PoisonError::into_inner) = Some(device);
}

fn cuda_failed(why: &str) -> String {
    format!("Kokoro runs on the CPU: CUDA failed. {}", why.lines().next().unwrap_or_default())
}

/// A run on the GPU failed (the short run at load can pass and a longer one not): the same model on the CPU from here on, and
/// `Settings` says why (`shown` as in `session`).
pub fn to_cpu(folder: &Path, why: &str, shown: bool) -> Result<Session, String> {
    let env = environment(&folder.join(FILES[0]))?;
    let session = cpu_session(env, &folder.join(KOKORO_FOLDER).join(KOKORO_MODEL))?;
    if shown {
        note(cuda_failed(why));
    }
    Ok(session)
}

/// The first way of running on the GPU that loads and runs, and its number. cuDNN can refuse a step laid out one way and
/// take it laid out another. The error is the first way's.
fn gpu_session(env: &Environment, folder: &Path, model: &Path) -> Result<(Session, usize), String> {
    timing::step("CUDA files", || load_dlls(folder))?;
    // (one-dimensional steps as one row instead of one column, how cuDNN picks its method)
    let ways = [(false, ConvAlgorithmSearch::Default), (true, ConvAlgorithmSearch::Default), (true, ConvAlgorithmSearch::Heuristic)];
    let mut first = None;
    for (k, (one_row, search)) in ways.into_iter().enumerate() {
        match cuda_session(env, model, one_row, search).and_then(|mut session| timing::step("warm-up", || try_run(&mut session)).map(|()| session)) {
            Ok(session) => return Ok((session, k + 1)),
            Err(why) => {
                first.get_or_insert(why);
            }
        }
    }
    Err(first.unwrap_or_default())
}

/// CUDA's and cuDNN's DLLs from the voice folder. cuDNN later loads some by name only, so the folder also goes first on
/// this process's `PATH`.
fn load_dlls(folder: &Path) -> Result<(), String> {
    let old = std::env::var_os("PATH").unwrap_or_default();
    if std::env::split_paths(&old).next().as_deref() != Some(folder) {
        let paths = std::iter::once(folder.to_path_buf()).chain(std::env::split_paths(&old));
        // a folder name with `;` cannot be on `PATH`: the preloads below still work
        if let Ok(path) = std::env::join_paths(paths) {
            std::env::set_var("PATH", path);
        }
    }
    // by full path, before the provider asks for them by name
    preload_dylibs(Some(folder), Some(folder)).map_err(|e| e.to_string())?;
    for name in CUDNN_REST {
        // not every cuDNN has these: without them the try run still decides
        let _ = preload_dylib(folder.join(name));
    }
    Ok(())
}

/// One run: a card can load the model and still fail when it runs (cuDNN refuses a step of it).
fn try_run(session: &mut Session) -> Result<(), String> {
    // a pad, the sounds, a pad
    let mut sounds = vec![50i64; TRY_SOUNDS + 2];
    sounds[0] = 0;
    sounds[TRY_SOUNDS + 1] = 0;
    let ids = Tensor::from_array(([1usize, TRY_SOUNDS + 2], sounds)).map_err(|e| e.to_string())?;
    let style = Tensor::from_array(([1usize, STYLE], vec![0.0f32; STYLE])).map_err(|e| e.to_string())?;
    let speed = Tensor::from_array(([1usize], vec![1.0f32])).map_err(|e| e.to_string())?;
    session.run(ort::inputs!["input_ids" => ids, "style" => style, "speed" => speed]).map(|_| ()).map_err(|e| e.to_string())
}

fn cpu_session(env: &Environment, model: &Path) -> Result<Session, String> {
    timing::step("Kokoro file", || Session::builder(env).map_err(|e| e.to_string())?.commit_from_file(model).map_err(|e| e.to_string()))
}

fn cuda_session(env: &Environment, model: &Path, one_row: bool, search: ConvAlgorithmSearch) -> Result<Session, String> {
    let cuda = CUDA::default()
        // never `Exhaustive`: every clause has its own length, and it would time all methods again for each new one
        .with_conv_algorithm_search(search)
        .with_conv1d_pad_to_nc1d(one_row)
        // a small card: take no more of its memory than is asked for
        .with_arena_extend_strategy(ArenaExtendStrategy::SameAsRequested)
        .build()
        .error_on_failure();
    timing::step("Kokoro file", || {
        let builder = Session::builder(env).map_err(|e| e.to_string())?;
        builder.with_execution_providers([cuda]).map_err(|e| e.to_string())?.commit_from_file(model).map_err(|e| e.to_string())
    })
}

/// Kokoro as `Isabella`, for the Windows voice and `Speak controls`.
pub fn load(folder: &Path) -> Result<Maker, String> {
    load_kokoro(folder, 0, false)
}

fn load_kokoro(folder: &Path, voice: usize, shown: bool) -> Result<Maker, String> {
    let choice = voice::VOICES.get(voice).ok_or_else(|| "no such voice".to_owned())?;
    let file = folder.join(choice.table);
    let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    if bytes.is_empty() || bytes.len() % (STYLE * 4) != 0 {
        return Err(format!("not a Kokoro voice file: {}", file.display()));
    }
    let style = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    build(folder, &folder.join(KOKORO_FOLDER).join(KOKORO_MODEL), choice.american, style, shown)
}

/// `style`: the table of the chosen voice.
fn build(folder: &Path, model: &Path, american: bool, style: Vec<f32>, shown: bool) -> Result<Maker, String> {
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
    let mut phonemizer = timing::step("dictionaries", || -> Result<Phonemizer, String> { Phonemizer::load(&read(&gold)?, &read(&silver)?, &read(&tags)?) })?;
    if american {
        phonemizer.set_american();
    }
    let Json::Obj(mut config) = g2p::parse(&mut read(&config)?.chars().peekable(), 0) else { return Err("config.json is not readable".to_owned()) };
    let Some(Json::Obj(vocab)) = config.remove("vocab") else { return Err("config.json has no vocab".to_owned()) };
    let env = timing::step("runtime", || environment(&dll))?;
    let (session, gpu) = session(env, folder, model, shown)?;
    let names = timing::step("names", || -> Result<Names, String> { Names::load(env, &names_model, &read(&names_json)?, american) })?;
    Ok(Maker { session, gpu, shown, folder: folder.to_path_buf(), names, phonemizer, vocab, style })
}
