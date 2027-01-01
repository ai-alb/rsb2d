//! The clipboard side of another app's text: `Ctrl` + `C` when UI Automation gives no selection, and putting the
//! user's clipboard back.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::DataExchange::{CountClipboardFormats, GetClipboardSequenceNumber, IsClipboardFormatAvailable};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use super::{class_of, Got, How, MOST};
use crate::{clipboard, terminal};

const CF_UNICODETEXT: u32 = 13;
/// The clipboard number last seen: a terminal's text is read from it only when it has been copied since.
pub(super) static CLIP_SEEN: AtomicU32 = AtomicU32::new(0);

/// Puts `old` back on the clipboard.
pub(super) fn put_back(hwnd: HWND, old: &str) {
    // a failed call leaves the copied text on the clipboard
    let _ = clipboard::copy(hwnd, &old.replace('\r', ""));
    // our own writing is not a new copy
    CLIP_SEEN.store(unsafe { GetClipboardSequenceNumber() }, Ordering::Relaxed);
}

/// `WM_PUTBACK`: our copy came late.
pub fn late(hwnd: HWND, lp: LPARAM) {
    // SAFETY: posted by `clipboard::watch_late` with a box that is now ours
    let old = unsafe { Box::from_raw(lp.0 as *mut String) };
    put_back(hwnd, &old);
}

fn down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    let flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

/// Sends `Ctrl` + `C` and takes the text. Not when the clipboard holds something other than text (it could not be put
/// back). Never in a terminal (it would stop the running program): programs there (nvim) keep their selection to
/// themselves, so what was copied since the last look is read.
pub(super) fn copied(window: isize, target: HWND) -> Got {
    let none = Got { text: None, restore: None, how: How::Keys, para: String::new(), source: None, bar: None, more: None, turn: 0 };
    let class = class_of(target);
    if terminal::is(target, &class) {
        let now = unsafe { GetClipboardSequenceNumber() };
        if CLIP_SEEN.swap(now, Ordering::Relaxed) == now {
            return none;
        }
        let text = clipboard::paste(None, MOST).filter(|t| !t.trim().is_empty());
        return Got { text, ..none };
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
            if let Some(old) = old {
                clipboard::watch_late(window, target, before, old);
            }
            return none;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // the app may still be writing the clipboard
    std::thread::sleep(Duration::from_millis(50));
    let text = clipboard::paste(None, MOST).filter(|t| !t.trim().is_empty());
    Got { text, restore: old, how: How::Keys, para: String::new(), source: None, bar: None, more: None, turn: 0 }
}
