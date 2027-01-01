//! The mouse seen system-wide: `Ctrl` + `Alt` + click in another app, and the resting pointer of point-to-read.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_LBUTTON, VK_MENU};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{other, with_app};

/// Posted to the window: a `Ctrl` + `Alt` click at (`wparam`, `lparam`) on the screen.
pub const WM_CLICK_AT: u32 = WM_APP + 3;
/// The timer that watches the pointer while point-to-read is on.
pub const WATCH: usize = 2;
const EVERY_MS: u32 = 250;
/// Looks with the pointer in one place before it is read: 0.75 s.
const REST: u32 = 3;

static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// `Click to read` waits: the next click in another app reads from there.
static ARMED: AtomicBool = AtomicBool::new(false);
/// The press was ours, so its release is too.
static TAKEN: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Where the pointer was at the last look, and for how many looks.
    static SEEN: Cell<(i32, i32, u32)> = const { Cell::new((0, 0, 0)) };
}

fn held(key: i32) -> bool {
    unsafe { GetAsyncKeyState(key) < 0 }
}

/// A point over our own windows is left alone.
fn ours(at: POINT) -> bool {
    let mut process = 0u32;
    unsafe { GetWindowThreadProcessId(WindowFromPoint(at), Some(&mut process)) };
    process == std::process::id()
}

pub fn arm(on: bool) {
    ARMED.store(on, Ordering::Relaxed);
}

pub fn armed() -> bool {
    ARMED.load(Ordering::Relaxed)
}

/// The hook runs on the thread that installs it, through its message loop.
pub fn install(window: HWND) -> Result<()> {
    WINDOW.store(window.0 as isize, Ordering::Relaxed);
    unsafe {
        let inst = GetModuleHandleW(None)?;
        SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), Some(inst.into()), 0)?;
    }
    Ok(())
}

/// A press that asks to be read from: `Ctrl` + `Alt`, or `Click to read` waiting (the taskbar and the desktop are
/// left alone then: they are the way to the other app).
fn wanted(at: POINT) -> bool {
    let keys = held(i32::from(VK_CONTROL.0)) && held(i32::from(VK_MENU.0));
    (keys || armed()) && !ours(at) && (keys || !other::shell(unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) }))
}

/// Must be quick: it holds up the pointer of the whole system.
unsafe extern "system" fn mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for a mouse hook `lparam` points to this
        let at = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) }.pt;
        match wp.0 as u32 {
            WM_LBUTTONDOWN if wanted(at) => {
                let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut core::ffi::c_void);
                if unsafe { PostMessageW(Some(window), WM_CLICK_AT, WPARAM(at.x as usize), LPARAM(at.y as isize)) }.is_ok() {
                    TAKEN.store(true, Ordering::Relaxed);
                    arm(false);
                    // swallowed: a link under it does not open
                    return LRESULT(1);
                }
            }
            WM_LBUTTONUP if TAKEN.swap(false, Ordering::Relaxed) => return LRESULT(1),
            _ => {}
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// `Ctrl` + `Alt` + `H`: point-to-read on or off; the title says which.
pub fn toggle_hover(window: HWND) {
    let Some(on) = with_app(|a| {
        a.hover = !a.hover;
        a.last_para.clear();
        a.hover
    }) else {
        return;
    };
    unsafe {
        if on {
            SetTimer(Some(window), WATCH, EVERY_MS, None);
        } else {
            let _ = KillTimer(Some(window), WATCH);
        }
        let _ = SetWindowTextW(window, if on { w!("rsb2d - point to read (Ctrl+Alt+H stops)") } else { w!("rsb2d") });
    }
}

/// One look: a pointer that has just come to rest is read, once.
pub fn watch(window: HWND) {
    let mut at = POINT::default();
    if unsafe { GetCursorPos(&mut at) }.is_err() {
        return;
    }
    let (x, y, looks) = SEEN.get();
    // a hand that trembles by a few pixels rests
    let still = (at.x - x).abs() <= 4 && (at.y - y).abs() <= 4;
    let looks = if still { looks.saturating_add(1) } else { 0 };
    SEEN.set(if still { (x, y, looks) } else { (at.x, at.y, 0) });
    // not while dragging
    if looks == REST && !held(i32::from(VK_LBUTTON.0)) && !ours(at) {
        other::fetch_at(window, at.x, at.y, other::How::Hover);
    }
}
