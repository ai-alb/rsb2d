//! The voice for other programs (`design.md` D12): a local pipe that takes a text and gives back its sound, sentence by
//! sentence. The client of it is the Windows voice DLL. All numbers are little-endian.
//!
//! Ask: `R2B1`, speed `f32`, length `u32`, UTF-8 text.
//! Answer, per sentence: `1`, words `u32`, each word's first byte, end byte and first sample (`u32` each), samples `u32`,
//! then 16-bit mono samples at 24 kHz. Then `0`; on a failure `2`, length `u32`, UTF-8 text.
//! A client that stops reading closes the pipe: the rest is not made.

use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::FromRawHandle;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED};
use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT};

use crate::chunks::{self, Chunk, Maker, Sentence};
use crate::db::Db;
use crate::voice::{RATE, SPEED, VOICES};
use crate::{maker, pron};

const MAGIC: &[u8; 4] = b"R2B1";
/// The most a text may be, in bytes.
const MOST: usize = 1_000_000;
const BUFFER: u32 = 65_536;

/// The model is loaded at the first ask and kept; one sentence is made at a time.
static MAKER: Mutex<Option<(PathBuf, Maker)>> = Mutex::new(None);

/// Clients being answered, and whether one came since `alone` last looked.
static CLIENTS: AtomicUsize = AtomicUsize::new(0);
static HEARD: AtomicBool = AtomicBool::new(false);
/// The pipe could not be made: other programs get no voice.
static BROKEN: AtomicBool = AtomicBool::new(false);

pub fn broken() -> bool {
    BROKEN.load(Ordering::SeqCst)
}

/// The pipe without a window (`--voice`, started by the voice DLL): ends after ten minutes with no client.
pub fn alone() {
    serve();
    let mut quiet = 0;
    while quiet < 20 {
        std::thread::sleep(std::time::Duration::from_secs(30));
        let used = HEARD.swap(false, Ordering::SeqCst) || CLIENTS.load(Ordering::SeqCst) > 0;
        quiet = if used { 0 } else { quiet + 1 };
    }
}

/// The pipe of this user: with one name for the whole machine a second signed-in user would get none. Same in
/// `sapi/pipe.rs`.
fn name() -> String {
    format!(r"\\.\pipe\rsb2d-voice-{}", std::env::var("USERNAME").unwrap_or_default())
}

/// Waits for clients until the program ends: on the user's pipe, and on the old common name, which voice DLLs from an
/// earlier `Install` still open.
pub fn serve() {
    listen(name(), true);
    listen(r"\\.\pipe\rsb2d-voice".to_owned(), false);
}

/// `main`: without this pipe other programs get no voice.
fn listen(name: String, main: bool) {
    let name = HSTRING::from(name);
    std::thread::spawn(move || loop {
        // SAFETY: a terminated name, no security attributes: only this user can write to it
        let pipe = unsafe { CreateNamedPipeW(&name, PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, BUFFER, BUFFER, 0, None) };
        // without a pipe there is no voice for other programs; the window works on
        if pipe.is_invalid() {
            if main {
                BROKEN.store(true, Ordering::SeqCst);
            }
            return;
        }
        // SAFETY: a handle just made
        let joined = unsafe { ConnectNamedPipe(pipe, None) };
        // the client may have come between the two calls
        if joined.is_err_and(|e| e.code() != ERROR_PIPE_CONNECTED.to_hresult()) {
            // SAFETY: ours, used no more
            let _ = unsafe { CloseHandle(pipe) };
            continue;
        }
        // SAFETY: the file takes the handle over and closes it
        let client = unsafe { File::from_raw_handle(pipe.0) };
        HEARD.store(true, Ordering::SeqCst);
        std::thread::spawn(move || answer(client));
    });
}

fn ask(client: &mut File) -> Option<(f32, String)> {
    let mut head = [0u8; 12];
    client.read_exact(&mut head).ok()?;
    if &head[..4] != MAGIC {
        return None;
    }
    let speed = f32::from_le_bytes(head[4..8].try_into().ok()?);
    let length = u32::from_le_bytes(head[8..].try_into().ok()?) as usize;
    if !speed.is_finite() || length > MOST {
        return None;
    }
    let mut text = vec![0; length];
    client.read_exact(&mut text).ok()?;
    Some((speed.clamp(*SPEED.start(), *SPEED.end()), String::from_utf8(text).ok()?))
}

/// One client being answered, counted until this is dropped, also by a panic.
struct Busy;

impl Busy {
    fn new() -> Self {
        CLIENTS.fetch_add(1, Ordering::SeqCst);
        Busy
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        CLIENTS.fetch_sub(1, Ordering::SeqCst);
    }
}

fn answer(mut client: File) {
    // a client that never asks is not counted: it must not keep `--voice` running
    let Some((speed, text)) = ask(&mut client) else { return };
    let _busy = Busy::new();
    // a client that has gone needs no news
    let _ = match speak(&mut client, speed, &text) {
        Ok(()) => client.write_all(&[0]),
        Err(why) => {
            let mut out = vec![2];
            out.extend((why.len() as u32).to_le_bytes());
            out.extend(why.as_bytes());
            client.write_all(&out)
        }
    };
}

fn speak(client: &mut File, speed: f32, text: &str) -> Result<(), String> {
    // lines are paragraphs, as in the text box
    let mut base = 0;
    let mut bases = Vec::new();
    let list: Vec<Sentence> = text
        .split('\n')
        .enumerate()
        .flat_map(|(block, whole)| {
            bases.push(base);
            base += whole.len() + 1;
            let start = whole.as_ptr() as usize;
            chunks::sentences(whole).into_iter().map(move |s| {
                let from = s.as_ptr() as usize - start;
                Sentence { block, whole, from, to: from + s.len() }
            })
        })
        .collect();
    let db = Db::open().map_err(|e| e.to_string())?;
    let folder = crate::settings::folder_in(&db);
    pron::set(pron::load(Some(&db), None));
    let mut at = 0;
    while at < list.len() {
        // the lock is let go between sentences, so that a second program is not kept waiting for the whole text
        let chunk = {
            let mut kept = MAKER.lock().unwrap_or_else(|e| e.into_inner());
            if kept.as_ref().is_none_or(|(f, _)| *f != folder) {
                *kept = Some((folder.clone(), maker::load(&folder, VOICES[0].id)?));
            }
            let Some((_, made)) = kept.as_mut() else { return Err("the voice did not load".to_owned()) };
            made.make(&list, at, speed)?
        };
        at = chunk.end.max(at + 1);
        if client.write_all(&frame(&chunk, &bases)).is_err() {
            return Ok(());
        }
    }
    Ok(())
}

/// One sentence as it goes down the pipe, its pause included.
fn frame(chunk: &Chunk, bases: &[usize]) -> Vec<u8> {
    let pause = (chunk.pause.as_secs_f32() * RATE as f32) as usize;
    let count = chunk.samples.len() + pause;
    let mut out = vec![1];
    out.extend((chunk.words.len() as u32).to_le_bytes());
    for word in &chunk.words {
        let base = bases.get(word.block).copied().unwrap_or(0);
        for value in [base + word.from, base + word.to, (word.start.max(0.0) * RATE as f32) as usize] {
            out.extend((value as u32).to_le_bytes());
        }
    }
    out.extend((count as u32).to_le_bytes());
    for s in &chunk.samples {
        out.extend(((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out.resize(out.len() + pause * 2, 0);
    out
}
