//! Text of another app: the hotkey reads what is selected there. UI Automation first, else `Ctrl` + `C`.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::DataExchange::{CountClipboardFormats, GetClipboardSequenceNumber, IsClipboardFormatAvailable};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, PostMessageW, WM_APP};

use crate::clipboard;

/// Posted to the window with a boxed `Got` in `lparam`.
pub const WM_OTHER: u32 = WM_APP + 2;
pub const HOTKEY: i32 = 1;
const CF_UNICODETEXT: u32 = 13;
/// The most that is taken, in UTF-16 units.
const MOST: usize = 1_000_000;

pub struct Got {
    pub text: Option<String>,
    /// The clipboard as it was before our copy: to be put back by the window (the clipboard wants an owner on its thread).
    pub restore: Option<String>,
}

/// `Ctrl` + `Alt` + `R`. False = another program has it.
pub fn register(hwnd: HWND) -> bool {
    unsafe { RegisterHotKey(Some(hwnd), HOTKEY, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, u32::from(b'R')) }.is_ok()
}

/// Fetches on its own thread: another app can be slow to answer.
pub fn fetch(hwnd: HWND) {
    let (window, target) = (hwnd.0 as isize, unsafe { GetForegroundWindow() }.0 as isize);
    std::thread::spawn(move || {
        let hwnd = HWND(window as *mut core::ffi::c_void);
        let got = match selection() {
            Some(text) => Got { text: Some(text), restore: None },
            None => copied(HWND(target as *mut core::ffi::c_void)),
        };
        let raw = Box::into_raw(Box::new(got));
        if unsafe { PostMessageW(Some(hwnd), WM_OTHER, WPARAM(0), LPARAM(raw as isize)) }.is_err() {
            // SAFETY: not delivered, so still ours
            drop(unsafe { Box::from_raw(raw) });
        }
    });
}

/// The selected text of the focused element, by UI Automation.
fn selection() -> Option<String> {
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return None;
    }
    let text = (|| -> windows::core::Result<String> {
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let pattern: IUIAutomationTextPattern = uia.GetFocusedElement()?.GetCurrentPatternAs(UIA_TextPatternId)?;
            let ranges = pattern.GetSelection()?;
            let mut out = String::new();
            for i in 0..ranges.Length()? {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&ranges.GetElement(i)?.GetText(MOST as i32)?.to_string());
            }
            Ok(out)
        }
    })();
    unsafe { CoUninitialize() };
    text.ok().filter(|t| !t.trim().is_empty())
}

fn down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    let flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

/// Sends `Ctrl` + `C` and takes the text. Not in a terminal (it would stop the running program), and not when the
/// clipboard holds something other than text (it could not be put back).
fn copied(target: HWND) -> Got {
    let none = Got { text: None, restore: None };
    let mut class = [0u16; 64];
    let n = unsafe { GetClassNameW(target, &mut class) }.max(0) as usize;
    let class = String::from_utf16_lossy(&class[..n]);
    if class == "ConsoleWindowClass" || class == "CASCADIA_HOSTING_WINDOW_CLASS" {
        return none;
    }
    let has_text = unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }.is_ok();
    if !has_text && unsafe { CountClipboardFormats() } != 0 {
        return none;
    }
    // the keys of the hotkey must be up, or the app sees Ctrl + Alt + C
    let since = Instant::now();
    while down(VK_CONTROL) || down(VK_MENU) || down(VK_SHIFT) || down(VK_LWIN) || down(VK_RWIN) {
        if since.elapsed() > Duration::from_secs(2) {
            return none;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let old = has_text.then(|| clipboard::paste(None, MOST)).flatten();
    let before = unsafe { GetClipboardSequenceNumber() };
    let c = VIRTUAL_KEY(u16::from(b'C'));
    let keys = [key(VK_CONTROL, false), key(c, false), key(c, true), key(VK_CONTROL, true)];
    if unsafe { SendInput(&keys, std::mem::size_of::<INPUT>() as i32) } == 0 {
        return none;
    }
    while unsafe { GetClipboardSequenceNumber() } == before {
        if since.elapsed() > Duration::from_secs(3) {
            return none;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // the app may still be writing the clipboard
    std::thread::sleep(Duration::from_millis(50));
    let text = clipboard::paste(None, MOST).filter(|t| !t.trim().is_empty());
    Got { text, restore: old }
}
