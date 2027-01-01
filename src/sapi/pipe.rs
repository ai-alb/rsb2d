//! The client of the app's voice pipe (protocol: head of the app's `pipe.rs`). Starts the app, hidden, when none runs.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::time::Duration;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HANDLE, HMODULE};
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT};
use windows::Win32::System::Pipes::PeekNamedPipe;

/// ERROR_FILE_NOT_FOUND: no app serves the pipe.
const NOT_FOUND: i32 = 2;
/// A sentence longer than this many samples (ten minutes) is a broken answer.
const MOST_SAMPLES: usize = 24_000 * 600;
const MOST_WORDS: usize = 100_000;

/// One word of a sentence: its bytes in the asked text, and its first sample in the sentence.
pub struct Word {
    pub from: usize,
    pub to: usize,
    pub sample: usize,
}

/// The folder this DLL lies in.
fn folder() -> Option<PathBuf> {
    static HERE: u8 = 0;
    let mut module = HMODULE::default();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    // SAFETY: with this flag the "name" is an address inside the module that is looked for
    unsafe { GetModuleHandleExW(flags, PCWSTR((&HERE as *const u8).cast()), &mut module) }.ok()?;
    let mut path = [0u16; 1024];
    // SAFETY: the buffer and its length
    let length = unsafe { GetModuleFileNameW(Some(module), &mut path) } as usize;
    if length == 0 || length >= path.len() {
        return None;
    }
    PathBuf::from(std::ffi::OsString::from_wide(&path[..length])).parent().map(PathBuf::from)
}

/// The app: where `app.txt` next to the DLL says, else next to the DLL.
fn app() -> Option<PathBuf> {
    let folder = folder()?;
    let noted = std::fs::read_to_string(folder.join("app.txt")).ok().map(PathBuf::from);
    Some(noted.filter(|p| p.is_file()).unwrap_or_else(|| folder.join("rsb2d.exe")))
}

/// The pipe of this user, as the app's `pipe.rs` names it.
fn name() -> String {
    format!(r"\\.\pipe\rsb2d-voice-{}", std::env::var("USERNAME").unwrap_or_default())
}

fn connect(stopped: &dyn Fn() -> bool) -> io::Result<File> {
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    let name = name();
    for attempt in 0..80 {
        if stopped() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match OpenOptions::new().read(true).write(true).open(&name) {
            Ok(pipe) => return Ok(pipe),
            Err(e) => {
                // a running app is between two clients for a moment only: still not there = none runs
                if attempt == 3 && e.raw_os_error() == Some(NOT_FOUND) {
                    if let Some(app) = app() {
                        // a failed start ends in the error below
                        let _ = std::process::Command::new(app).arg("--voice").spawn();
                    }
                }
                last = e;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(last)
}

/// Asks for the sound of `text`. `stopped` is looked at while the app is waited for.
pub fn ask(speed: f32, text: &str, stopped: &dyn Fn() -> bool) -> io::Result<File> {
    let mut pipe = connect(stopped)?;
    let length = u32::try_from(text.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut out = Vec::with_capacity(12 + text.len());
    out.extend(b"R2B1");
    out.extend(speed.to_le_bytes());
    out.extend(length.to_le_bytes());
    out.extend(text.as_bytes());
    pipe.write_all(&out)?;
    Ok(pipe)
}

fn number(pipe: &mut File) -> io::Result<usize> {
    let mut b = [0u8; 4];
    pipe.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b) as usize)
}

/// True = something has come (or the pipe broke, which the read then tells): reading will not wait.
pub fn ready(pipe: &File) -> bool {
    let mut there = 0u32;
    // SAFETY: the handle is the open file's; only the count is asked for
    let looked = unsafe { PeekNamedPipe(HANDLE(pipe.as_raw_handle()), None, 0, None, Some(&mut there), None) };
    looked.is_err() || there > 0
}

/// The words and the 16-bit samples of the next sentence; None = the text is done.
pub fn sentence(pipe: &mut File) -> io::Result<Option<(Vec<Word>, Vec<u8>)>> {
    let broken = || io::Error::from(io::ErrorKind::InvalidData);
    let mut kind = [0u8; 1];
    pipe.read_exact(&mut kind)?;
    match kind[0] {
        0 => return Ok(None),
        1 => {}
        _ => return Err(broken()),
    }
    let count = number(pipe)?;
    if count > MOST_WORDS {
        return Err(broken());
    }
    let mut words = Vec::with_capacity(count);
    for _ in 0..count {
        words.push(Word { from: number(pipe)?, to: number(pipe)?, sample: number(pipe)? });
    }
    let samples = number(pipe)?;
    if samples > MOST_SAMPLES {
        return Err(broken());
    }
    let mut sound = vec![0u8; samples * 2];
    pipe.read_exact(&mut sound)?;
    Ok(Some((words, sound)))
}
