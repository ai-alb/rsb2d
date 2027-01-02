//! Puts the voice into Windows and takes it out (`design.md` D12): the registry entries that point SAPI 5 and OneCore
//! programs to the two voice DLLs. `Install` first downloads the DLLs from the newest release into `voice` in the data
//! folder and notes there where the exe is (`app.txt`, read by the DLL). Writing the registry needs an administrator, so
//! the app starts itself again, elevated, with `--install-voice` or `--remove-voice` and that folder: the administrator
//! may be another account, with another data folder.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND, LPARAM, WPARAM};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_HIDE, WM_APP};

use crate::db::Db;

/// Posted to the window when the work has ended; `wparam` is one of the five below.
pub const WM_INSTALLED: u32 = WM_APP + 5;
pub const DONE: usize = 0;
pub const FAILED: usize = 1;
pub const NO_DOWNLOAD: usize = 2;
/// The new files came but could not take the place of the old ones.
pub const NOT_PLACED: usize = 3;
/// The new files are in place, but the registry was not written.
pub const NOT_REGISTERED: usize = 4;
const RELEASE: &str = "https://github.com/ai-alb/rsb2d/releases/latest/download";
/// `CREATE_NO_WINDOW`: no console flashes up for `curl`.
const NO_WINDOW: u32 = 0x0800_0000;
const APP_FILE: &str = "app.txt";
/// The most replaced DLLs of one name kept while programs still hold them.
const KEPT: usize = 10;
pub const INSTALL: &str = "--install-voice";
pub const REMOVE: &str = "--remove-voice";

/// The class of the engine (`sapi/lib.rs` `CLSID`).
const CLSID: &str = "{3C1F9A52-7D4E-4B8A-9E21-5A6B0C8D2F17}";
const DLL64: &str = "rsb2d_voice64.dll";
const DLL32: &str = "rsb2d_voice32.dll";
const NAME: &str = "rsb2d Isabella";
/// The voice's entry: SAPI 5 for 64-bit and 32-bit programs, and the list newer programs read.
const TOKENS: [&str; 3] = [
    r"SOFTWARE\Microsoft\Speech\Voices\Tokens\rsb2d-isabella",
    r"SOFTWARE\WOW6432Node\Microsoft\Speech\Voices\Tokens\rsb2d-isabella",
    r"SOFTWARE\Microsoft\Speech_OneCore\Voices\Tokens\rsb2d-isabella",
];
const CLASSES: [(&str, &str); 2] = [(r"SOFTWARE\Classes\CLSID", DLL64), (r"SOFTWARE\Classes\WOW6432Node\CLSID", DLL32)];

/// Where the DLLs are kept.
fn folder() -> PathBuf {
    Db::folder().join("voice")
}

/// Notes where the exe is, for the DLL to start it. Also at every start, so a moved exe is found again.
pub fn remember() -> bool {
    let folder = folder();
    let Ok(exe) = std::env::current_exe() else { return false };
    folder.is_dir() && std::fs::write(folder.join(APP_FILE), exe.to_string_lossy().as_bytes()).is_ok()
}

/// True = the file begins like a Windows program.
fn is_dll(file: &Path) -> bool {
    let mut start = [0u8; 2];
    std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut start)).is_ok() && &start == b"MZ"
}

/// Downloads both DLLs, then puts them in place; nothing is replaced unless both came. The error is `NO_DOWNLOAD` or
/// `NOT_PLACED`.
fn fetch(folder: &Path) -> Result<(), usize> {
    // a folder that is not absolute means there is no data folder: nothing to register
    if !folder.is_absolute() || std::fs::create_dir_all(folder).is_err() {
        return Err(NOT_PLACED);
    }
    let Some(windows) = std::env::var_os("SystemRoot") else { return Err(NO_DOWNLOAD) };
    // the one of Windows, by its whole path
    let curl = PathBuf::from(windows).join("System32").join("curl.exe");
    let came = [DLL64, DLL32].iter().all(|name| {
        let part = folder.join(format!("{name}.new"));
        let done = Command::new(&curl)
            .args(["-sS", "-L", "--fail", "--max-time", "120", "-o"])
            .arg(&part)
            .arg(format!("{RELEASE}/{name}"))
            .creation_flags(NO_WINDOW)
            .status();
        done.is_ok_and(|s| s.success()) && is_dll(&part)
    });
    if !came {
        return Err(NO_DOWNLOAD);
    }
    let mut moved = Vec::new();
    for name in [DLL64, DLL32] {
        let Some(old) = place(folder, name) else {
            // back to the pair that was there
            for (name, old) in moved {
                let _ = std::fs::rename(old, folder.join(name));
            }
            return Err(NOT_PLACED);
        };
        moved.push((name, old));
    }
    Ok(())
}

/// The `n`th name a replaced DLL is kept under.
fn kept(folder: &Path, name: &str, n: usize) -> PathBuf {
    let n = if n == 0 { String::new() } else { n.to_string() };
    folder.join(format!("{name}.old{n}"))
}

