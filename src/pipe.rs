//! The voice for other programs (`design.md` D12): a local pipe that takes a text and gives back its sound, sentence by
//! sentence. The client of it is the Windows voice DLL. All numbers are little-endian.
//!
//! Ask: `R2B1`, speed `f32`, length `u32`, UTF-8 text.
//! Answer, per sentence: `1`, words `u32`, each word's first byte, end byte and first sample (`u32` each), samples `u32`,
//! then 16-bit mono samples at 24 kHz. Then `0`; on a failure `2`, length `u32`, UTF-8 text.
//! A client that stops reading closes the pipe: the rest is not made.

use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PeekNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT};
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};

use crate::chunks::{self, Chunk, Maker, Sentence};
use crate::db::Db;
use crate::voice::{RATE, SPEED};
use crate::{maker, pron};

const MAGIC: &[u8; 4] = b"R2B1";
/// The most a text may be, in bytes.
const MOST: usize = 1_000_000;
const BUFFER: u32 = 65_536;

/// The model is loaded at the first ask and kept while it is used; one sentence is made at a time. With its folder and
/// when it was last used.
static MAKER: Mutex<Option<(PathBuf, Maker, Instant)>> = Mutex::new(None);
/// A model not used this long is let go.
const IDLE: Duration = Duration::from_secs(600);
/// The longest a client may take to send its ask.
const ASKING: Duration = Duration::from_secs(10);

/// Clients being answered, and whether one came since `alone` last looked.
static CLIENTS: AtomicUsize = AtomicUsize::new(0);
static HEARD: AtomicBool = AtomicBool::new(false);
/// Connections not yet finished with, asked or not.
static OPEN: AtomicUsize = AtomicUsize::new(0);
/// The programs that have asked and still run, by process id. The held handle keeps the id from being used again.
static PROGRAMS: Mutex<Vec<(u32, OwnedHandle)>> = Mutex::new(Vec::new());
/// A program that asked could not be watched: only the idle time ends `--voice` then.
static UNSEEN: AtomicBool = AtomicBool::new(false);
/// The pipe could not be made: other programs get no voice.
static BROKEN: AtomicBool = AtomicBool::new(false);

pub fn broken() -> bool {
    BROKEN.load(Ordering::SeqCst)
}

/// The pipe without a window (`--voice`, started by the voice DLL): ends when the last program that asked has ended, or
/// after ten minutes with no client.
pub fn alone() {
    serve();
    let mut quiet = 0;
    // two looks in a row, so that a program started right after another ended finds this one or none
    let mut left = 0;
    while quiet < IDLE.as_secs() && left < 2 {
        std::thread::sleep(Duration::from_secs(1));
        let used = HEARD.swap(false, Ordering::SeqCst) || CLIENTS.load(Ordering::SeqCst) > 0;
        quiet = if used { 0 } else { quiet + 1 };
        left = if !used && OPEN.load(Ordering::SeqCst) == 0 && programs_gone() { left + 1 } else { 0 };
    }
}

fn running(process: &OwnedHandle) -> bool {
    // SAFETY: the handle is held open; no waiting
    unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 0) == WAIT_TIMEOUT }
}

/// Notes the program at the other end of `client`.
fn watch(client: &File) {
    let mut id = 0;
    // SAFETY: the handle is the open pipe's; the id is written to `id`
    let found = unsafe { GetNamedPipeClientProcessId(HANDLE(client.as_raw_handle()), &mut id) };
    let Ok(mut programs) = PROGRAMS.lock() else { return };
    if found.is_ok() && programs.iter().any(|(known, _)| *known == id) {
        return;
    }
    // SAFETY: only the right to wait for its end is asked for
    match found.and_then(|()| unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, id) }) {
        Ok(process) => {
            programs.retain(|(_, p)| running(p));
            // SAFETY: a handle just opened, owned from here on
            programs.push((id, unsafe { OwnedHandle::from_raw_handle(process.0) }));
        }
        Err(_) => UNSEEN.store(true, Ordering::SeqCst),
    }
}

/// True = programs have asked, and every one of them has ended.
fn programs_gone() -> bool {
    !UNSEEN.load(Ordering::SeqCst) && PROGRAMS.lock().is_ok_and(|p| !p.is_empty() && p.iter().all(|(_, process)| !running(process)))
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
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(60));
        // busy = in use: looked at again later
        if let Ok(mut kept) = MAKER.try_lock() {
            if kept.as_ref().is_some_and(|k| k.2.elapsed() >= IDLE) {
                *kept = None;
            }
        }
    });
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
        OPEN.fetch_add(1, Ordering::SeqCst);
        HEARD.store(true, Ordering::SeqCst);
        std::thread::spawn(move || {
            answer(client);
            OPEN.fetch_sub(1, Ordering::SeqCst);
        });
    });
}

/// `read_exact` that gives up at `end`: a blocking pipe has no time limit of its own.
fn read_by(client: &mut File, mut into: &mut [u8], end: Instant) -> Option<()> {
    while !into.is_empty() {
        let mut there = 0u32;
        // SAFETY: the handle is the open file's; only the count is asked for
        unsafe { PeekNamedPipe(HANDLE(client.as_raw_handle()), None, 0, None, Some(&mut there), None) }.ok()?;
        if Instant::now() >= end {
            return None;
        }
        if there == 0 {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        let most = into.len().min(there as usize);
        let got = client.read(&mut into[..most]).ok()?;
        if got == 0 {
            return None;
        }
        into = &mut std::mem::take(&mut into)[got..];
    }
    Some(())
}

fn ask(client: &mut File) -> Option<(f32, String)> {
    let end = Instant::now() + ASKING;
    let mut head = [0u8; 12];
    read_by(client, &mut head, end)?;
    if &head[..4] != MAGIC {
        return None;
    }
    let speed = f32::from_le_bytes(head[4..8].try_into().ok()?);
    let length = u32::from_le_bytes(head[8..].try_into().ok()?) as usize;
    if !speed.is_finite() || length > MOST {
        return None;
    }
    let mut text = vec![0; length];
    read_by(client, &mut text, end)?;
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
    watch(&client);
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
    pron::set_own(pron::load(Some(&db), None));
    let mut at = 0;
    while at < list.len() {
        // the lock is let go between sentences, so that a second program is not kept waiting for the whole text
        let chunk = {
            // a model left by a panic is let go and loaded again, as for the window (`maker::kept`)
            let mut kept = MAKER.lock().unwrap_or_else(|e| {
                MAKER.clear_poison();
                let mut kept = e.into_inner();
                *kept = None;
                kept
            });
            if kept.as_ref().is_none_or(|(f, ..)| *f != folder) {
                *kept = Some((folder.clone(), maker::load(&folder)?, Instant::now()));
            }
            let Some((_, made, used)) = kept.as_mut() else { return Err("the voice did not load".to_owned()) };
            *used = Instant::now();
            made.make(&list, at, speed, false)?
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
