//! Which windows of other apps are terminals.

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

/// A terminal: there `Ctrl` + `C` can end the running program, so only what was copied before is read.
pub fn is(window: HWND, class: &str) -> bool {
    match class {
        "ConsoleWindowClass" | "CASCADIA_HOSTING_WINDOW_CLASS" | "mintty" | "VirtualConsoleClass" | "org.wezfurlong.wezterm" | "PuTTY" | "PuTTYtel" | "VTWin32" => true,
        // the default class of all apps made with winit: Alacritty is told by its program's name
        "Window Class" => program(window).to_ascii_lowercase().starts_with("alacritty"),
        _ => false,
    }
}

/// The file name of the program that owns `window`; empty when Windows does not tell.
fn program(window: HWND) -> String {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) }) else { return String::new() };
    let mut path = [0u16; 1024];
    let mut n = path.len() as u32;
    let got = unsafe { QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut n) };
    // SAFETY: the handle is ours
    let _ = unsafe { CloseHandle(handle) };
    if got.is_err() {
        return String::new();
    }
    String::from_utf16_lossy(&path[..n as usize]).rsplit('\\').next().unwrap_or_default().to_owned()
}
