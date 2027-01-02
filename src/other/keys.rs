//! The clipboard side of another app's text: `Ctrl` + `C` when UI Automation gives no selection, and putting the
//! user's clipboard back.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::DataExchange::{CountClipboardFormats, GetClipboardSequenceNumber, IsClipboardFormatAvailable};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use super::{class_of, Got, How, MOST};
use crate::{clipboard, terminal, with_app};

const CF_UNICODETEXT: u32 = 13;
/// The clipboard number last seen: a terminal's text is read from it only when it has been copied since.
pub(super) static CLIP_SEEN: AtomicU32 = AtomicU32::new(0);

/// One copy at a time, until the user's text is back: a second one would take our copy for the user's and put that back.
static COPYING: AtomicBool = AtomicBool::new(false);

/// The copy under way, over when dropped.
struct Copying;

impl Copying {
    /// Waits for the copy before this one. None = it does not end.
    fn wait() -> Option<Copying> {
        let since = Instant::now();
        while COPYING.swap(true, Ordering::Acquire) {
            if since.elapsed() > Duration::from_secs(6) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Some(Copying)
    }
}

impl Drop for Copying {
    fn drop(&mut self) {
        done();
    }
}

/// The user's text has been put back (or could not be): the next copy may start.
pub(super) fn done() {
    COPYING.store(false, Ordering::Release);
}

/// Puts `old` back on the clipboard.
pub(super) fn put_back(hwnd: HWND, old: &str) -> bool {
    // a failed call leaves the copied text on the clipboard
    let done = clipboard::put(hwnd, old);
    // our own writing is not a new copy
    CLIP_SEEN.store(unsafe { GetClipboardSequenceNumber() }, Ordering::Relaxed);
    done
}

/// Says that the user's own copied text is gone. After a reading has started, which clears the line.
pub(super) fn lost() {
    with_app(|a| a.panel.failed = Some("Your copied text could not be put back on the clipboard.".to_owned()));
}

/// `WM_PUTBACK`: our copy came late.
pub fn late(hwnd: HWND, lp: LPARAM) {
    // SAFETY: posted by `clipboard::watch_late` with a box that is now ours
    let old = unsafe { Box::from_raw(lp.0 as *mut String) };
    let put = put_back(hwnd, &old);
    done();
    if !put {
        lost();
    }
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
    let none = Got { text: None, restore: None, how: How::Keys, para: String::new(), source: None, bar: None, more: None, turn: 0, nvim: None };
    let class = class_of(target);
    if terminal::is(target, &class) {
        let now = unsafe { GetClipboardSequenceNumber() };
        if CLIP_SEEN.swap(now, Ordering::Relaxed) == now {
            return none;
        }
        let text = clipboard::paste(None, MOST).filter(|t| !t.trim().is_empty());
        return Got { text, ..none };
    }
    // before the clipboard is looked at: a copy in front of this one changes it
    let Some(copying) = Copying::wait() else { return none };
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
    // one unit more than is taken, to see a text that would come back cut
    let old = has_text.then(|| clipboard::paste(None, MOST + 1)).flatten();
    // what cannot be put back whole is left alone
    if has_text && old.as_ref().is_none_or(|t| t.encode_utf16().count() > MOST) {
        return none;
    }
    let before = unsafe { GetClipboardSequenceNumber() };
    let c = VIRTUAL_KEY(u16::from(b'C'));
    let keys = [key(VK_CONTROL, false), key(c, false), key(c, true), key(VK_CONTROL, true)];
    if unsafe { SendInput(&keys, std::mem::size_of::<INPUT>() as i32) } == 0 {
        return none;
    }
    while unsafe { GetClipboardSequenceNumber() } == before {
        if since.elapsed() > Duration::from_secs(3) {
            if let Some(old) = old {
                // the lock goes with the watch: a second copy must not take ours, still coming, for the user's
                clipboard::watch_late(window, target, before, old, copying);
            }
            return none;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // the app may still be writing the clipboard
    std::thread::sleep(Duration::from_millis(50));
    let text = clipboard::paste(None, MOST).filter(|t| !t.trim().is_empty());
    // with a text to put back, the copy is over only when the window has done that (`done`)
    if old.is_some() {
        std::mem::forget(copying);
    }
    Got { text, restore: old, how: How::Keys, para: String::new(), source: None, bar: None, more: None, turn: 0, nvim: None }
}
