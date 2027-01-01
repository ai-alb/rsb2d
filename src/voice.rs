//! Read aloud: text through Kokoro or Phonon, all files from the voice folder. The reading thread and its control stay together.
//! Copy of `rsb` `voice.rs`; the window is woken with a message instead of a repaint request.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::ops::{Range, RangeInclusive};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ort::environment::Environment;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::chunks::{self, Chunk, Sentence};
use crate::db::Db;
use crate::sound::{wav, Playing};
use crate::timing::{self, Wait};

/// Posted to the window when the reading has something new.
pub const WM_VOICE: u32 = WM_APP + 1;

/// The window of the app, as the reading thread wakes it.
#[derive(Clone, Copy)]
pub struct Waker(pub isize);

impl Waker {
    pub fn request_repaint(&self) {
        // a window that is gone needs no news
        let _ = unsafe { PostMessageW(Some(HWND(self.0 as *mut core::ffi::c_void)), WM_VOICE, WPARAM(0), LPARAM(0)) };
    }
}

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

/// What the controls tell the reading thread, and the sentence it is reading.
#[derive(Default)]
struct Control {
    stop: AtomicBool,
    paused: AtomicBool,
    /// Sentences to move by; 0: none.
    skip: AtomicIsize,
    /// A clicked place to go on from: its block and byte in the block text.
    seek: Mutex<Option<(usize, usize)>>,
    /// The sentence being read: its block, its bytes in the block text, and whether the view may jump to it (the first
    /// one, or the one after Previous / Next).
    block: AtomicUsize,
    from: AtomicUsize,
    to: AtomicUsize,
    first: AtomicBool,
    /// Sentences announced so far.
    count: AtomicUsize,
    /// The word being said (its block and bytes in the block text), when there is one.
    word_on: AtomicBool,
    word_block: AtomicUsize,
    word_from: AtomicUsize,
    word_to: AtomicUsize,
    /// The sound being played has no word times: its sentence is marked instead.
    wordless: AtomicBool,
    /// The reading came to the end of the book and paused there: Play does nothing then. Previous or a click go on.
    ended: AtomicBool,
}

/// A sentence the voice has begun. The view follows it (html `ttsScrollTo`). `far` and `jumped` are the view's own notes.
pub struct Reading {
    pub block: usize,
    pub from: usize,
    pub to: usize,
    pub first: bool,
    pub far: bool,
    pub jumped: bool,
}

#[derive(Default)]
pub struct Voice {
    /// The folder the user chose; None: `tts` in the data folder.
    pub chosen: Option<PathBuf>,
    job: Option<Receiver<Result<(), String>>>,
    control: Arc<Control>,
    /// The book being read.
    pub book: Option<String>,
    /// Sentences already handed out by `controls`.
    seen: usize,
}

