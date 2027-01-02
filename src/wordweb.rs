//! WordWeb draws each definition and example as a small Delphi box of its own, which UI Automation knows nothing
//! about (and a selection cannot cross from one to the next). The boxes hand over their text when asked, so a click
//! on one, or beside one, reads from there to the last.

use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, GetParent, GetWindowRect, IsWindowVisible, SendMessageTimeoutW, WindowFromPoint, SMTO_ABORTIFHUNG, WM_GETTEXT,
};

use crate::editor::tidy;
use crate::nvim;

/// A definition or example line.
const LINE: &str = "TDefEdit";
/// The list that holds them; its headings are painted on it, so no text of theirs is to be had.
const LIST: &str = "TScrollBox";
/// The box of text at the bottom.
const NOTE: &str = "TNoScaleMemo";
/// The most of one box, in UTF-16 units.
const MOST: usize = 8192;

fn class(window: HWND) -> String {
    let mut class = [0u16; 64];
    let n = unsafe { GetClassNameW(window, &mut class) }.max(0) as usize;
    String::from_utf16_lossy(&class[..n])
}

/// The text of a box; a hung program gives none.
fn text(window: HWND) -> String {
    let mut buffer = vec![0u16; MOST];
    let mut n = 0usize;
    // SAFETY: Windows carries this message's buffer across to the other program; it is ours for the whole call
    unsafe { SendMessageTimeoutW(window, WM_GETTEXT, WPARAM(MOST), LPARAM(buffer.as_mut_ptr() as isize), SMTO_ABORTIFHUNG, 500, Some(&mut n)) };
    String::from_utf16_lossy(&buffer[..n.min(MOST - 1)])
}

unsafe extern "system" fn child(window: HWND, list: LPARAM) -> BOOL {
    // SAFETY: `list` is the vector of `lines`, which waits for the walk to end
    unsafe { &mut *(list.0 as *mut Vec<HWND>) }.push(window);
    true.into()
}

/// Where a window is on the screen.
fn rect(window: HWND) -> Option<RECT> {
    let mut at = RECT::default();
    unsafe { GetWindowRect(window, &mut at) }.ok().map(|()| at)
}

/// The text of the lines of `list` that end below the screen height `from`.
fn lines(list: HWND, from: i32) -> String {
    let mut all: Vec<HWND> = Vec::new();
    // the answer says nothing
    let _ = unsafe { EnumChildWindows(Some(list), Some(child), LPARAM(&mut all as *mut Vec<HWND> as isize)) };
    // the boxes come in no useful order: by height on screen, those scrolled out of sight too
    let mut below: Vec<(i32, HWND)> = all
        .into_iter()
        .filter(|&w| class(w) == LINE && unsafe { IsWindowVisible(w) }.as_bool() && unsafe { GetParent(w) }.is_ok_and(|p| p == list))
        .filter_map(|w| rect(w).filter(|r| r.bottom > from).map(|r| (r.top, w)))
        .collect();
    below.sort_by_key(|&(y, _)| y);
    below.into_iter().map(|(_, w)| text(w)).collect::<Vec<_>>().join("\n")
}

/// For a click at `at` on WordWeb's text: what is to be read. None: something else is there.
pub fn at(at: POINT) -> Option<String> {
    let window = unsafe { WindowFromPoint(at) };
    let found = match class(window).as_str() {
        LINE => lines(unsafe { GetParent(window) }.ok()?, rect(window)?.top),
        LIST => lines(window, at.y),
        NOTE => text(window),
        _ => return None,
    };
    Some(tidy(&found)).filter(|t| !t.trim().is_empty())
}

/// Apps that are asked for their words in their own way: what to read at `at`, and nvim's place to follow.
pub fn own(at: POINT) -> Option<(String, Option<nvim::Place>)> {
    self::at(at).map(|text| (text, None)).or_else(|| nvim::at(at).map(|(text, place)| (text, Some(place))))
}
