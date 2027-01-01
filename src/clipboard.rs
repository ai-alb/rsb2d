//! Text to and from the clipboard (`rsp2d` `info.rs`).

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};

const CF_UNICODETEXT: u32 = 13;

pub fn copy(hwnd: HWND, text: &str) -> bool {
    let wide: Vec<u16> = text.replace('\n', "\r\n").encode_utf16().chain(Some(0)).collect();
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
        if OpenClipboard(Some(hwnd)).is_err() {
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
        OpenClipboard(hwnd).ok()?;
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