impl Voice {
    pub fn folder(&self) -> PathBuf {
        self.chosen.clone().unwrap_or_else(|| Db::folder().join("tts"))
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn paused(&self) -> bool {
        self.control.paused.load(Ordering::Relaxed)
    }

    /// The reading came to the end of its text and waits there.
    pub fn ended(&self) -> bool {
        self.control.ended.load(Ordering::Relaxed)
    }

    /// The previous (-1) or the next (1) sentence.
    pub fn skip(&self, by: isize) {
        self.control.skip.store(by, Ordering::Relaxed);
    }

    /// Goes on from the word at byte `byte` of block `block`, also when paused.
    pub fn seek(&self, block: usize, byte: usize) {
        if let Ok(mut seek) = self.control.seek.lock() {
            *seek = Some((block, byte));
        }
        crate::tell::hush();
        self.control.paused.store(false, Ordering::Relaxed);
    }

    pub fn toggle_pause(&self) {
        if self.control.ended.load(Ordering::Relaxed) {
            return;
        }
        // going on: a control's name still being made must not cut the reading's sound
        if self.control.paused.fetch_xor(true, Ordering::Relaxed) {
            crate::tell::hush();
        }
    }

    pub fn stop(&mut self) {
        self.control.stop.store(true, Ordering::Relaxed);
        self.job = None;
    }

    /// The view is about to jump elsewhere (html `ttsYield`): reading pauses, or following it would pull the view back. The engine
    /// stays on: only the stop button or key, another book or an error ends it.
    pub fn give_way(&self) {
        if self.busy() {
            self.control.paused.store(true, Ordering::Relaxed);
        }
    }

    /// Reads `blocks` (the text of each block, its place is the block number) on its own thread, from block `top`, or from the
    /// word at byte `byte` of it.
    pub fn start(&mut self, ctx: Waker, blocks: Arc<Vec<String>>, top: usize, byte: Option<usize>) {
        self.stop();
        self.seen = 0;
        self.control = Arc::new(Control::default());
        // A click starts as a jump within the reading.
        if let Some(byte) = byte {
            self.seek(top, byte);
        }
        let (send, receive) = mpsc::channel();
        let (ctx, folder, control, voice) = (ctx, self.folder(), self.control.clone(), pick());
        std::thread::spawn(move || {
            // a panic, here or on the synth thread, must reach the window as an error (R45)
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read_aloud(&folder, voice, &blocks, top, &control, &ctx)));
            let _ = send.send(done.unwrap_or_else(|_| Err("the voice engine stopped".to_owned())));
            ctx.request_repaint();
        });
        self.job = Some(receive);
    }

    /// The sentence the voice has begun, once, when it is a new one.
    pub fn announce(&mut self) -> Option<Reading> {
        if !self.busy() {
            return None;
        }
        let count = self.control.count.load(Ordering::Acquire);
        if count == self.seen {
            return None;
        }
        self.seen = count;
        let c = &self.control;
        Some(Reading {
            block: c.block.load(Ordering::Relaxed),
            from: c.from.load(Ordering::Relaxed),
            to: c.to.load(Ordering::Relaxed),
            first: c.first.load(Ordering::Relaxed),
            far: false,
            jumped: false,
        })
    }

    /// The word being said, as (block, bytes in the block text), while the voice reads.
    pub fn word(&self) -> Option<(usize, Range<usize>)> {
        let c = &self.control;
        (self.busy() && c.word_on.load(Ordering::Relaxed)).then(|| (c.word_block.load(Ordering::Relaxed), c.word_from.load(Ordering::Relaxed)..c.word_to.load(Ordering::Relaxed)))
    }

    /// The voice reads and the model gave no word times for what is heard.
    pub fn wordless(&self) -> bool {
        self.busy() && self.control.wordless.load(Ordering::Relaxed)
    }

    /// The error of a finished reading, once.
    pub fn poll(&mut self) -> Option<String> {
        let done = match self.job.as_ref()?.try_recv() {
            Ok(done) => done,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("the voice engine stopped".to_owned()),
        };
        self.job = None;
        done.err().map(|e| format!("Read aloud: {e}"))
    }
}

fn read_aloud(folder: &Path, voice: usize, blocks: &[String], top: usize, control: &Control, ctx: &Waker) -> Result<(), String> {
    // stopped before it began: nothing to load
    if control.stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let since = Instant::now();
    let engine = crate::maker::kept(folder, voice)?;
    let wait = Wait::new(since, since.elapsed());
    // Each sentence with its place in the block text, in bytes.
    let list: Vec<Sentence> = blocks
        .iter()
        .enumerate()
        .flat_map(|(block, whole)| {
            let base = whole.as_ptr() as usize;
            chunks::sentences(whole).into_iter().map(move |s| {
                let from = s.as_ptr() as usize - base;
                Sentence { block, whole: whole.as_str(), from, to: from + s.len() }
            })
        })
        .collect();
    let list = list.as_slice();
    std::thread::scope(|scope| {
        let (ask, asked) = mpsc::channel::<Ask>();
        let (give, made) = mpsc::channel();
        // Ends when `ask` is dropped, at the end of `perform`.
        scope.spawn(move || {
            while let Ok(mut call) = asked.recv() {
                // only the latest counts: quick Next or clicks must not wait for the calls nobody wants any more (R58)
                while let Ok(later) = asked.try_recv() {
                    call = later;
                }
                let (from, speed, word, part) = call;
                // the reading before may still be making its last call
                let Ok(mut maker) = engine.lock() else { break };
                if control.stop.load(Ordering::Relaxed) {
                    break;
                }
                // runs of a call that was not sent must not count for this one
                timing::take();
                let made = match (part, word) {
                    (Part::Rest(clause), _) => maker.more(list, from, clause, speed),
                    (_, Some(byte)) => maker.jump(list, from, byte, speed),
                    (part, None) => maker.make(list, from, speed, part == Part::First),
                };
                if give.send((made, timing::take())).is_err() {
                    break;
                }
            }
        });
        let start = list.partition_point(|s| s.block < top);
        perform(ask, made, list, start, wait, control, ctx)
    })
}

/// A call to make: its first sentence, the speed, the clicked byte when it starts at a clicked word, and how much of it.
type Ask = (usize, f32, Option<usize>, Part);

