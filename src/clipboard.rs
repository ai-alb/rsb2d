//! Text to and from the clipboard (`rsp2d` `info.rs`).

use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardOwner, GetClipboardSequenceNumber, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_INSERT, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, PostMessageW, WM_APP};

const CF_UNICODETEXT: u32 = 13;
/// Posted to the window with a boxed `String` in `lparam`: the text to put back on the clipboard.
pub const WM_PUTBACK: u32 = WM_APP + 20;

/// `target` was sent `Ctrl` + `C` and has not copied yet (the clipboard number is still `before`). Watches ten more
/// seconds on its own thread: when `target` writes then, `old` goes back. The user's own copy (`Ctrl` with `C`, `X` or
/// `Insert`, or a mouse button) ends the watch. `hold` is dropped when the watch ends with nothing to put back; else the
/// receiver of `WM_PUTBACK` lets go of what it stands for.
pub fn watch_late(window: isize, target: HWND, before: u32, old: String, hold: impl Send + 'static) {
    let target = target.0 as isize;
    std::thread::spawn(move || {
        let process = |window: HWND| {
            let mut id = 0u32;
            unsafe { GetWindowThreadProcessId(window, Some(&mut id)) };
            id
        };
        for _ in 0..1000 {
            std::thread::sleep(Duration::from_millis(10));
            // SAFETY: asks only whether the keys are down
            let down = |k: u16| unsafe { GetAsyncKeyState(i32::from(k)) } < 0;
            // `Ctrl` alone is not a copy: our own hotkey has it
            let copies = down(VK_CONTROL.0) && [u16::from(b'C'), u16::from(b'X'), VK_INSERT.0].into_iter().any(down);
            if copies || down(VK_LBUTTON.0) || down(VK_RBUTTON.0) {
                return;
            }
            if unsafe { GetClipboardSequenceNumber() } == before {
                continue;
            }
            // the app may still be writing
            std::thread::sleep(Duration::from_millis(50));
            let of_target = unsafe { GetClipboardOwner() }.is_ok_and(|owner| process(owner) == process(HWND(target as *mut core::ffi::c_void)));
            if of_target {
                let raw = Box::into_raw(Box::new(old));
                if unsafe { PostMessageW(Some(HWND(window as *mut core::ffi::c_void)), WM_PUTBACK, WPARAM(0), LPARAM(raw as isize)) }.is_err() {
                    // SAFETY: not delivered, so still ours
                    drop(unsafe { Box::from_raw(raw) });
                } else {
                    std::mem::forget(hold);
                }
            }
            return;
        }
    });
}

/// Opens the clipboard; another program can hold it for a moment, so it is tried for up to a tenth of a second.
fn open(owner: Option<HWND>) -> bool {
    for _ in 0..10 {
        if unsafe { OpenClipboard(owner) }.is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// Puts `text` on the clipboard with Windows line ends.
pub fn copy(hwnd: HWND, text: &str) -> bool {
    put(hwnd, &text.replace('\n', "\r\n"))
}

/// Puts `text` on the clipboard as it is.
pub fn put(hwnd: HWND, text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the block is as large as `wide`; the clipboard owns it once `SetClipboardData` succeeds, else it is freed
    unsafe {
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) else { return false };
        let to = GlobalLock(mem);
        if to.is_null() {
            let _ = GlobalFree(Some(mem));
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), to.cast::<u16>(), wide.len());
        // "no more locks" comes back as an error
        let _ = GlobalUnlock(mem);
        if !open(Some(hwnd)) {
            let _ = GlobalFree(Some(mem));
            return false;
        }
        let ok = EmptyClipboard().is_ok() && SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))).is_ok();
        let _ = CloseClipboard();
        if !ok {
            let _ = GlobalFree(Some(mem));
        }
        ok
    }
}

/// The text on the clipboard, at most `max` UTF-16 units.
pub fn paste(hwnd: Option<HWND>, max: usize) -> Option<String> {
    // SAFETY: the block stays the clipboard's; it is read, within its size, only while the clipboard is open and locked
    unsafe {
        if !open(hwnd) {
            return None;
        }
        let mut out = None;
        if let Ok(data) = GetClipboardData(CF_UNICODETEXT) {
            let mem = HGLOBAL(data.0);
            let from = GlobalLock(mem);
            if !from.is_null() {
                // a huge clipboard is cut
                let all = std::slice::from_raw_parts(from.cast::<u16>(), (GlobalSize(mem) / 2).min(max));
                let len = all.iter().position(|&u| u == 0).unwrap_or(all.len());
                out = Some(String::from_utf16_lossy(&all[..len]));
                let _ = GlobalUnlock(mem);
            }
        }
        let _ = CloseClipboard();
        out
    }
}