/// Puts the downloaded `name` in place and gives where the one there before was moved to; None = nothing changed.
fn place(folder: &Path, name: &str) -> Option<PathBuf> {
    let dll = folder.join(name);
    // a program that has loaded the voice locks the DLL: it can be renamed, not overwritten or deleted, so each update
    // needs a name that no such program still holds
    let old = (0..KEPT).map(|n| kept(folder, name, n)).find(|old| {
        let _ = std::fs::remove_file(old);
        !old.exists()
    })?;
    let had = dll.exists();
    if had && std::fs::rename(&dll, &old).is_err() {
        return None;
    }
    let placed = std::fs::rename(folder.join(format!("{name}.new")), &dll).is_ok();
    if !placed && had {
        let _ = std::fs::rename(&old, &dll);
    }
    placed.then_some(old)
}

/// Deletes what `fetch` and `remember` put there; a DLL still loaded by a program stays.
fn clear(folder: &Path) {
    for name in [DLL64, DLL32] {
        let _ = std::fs::remove_file(folder.join(name));
        for n in 0..KEPT {
            let _ = std::fs::remove_file(kept(folder, name, n));
        }
    }
    let _ = std::fs::remove_file(folder.join(APP_FILE));
}

/// True = Windows lists the voice.
pub fn installed() -> bool {
    let key = HSTRING::from(TOKENS[0]);
    // SAFETY: only asks whether the value is there
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &key, w!("CLSID"), RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

/// Writes one string value of a key under `HKLM`, making the key. `name` None = the key's own value.
fn set(key: &str, name: Option<&str>, value: &str) -> bool {
    let path = HSTRING::from(key);
    let name = name.map(HSTRING::from);
    let data: Vec<u8> = value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    let mut opened = HKEY::default();
    // SAFETY: terminated strings; the key is closed below
    unsafe {
        if RegCreateKeyExW(HKEY_LOCAL_MACHINE, &path, None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut opened, None) != ERROR_SUCCESS {
            return false;
        }
        let name = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
        let done = RegSetValueExW(opened, name, None, REG_SZ, Some(&data)) == ERROR_SUCCESS;
        let _ = RegCloseKey(opened);
        done
    }
}

fn delete(key: &str) -> bool {
    let path = HSTRING::from(key);
    // SAFETY: only ever one of our own keys, never a shared parent
    let done = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, &path) };
    done == ERROR_SUCCESS || done == ERROR_FILE_NOT_FOUND
}

fn register(folder: &Path) -> bool {
    let classes = CLASSES.iter().all(|(root, dll)| {
        let key = format!(r"{root}\{CLSID}\InprocServer32");
        set(&key, None, &folder.join(dll).to_string_lossy()) && set(&key, Some("ThreadingModel"), "Both")
    });
    classes
        && TOKENS.iter().all(|token| {
            let attributes = format!(r"{token}\Attributes");
            // `809` = British English, the language the name is shown for
            set(token, None, NAME)
                && set(token, Some("809"), NAME)
                && set(token, Some("CLSID"), CLSID)
                && [("Name", NAME), ("Gender", "Female"), ("Age", "Adult"), ("Language", "809"), ("Vendor", "rsb2d")].iter().all(|(n, v)| set(&attributes, Some(n), v))
        })
}

/// Takes out everything `register` wrote; every key is tried even when one fails.
fn unregister() -> bool {
    let tokens = TOKENS.iter().fold(true, |ok, token| delete(token) && ok);
    CLASSES.iter().fold(tokens, |ok, (root, _)| delete(&format!(r"{root}\{CLSID}")) && ok)
}

/// The elevated run: does what `arg` asks; false = it failed, or `arg` asks for neither. `folder` holds the DLLs.
pub fn elevated(arg: &str, folder: &Path) -> bool {
    match arg {
        INSTALL => folder.is_absolute() && folder.join(DLL64).is_file() && folder.join(DLL32).is_file() && register(folder),
        REMOVE => unregister(),
        _ => false,
    }
}

/// Downloads (for `INSTALL`) and starts the app again as administrator with `arg`; `WM_INSTALLED` tells how it went.
pub fn ask(main: HWND, arg: &'static str) {
    let main = main.0 as isize;
    std::thread::spawn(move || {
        let folder = folder();
        let ready = if arg == INSTALL { fetch(&folder).and_then(|()| remember().then_some(()).ok_or(NOT_PLACED)) } else { Ok(()) };
        let done = match ready {
            Err(why) => why,
            Ok(()) if run(arg, &folder) => {
                if arg == REMOVE {
                    clear(&folder);
                }
                DONE
            }
            Ok(()) if arg == INSTALL => NOT_REGISTERED,
            Ok(()) => FAILED,
        };
        // a closed window needs no answer
        let _ = unsafe { PostMessageW(Some(HWND(main as *mut core::ffi::c_void)), WM_INSTALLED, WPARAM(done), LPARAM(0)) };
    });
}

/// False also when the user says no to the administrator prompt.
fn run(arg: &str, folder: &Path) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let file = HSTRING::from(exe.as_os_str());
    // a Windows path holds no quote mark, and this one ends in a name, not a backslash
    let parameters = HSTRING::from(format!("{arg} \"{}\"", folder.display()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: the strings live past the call; the process handle is ours to close
    unsafe {
        if ShellExecuteExW(&mut info).is_err() || info.hProcess.is_invalid() {
            return false;
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        let read = GetExitCodeProcess(info.hProcess, &mut code).is_ok();
        let _ = CloseHandle(info.hProcess);
        read && code == 0
    }
}
