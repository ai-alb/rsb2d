//! Puts the voice into Windows and takes it out (`design.md` D12): the registry entries that point SAPI 5 and OneCore
//! programs to the two voice DLLs next to the exe. Writing them needs an administrator, so the app starts itself again,
//! elevated, with `--install-voice` or `--remove-voice`.

use std::path::{Path, PathBuf};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND, LPARAM, WPARAM};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_HIDE, WM_APP};

/// Posted to the window when the elevated run has ended; `wparam` 1 = it did its work.
pub const WM_INSTALLED: u32 = WM_APP + 5;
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

fn folder() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.to_path_buf())
}

/// True = both DLLs lie next to the exe.
pub fn dlls() -> bool {
    folder().is_some_and(|f| f.join(DLL64).is_file() && f.join(DLL32).is_file())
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

/// The elevated run: does what `arg` asks; false = it failed, or `arg` asks for neither.
pub fn elevated(arg: &str) -> bool {
    match arg {
        INSTALL => dlls() && folder().is_some_and(|f| register(&f)),
        REMOVE => unregister(),
        _ => false,
    }
}

/// Starts the app again as administrator with `arg`; `WM_INSTALLED` tells how it went.
pub fn ask(main: HWND, arg: &'static str) {
    let main = main.0 as isize;
    std::thread::spawn(move || {
        let done = run(arg);
        // a closed window needs no answer
        let _ = unsafe { PostMessageW(Some(HWND(main as *mut core::ffi::c_void)), WM_INSTALLED, WPARAM(usize::from(done)), LPARAM(0)) };
    });
}

/// False also when the user says no to the administrator prompt.
fn run(arg: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let file = HSTRING::from(exe.as_os_str());
    let parameters = HSTRING::from(arg);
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