#[derive(Clone, Copy, PartialEq)]
enum Part {
    /// The whole sentence: made ahead.
    Whole,
    /// Its first clause: its sound is waited for (`design.md` D54).
    First,
    /// This clause, to be joined to the ones before it.
    Rest(usize),
}

/// Joins the clause `more` to the sound `c`, also while it plays.
fn join(c: &mut Chunk, more: Chunk, sound: Option<&mut Playing>, began: &mut Option<Instant>) -> Result<(), String> {
    let (length, seconds) = (c.length(), c.samples.len() as f32 / RATE as f32);
    c.words.extend(more.words.into_iter().map(|w| chunks::Timed { start: w.start + seconds, ..w }));
    c.samples.extend_from_slice(&more.samples);
    c.marks = vec![c.samples.len() as f32 / RATE as f32];
    c.rest = more.rest;
    if let (Some(sound), Some(t)) = (sound, began.as_mut()) {
        // it came late: the sound before it is over, so the time of its words starts now
        if let Some(late) = t.elapsed().checked_sub(length) {
            *t += late;
        }
        sound.append(wav(&more.samples, volume() / 100.0))?;
    }
    Ok(())
}

/// Plays the calls one after the other and does what the controls say. Each next call is asked for while one plays.
fn perform(
    ask: Sender<Ask>,
    made: Receiver<(Result<Chunk, String>, timing::Cost)>,
    list: &[Sentence],
    start: usize,
    first: Wait,
    control: &Control,
    ctx: &Waker,
) -> Result<(), String> {
    let gone = || "the voice engine stopped".to_owned();
    // The sentence to read from, and the one that is heard.
    let (mut at, mut now): (usize, usize) = (start, start);
    // The clicked byte the call at `at` starts from, until that call is taken.
    let mut word: Option<usize> = None;
    // The call that starts at `at`, the one made ahead, and the start of the one that is being made.
    let (mut chunk, mut next): (Option<Chunk>, Option<Chunk>) = (None, None);
    let mut asked: Option<(usize, Option<usize>)> = None;
    // The next clause of `chunk` has been asked for.
    let mut tail = false;
    let mut began: Option<Instant> = None;
    // The start or click not heard yet, for the time shown in `Settings`.
    let mut wait = Some(first);
    let mut told: Option<usize> = None;
    // The view may jump to the sentence: the first one, or the one after Previous / Next.
    let mut jump = true;
    // Dropping it stops this thread's own sound only: a sample or a control's name plays on (R43).
    let mut sound: Option<Playing> = None;
    let mut tell = |heard: usize, jump: &mut bool| {
        let Some(s) = list.get(heard) else { return };
        if told == Some(heard) && !*jump {
            return;
        }
        told = Some(heard);
        control.block.store(s.block, Ordering::Relaxed);
        control.from.store(s.from, Ordering::Relaxed);
        control.to.store(s.to, Ordering::Relaxed);
        control.first.store(*jump, Ordering::Relaxed);
        control.count.fetch_add(1, Ordering::Release);
        ctx.request_repaint();
        *jump = false;
    };
    // The word to mark: told to the view when it changes.
    let light = |word: Option<&chunks::Timed>| match word {
        Some(w) => {
            let same = control.word_on.load(Ordering::Relaxed) && control.word_block.load(Ordering::Relaxed) == w.block && control.word_from.load(Ordering::Relaxed) == w.from;
            control.word_block.store(w.block, Ordering::Relaxed);
            control.word_from.store(w.from, Ordering::Relaxed);
            control.word_to.store(w.to, Ordering::Relaxed);
            control.word_on.store(true, Ordering::Relaxed);
            control.wordless.store(false, Ordering::Relaxed);
            if !same {
                ctx.request_repaint();
            }
        }
        None => {
            let had = control.word_on.swap(false, Ordering::Relaxed);
            if !control.wordless.swap(true, Ordering::Relaxed) || had {
                ctx.request_repaint();
            }
        }
    };
    while !control.stop.load(Ordering::Relaxed) {
        let clicked = control.seek.lock().ok().and_then(|mut s| s.take());
        if let Some((block, byte)) = clicked {
            control.ended.store(false, Ordering::Relaxed);
            drop(sound.take());
            // Nothing is marked until the sound from the clicked word starts (html `ttsClick`).
            control.word_on.store(false, Ordering::Relaxed);
            control.wordless.store(false, Ordering::Relaxed);
            ctx.request_repaint();
            // The sentence of the byte, or the first one after it.
            at = list.partition_point(|s| (s.block, s.to) <= (block, byte)).min(list.len().saturating_sub(1));
            now = at;
            word = list.get(at).map(|s| if s.block == block { byte } else { 0 });
            (chunk, next, began, jump) = (None, None, None, true);
            // a click that starts the reading keeps the time from the start
            wait.get_or_insert_with(|| Wait::new(Instant::now(), Duration::ZERO));
        }
        if at >= list.len() {
            if list.is_empty() {
                break;
            }
            // The end of the reading: the engine stays on, paused at the last sentence. Play, Previous or a click
            // on a word goes on from there.
            control.paused.store(true, Ordering::Relaxed);
            control.ended.store(true, Ordering::Relaxed);
            ctx.request_repaint();
            let last = list.len() - 1;
            (at, now) = (last, last);
            (chunk, next, asked, began) = (None, None, None, None);
        }
        loop {
            match made.try_recv() {
                Ok((done, cost)) => {
                    if let Some(wait) = wait.as_mut() {
                        wait.add(cost);
                    }
                    let done = done?;
                    if let Some(clause) = done.part {
                        // one that the sound no longer waits for is dropped
                        if let Some(c) = chunk.as_mut().filter(|c| c.from == done.from && c.speed == done.speed && c.rest == Some(clause)) {
                            join(c, done, sound.as_mut(), &mut began)?;
                            tail = false;
                        }
                        continue;
                    }
                    if asked == Some((done.from, done.word)) {
                        asked = None;
                    }
                    next = Some(done);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Err(gone()),
            }
        }
        if chunk.is_none() && next.as_ref().is_some_and(|c| c.from == at && c.speed == speed() && c.word == word) {
            chunk = next.take();
            word = None;
            tail = false;
        }
        let by = control.skip.swap(0, Ordering::Relaxed);
        if by != 0 {
            control.ended.store(false, Ordering::Relaxed);
            drop(sound.take());
            at = now.saturating_add_signed(by);
            now = at;
            (chunk, began, jump, word) = (None, None, true, None);
            wait = None;
            continue;
        }
        let paused = control.paused.load(Ordering::Relaxed);
        if paused {
            wait = None;
        }
        // Where the next call starts, once this one is over; `drop_call`: this one no longer starts at `at`.
        let (mut done, mut drop_call) = (None, false);
        match (&chunk, began) {
            (Some(c), Some(t)) => {
                if paused {
                    // Play again starts the sentence that was heard from its beginning.
                    drop(sound.take());
                    began = None;
                    if now != at {
                        at = now;
                        drop_call = true;
                    }
                } else if c.rest.is_none() && t.elapsed() >= c.length() + c.pause {
                    done = Some(c.end);
                } else {
                    let heard = t.elapsed().as_secs_f32();
                    now = c.heard(heard);
                    tell(now, &mut jump);
                    light(c.word_at(heard));
                }
            }
            (Some(c), None) => {
                if c.samples.is_empty() {
                    done = c.rest.is_none().then_some(c.end);
                } else {
                    now = at;
                    tell(now, &mut jump);
                    if !paused {
                        light(c.word_at(0.0));
                        let made = Playing::new(wav(&c.samples, volume() / 100.0));
                        made.play()?;
                        sound = Some(made);
                        began = Some(Instant::now());
                        if let Some(wait) = wait.take() {
                            wait.heard();
                            ctx.request_repaint();
                        }
                    }
                }
            }
            (None, _) => {
                // Not at the end of the book: the last sentence would be made again and never played (R55).
                if asked != Some((at, word)) && !control.ended.load(Ordering::Relaxed) {
                    ask.send((at, speed(), word, Part::First)).map_err(|_| gone())?;
                    asked = Some((at, word));
                }
            }
        }
        if drop_call {
            chunk = None;
        }
        if let Some(end) = done {
            drop(sound.take());
            at = end;
            now = end;
            (chunk, began) = (None, None);
            continue;
        }
        if let Some(c) = &chunk {
            // the rest of this sentence first: the thread that makes takes the latest call only
            if let Some(clause) = c.rest {
                if !tail {
                    ask.send((c.from, c.speed, None, Part::Rest(clause))).map_err(|_| gone())?;
                    // it may replace a call not begun yet: that one must be asked for again
                    asked = None;
                    tail = true;
                }
            } else if c.end < list.len() && asked != Some((c.end, None)) && next.as_ref().is_none_or(|n| n.from != c.end || n.speed != speed() || n.word.is_some()) {
                ask.send((c.end, speed(), None, Part::Whole)).map_err(|_| gone())?;
                asked = Some((c.end, None));
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}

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
