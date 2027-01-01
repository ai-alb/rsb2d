//! The mouse and keys seen system-wide: `Ctrl` + `Alt` + click in another app, the resting pointer of point-to-read,
//! `Right Ctrl` for `Click to read`, and the right click that stops its reading.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetDoubleClickTime, VK_CONTROL, VK_LBUTTON, VK_LCONTROL, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RWIN, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{other, with_app};

/// Posted to the window: a `Ctrl` + `Alt` click at (`wparam`, `lparam`) on the screen.
pub const WM_CLICK_AT: u32 = WM_APP + 3;
/// The timer that watches the pointer while point-to-read is on.
pub const WATCH: usize = 2;
/// Posted to the window: something may have been selected in another app, the button let go at (`wparam`, `lparam`).
pub const WM_SELECTED: u32 = WM_APP + 9;
/// Posted to the window: `Click to read` on / off by its key (`wparam` 0), or stop reading by a right click (1).
pub const WM_PICK: u32 = WM_APP + 11;
/// Tapped alone, it switches `Click to read`.
const PICK_KEY: u16 = VK_RCONTROL.0;
const EVERY_MS: u32 = 250;
/// Looks with the pointer in one place before it is read: 0.75 s.
const REST: u32 = 3;

static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// `Click to read` is on: each click in another app reads from there, until it is switched off.
static ARMED: AtomicBool = AtomicBool::new(false);
/// The press was ours, so its release is too.
static TAKEN: AtomicBool = AtomicBool::new(false);
/// The right press was ours, so its release is too.
static RIGHT_TAKEN: AtomicBool = AtomicBool::new(false);
/// `Read selection` of the floating bar is on: what is selected in another app is read.
static SELECTING: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Where the pointer was at the last look, and for how many looks.
    static SEEN: Cell<(i32, i32, u32)> = const { Cell::new((0, 0, 0)) };
    /// The last press that may select: where, when, and whether it was the second of a double click.
    static PRESS: Cell<(i32, i32, u32, bool)> = const { Cell::new((0, 0, 0, false)) };
    /// That press is still held.
    static DOWN: Cell<bool> = const { Cell::new(false) };
    /// The pick key: whether it is held, and whether nothing else was pressed since it went down.
    static TAP: Cell<(bool, bool)> = const { Cell::new((false, false)) };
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

/// `Click to read` on or off. It and `Read selection` switch each other off.
pub fn arm(on: bool) {
    ARMED.store(on, Ordering::Relaxed);
    if on {
        SELECTING.store(false, Ordering::Relaxed);
    }
}

pub fn arm_select(on: bool) {
    SELECTING.store(on, Ordering::Relaxed);
    if on {
        ARMED.store(false, Ordering::Relaxed);
    }
}

pub fn selecting() -> bool {
    SELECTING.load(Ordering::Relaxed)
}

/// Where the press that selected went down.
pub fn pressed_at() -> POINT {
    let (x, y, ..) = PRESS.get();
    POINT { x, y }
}

/// A press in another app while `Read selection` is on: noted, never taken.
fn note(at: POINT, time: u32) {
    let on = selecting() && !ours(at) && !other::shell(unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) });
    DOWN.set(on);
    if on {
        let (x, y, before, _) = PRESS.get();
        let twice = time.wrapping_sub(before) <= unsafe { GetDoubleClickTime() } && (at.x - x).abs() <= 4 && (at.y - y).abs() <= 4;
        PRESS.set((at.x, at.y, time, twice));
    }
}

/// Its release: a drag or a double click may have selected something.
fn released(at: POINT) {
    let (x, y, _, twice) = PRESS.get();
    if DOWN.replace(false) && (twice || (at.x - x).abs() > 4 || (at.y - y).abs() > 4) {
        let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut core::ffi::c_void);
        // a lost message: the selection is not read, select again
        let _ = unsafe { PostMessageW(Some(window), WM_SELECTED, WPARAM(at.x as usize), LPARAM(at.y as isize)) };
    }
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
        SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), Some(inst.into()), 0)?;
    }
    Ok(())
}

/// A press that asks to be read from: `Ctrl` + `Alt`, or `Click to read` on (the taskbar and the desktop are
/// left alone then: they are the way to the other app).
fn wanted(at: POINT) -> bool {
    let keys = held(i32::from(VK_CONTROL.0)) && held(i32::from(VK_MENU.0));
    (keys || armed()) && !ours(at) && (keys || !other::shell(unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) }))
}

fn post_pick(stop: bool) -> bool {
    let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut core::ffi::c_void);
    unsafe { PostMessageW(Some(window), WM_PICK, WPARAM(usize::from(stop)), LPARAM(0)) }.is_ok()
}

/// Something else was pressed: the pick key is part of a shortcut, not a tap.
fn spoil_tap() {
    TAP.set((TAP.get().0, false));
}

/// Never takes a key. Must be quick, as the mouse hook.
unsafe extern "system" fn keyboard(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for a keyboard hook `lparam` points to this
        let event = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let pick = event.vkCode == u32::from(PICK_KEY);
        match wp.0 as u32 {
            // a held key repeats: only its first press counts
            WM_KEYDOWN | WM_SYSKEYDOWN if pick => {
                if !TAP.get().0 {
                    let alone = [VK_SHIFT, VK_MENU, VK_LCONTROL, VK_LWIN, VK_RWIN, VK_LBUTTON].iter().all(|k| !held(i32::from(k.0)));
                    TAP.set((true, alone));
                }
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => spoil_tap(),
            WM_KEYUP | WM_SYSKEYUP if pick => {
                if TAP.replace((false, false)).1 {
                    post_pick(false);
                }
            }
            _ => {}
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// Must be quick: it holds up the pointer of the whole system.
unsafe extern "system" fn mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for a mouse hook `lparam` points to this
        let event = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) };
        let at = event.pt;
        if matches!(wp.0 as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_MOUSEWHEEL) {
            spoil_tap();
        }
        match wp.0 as u32 {
            // while `Click to read` reads, a right click stops it and opens no menu; `Click to read` stays on
            WM_RBUTTONDOWN if armed() && with_app(|a| a.voice.busy()) == Some(true) && !ours(at) && !other::shell(unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) }) => {
                if post_pick(true) {
                    RIGHT_TAKEN.store(true, Ordering::Relaxed);
                    return LRESULT(1);
                }
            }
            WM_RBUTTONUP if RIGHT_TAKEN.swap(false, Ordering::Relaxed) => return LRESULT(1),
            WM_LBUTTONDOWN if wanted(at) => {
                let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut core::ffi::c_void);
                if unsafe { PostMessageW(Some(window), WM_CLICK_AT, WPARAM(at.x as usize), LPARAM(at.y as isize)) }.is_ok() {
                    TAKEN.store(true, Ordering::Relaxed);
                    DOWN.set(false);
                    // swallowed: a link under it does not open
                    return LRESULT(1);
                }
            }
            WM_LBUTTONUP if TAKEN.swap(false, Ordering::Relaxed) => return LRESULT(1),
            WM_LBUTTONDOWN => note(at, event.time),
            WM_LBUTTONUP => released(at),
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
