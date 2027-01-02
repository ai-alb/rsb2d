//! Loads what makes the sound from the voice folder: for the reading of the window and for the pipe (`pipe.rs`). The window reads
//! with the chosen Kokoro voice; the pipe and the spoken controls always use Kokoro's `Isabella`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ort::environment::Environment;
use ort::ep::cuda::{preload_dylibs, ConvAlgorithmSearch};
use ort::ep::{ArenaExtendStrategy, CUDA};
use ort::session::Session;
use ort::util::preload_dylib;
use ort::value::Tensor;

use crate::chunks::Maker;
use crate::g2p::{self, Json};
use crate::names::Names;
use crate::phonemize::Phonemizer;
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
/// The model of the last reading: its folder and voice.
type Kept = Option<(PathBuf, usize, Arc<Mutex<Maker>>)>;

/// The model for a reading. It stays loaded for the next one: Kokoro's model takes a second or so to load. Both voices use
/// that one model, so another voice only changes what is read with it (`Maker::set_voice`, `design.md` D60).
pub fn kept(folder: &Path, voice: impl FnOnce() -> usize) -> Result<Arc<Mutex<Maker>>, String> {
    static KEPT: Mutex<Kept> = Mutex::new(None);
    // held while loading: quick clicks must not each load a model
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    // asked under the lock: of two loads in the background the later one must not bring back an old choice
    let voice = voice();
    if let Some((f, v, made)) = kept.as_mut() {
        if f.as_path() == folder && !made.is_poisoned() {
            if *v != voice {
                // waits for a call still being made with the old voice
                made.lock().map_err(|_| "the voice engine stopped".to_owned())?.set_voice(voice)?;
                *v = voice;
            }
            return Ok(made.clone());
        }
    }
    // the old one goes first: two models at once take twice the memory
    *kept = None;
    let made = Arc::new(Mutex::new(load_kokoro(folder, voice, true)?));
    *kept = Some((folder.to_path_buf(), voice, made.clone()));
    Ok(made)
}

/// Loads the chosen voice in the background (app start, voice switch), so the first reading need not wait for it. A fault is
/// left for that reading to tell.
pub fn preload(folder: PathBuf) {
    std::thread::spawn(move || {
        let _ = kept(&folder, voice::pick);
    });
}

/// Kokoro's model: on the GPU when the CUDA files are there, start and run, else on the CPU. `DEVICE` says which, and why, if
/// `shown`: the window's own model, not the one of the pipe or `Speak controls`.
fn session(env: &Environment, folder: &Path, model: &Path, shown: bool) -> Result<(Session, bool), String> {
    let (session, gpu, device) = if folder.join(CUDA_PROVIDER).is_file() {
        match gpu_session(env, folder, model) {
            Ok(session) => (session, true, "Kokoro runs on the GPU (CUDA).".to_owned()),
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

/// Kokoro on the GPU, loaded and tried with one run.
fn gpu_session(env: &Environment, folder: &Path, model: &Path) -> Result<Session, String> {
    load_dlls(folder)?;
    let mut session = cuda_session(env, model)?;
    try_run(&mut session)?;
    Ok(session)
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
    Session::builder(env).map_err(|e| e.to_string())?.commit_from_file(model).map_err(|e| e.to_string())
}

fn cuda_session(env: &Environment, model: &Path) -> Result<Session, String> {
    let cuda = CUDA::default()
        // never `Exhaustive`: every clause has its own length, and it would time all methods again for each new one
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
    load_kokoro(folder, 0, false)
}

fn load_kokoro(folder: &Path, voice: usize, shown: bool) -> Result<Maker, String> {
    let files = VoiceFiles::find(folder, voice)?;
    let env = environment(&files.dll)?;
    let (session, gpu) = session(env, folder, &files.model, shown)?;
    let Parts { names, phonemizer, vocab, style } = files.read(env)?;
    Ok(Maker { session, gpu, shown, folder: folder.to_path_buf(), names, phonemizer, vocab, style })
}

impl Maker {
    /// Reads with voice `voice` from now on; the model stays. A fault leaves the old voice whole.
    fn set_voice(&mut self, voice: usize) -> Result<(), String> {
        let files = VoiceFiles::find(&self.folder, voice)?;
        let Parts { names, phonemizer, vocab, style } = files.read(environment(&files.dll)?)?;
        (self.names, self.phonemizer, self.vocab, self.style) = (names, phonemizer, vocab, style);
        Ok(())
    }
}

/// What of a `Maker` belongs to its voice.
struct Parts {
    names: Names,
    phonemizer: Phonemizer,
    vocab: HashMap<String, Json>,
    style: Vec<f32>,
}

/// The files a voice needs, all found, its style table already read.
struct VoiceFiles {
    american: bool,
    style: Vec<f32>,
    dll: PathBuf,
    config: PathBuf,
    gold: PathBuf,
    silver: PathBuf,
    names_model: PathBuf,
    names_json: PathBuf,
    tags: PathBuf,
    model: PathBuf,
}

impl VoiceFiles {
    fn find(folder: &Path, voice: usize) -> Result<VoiceFiles, String> {
        let choice = voice::VOICES.get(voice).ok_or_else(|| "no such voice".to_owned())?;
        let file = folder.join(choice.table);
        let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        if bytes.is_empty() || bytes.len() % (STYLE * 4) != 0 {
            return Err(format!("not a Kokoro voice file: {}", file.display()));
        }
        let style = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        let american = choice.american;
        let [dll, config, mut gold, mut silver, names_model, names_json, tags] = FILES.map(|name| folder.join(name));
        if american {
            [gold, silver] = US_FILES.map(|name| folder.join(name));
        }
        let model = folder.join(KOKORO_FOLDER).join(KOKORO_MODEL);
        for file in [&dll, &config, &gold, &silver, &names_model, &names_json, &tags, &model] {
            if !file.is_file() {
                return Err(format!("file not found: {}", file.display()));
            }
        }
        Ok(VoiceFiles { american, style, dll, config, gold, silver, names_model, names_json, tags, model })
    }

    /// The dictionaries, the sound list and the name model.
    fn read(self, env: &Environment) -> Result<Parts, String> {
        let read = |file: &Path| std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()));
        let mut phonemizer = Phonemizer::load(&read(&self.gold)?, &read(&self.silver)?, &read(&self.tags)?)?;
        if self.american {
            phonemizer.set_american();
        }
        let Json::Obj(mut config) = g2p::parse(&mut read(&self.config)?.chars().peekable(), 0) else { return Err("config.json is not readable".to_owned()) };
        let Some(Json::Obj(vocab)) = config.remove("vocab") else { return Err("config.json has no vocab".to_owned()) };
        let names = Names::load(env, &self.names_model, &read(&self.names_json)?, self.american)?;
        Ok(Parts { names, phonemizer, vocab, style: self.style })
    }
}
