//! The mouse and keys seen system-wide: `Ctrl` + `Alt` + click in another app, the resting pointer of point-to-read,
//! the tapped key (`Right Ctrl` until the user chooses another) for `Click to read`, and the right click that stops a reading.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc;

use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetDoubleClickTime, VK_CONTROL, VK_ESCAPE, VK_INSERT, VK_LBUTTON, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_PAUSE, VK_PRIOR, VK_DOWN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SCROLL, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{glide, other, with_app};

/// Posted to the window: a `Ctrl` + `Alt` click at (`wparam`, `lparam`) on the screen.
pub const WM_CLICK_AT: u32 = WM_APP + 3;
/// The timer that watches the pointer while point-to-read is on.
pub const WATCH: usize = 2;
/// Posted to the window: something may have been selected in another app; the button went down at `wparam` and was let
/// go at `lparam`, each a point packed by `pack`.
pub const WM_SELECTED: u32 = WM_APP + 9;
/// Posted to the window: `Click to read` on / off by its key (`wparam` 0), stop reading by a right click (1), or the end of
/// the wait for a new key (2; `lparam`: the key, 0 = kept as it was).
pub const WM_PICK: u32 = WM_APP + 11;
/// Sent to the window by the mouse hook: answered with 1 while something is read or paused.
pub const WM_READING: u32 = WM_APP + 12;
/// A plain click while `Click to read` is on, which the app under it got too.
pub const WM_PLAIN_AT: u32 = WM_APP + 13;
/// The longest the mouse hook waits for that answer: a window that is busy does not hold the pointer, and the click passes.
const ANSWER_MS: u32 = 50;
/// Tapped alone, the pick key switches `Click to read`; this one until the user chooses another.
pub const PICK_DEFAULT: u16 = VK_RCONTROL.0;
const EVERY_MS: u32 = 250;
/// Looks with the pointer in one place before it is read: 0.75 s.
const REST: u32 = 3;

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static PICK: AtomicU32 = AtomicU32::new(PICK_DEFAULT as u32);
/// The next key pressed in our window becomes the pick key.
static WAITING: AtomicBool = AtomicBool::new(false);
/// The last key pressed while waiting cannot be the pick key.
static REFUSED: AtomicBool = AtomicBool::new(false);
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
    /// Where a press that may be a reading click went down; None = it is none.
    static PICKED: Cell<Option<POINT>> = const { Cell::new(None) };
    /// The last press while `Click to read` was on: where and when, to tell a double click.
    static LAST_PRESS: Cell<(i32, i32, u32)> = const { Cell::new((0, 0, 0)) };
    /// The pick key: whether it is held, and whether nothing else was pressed since it went down.
    static TAP: Cell<(bool, bool)> = const { Cell::new((false, false)) };
    /// The `Left Ctrl` that Windows makes up for `AltGr` is held.
    static ALTGR: Cell<bool> = const { Cell::new(false) };
}
/// In the scan code of that made-up `Left Ctrl`, and of no real key.
const MADE_UP: u32 = 0x200;

/// The name of a key that may be the pick key: only keys that write nothing, as every program still gets them.
pub fn key_name(vk: u16) -> Option<String> {
    let named = [(VK_RCONTROL, "Right Ctrl"), (VK_LCONTROL, "Left Ctrl"), (VK_RSHIFT, "Right Shift"), (VK_LSHIFT, "Left Shift"), (VK_RMENU, "Right Alt"), (VK_PAUSE, "Pause"), (VK_SCROLL, "Scroll Lock"), (VK_INSERT, "Insert")];
    match vk {
        // F1 to F24
        0x70..=0x87 => Some(format!("F{}", vk - 0x6F)),
        _ => named.iter().find(|(key, _)| key.0 == vk).map(|(_, name)| (*name).to_owned()),
    }
}

pub fn set_pick(vk: u16) {
    PICK.store(u32::from(vk), Ordering::Relaxed);
}

/// Starts or gives up the wait for a new pick key.
pub fn wait(on: bool) {
    WAITING.store(on, Ordering::Relaxed);
    REFUSED.store(false, Ordering::Relaxed);
}

pub fn waiting() -> bool {
    WAITING.load(Ordering::Relaxed)
}

pub fn refused() -> bool {
    REFUSED.load(Ordering::Relaxed)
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

/// A screen point in one message value (the window app is built for x64 only).
fn pack(x: i32, y: i32) -> usize {
    ((u64::from(x as u32) << 32) | u64::from(y as u32)) as usize
}

pub fn point(packed: usize) -> POINT {
    let value = packed as u64;
    POINT { x: (value >> 32) as u32 as i32, y: value as u32 as i32 }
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
        let _ = unsafe { PostMessageW(Some(window), WM_SELECTED, WPARAM(pack(x, y)), LPARAM(pack(at.x, at.y) as isize)) };
    }
}

pub fn armed() -> bool {
    ARMED.load(Ordering::Relaxed)
}

/// Puts the mouse and key hooks on a thread of their own: they hold up the pointer and keys of the whole system, so work
/// on the window's thread must not hold them up (Windows also drops a hook that is slow to answer). False = not both set.
pub fn install(window: HWND) -> bool {
    WINDOW.store(window.0 as isize, Ordering::Relaxed);
    let (told, heard) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("hooks".to_owned()).spawn(move || {
        let set = || -> Result<()> {
            // SAFETY: the callbacks live as long as the program
            unsafe {
                let inst = GetModuleHandleW(None)?;
                SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), Some(inst.into()), 0)?;
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), Some(inst.into()), 0)?;
            }
            Ok(())
        };
        let _ = told.send(set().is_ok());
        // the hooks are called while this thread waits here; one that was set works even when the other was not
        let mut m = MSG::default();
        while unsafe { GetMessageW(&mut m, None, 0, 0) }.0 > 0 {}
    });
    spawned.is_ok() && heard.recv().unwrap_or(false)
}

/// Asks the window, on its thread, whether something is read or paused. No answer in time = no.
fn reading() -> bool {
    let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut core::ffi::c_void);
    let mut answer = 0usize;
    // SAFETY: the message carries no pointers; `answer` lives through the call
    let sent = unsafe { SendMessageTimeoutW(window, WM_READING, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, ANSWER_MS, Some(&mut answer)) };
    sent.0 != 0 && answer == 1
}

/// A press while `Click to read` is on: noted, never taken, so the app can still select, type and follow. The second of
/// a double click stops what the first one began: it selects. The taskbar and the desktop are left alone.
fn pick_down(at: POINT, time: u32) {
    PICKED.set(None);
    if !armed() || ours(at) || other::shell(unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) }) {
        return;
    }
    let (x, y, before) = LAST_PRESS.replace((at.x, at.y, time));
    let twice = time.wrapping_sub(before) <= unsafe { GetDoubleClickTime() } && (at.x - x).abs() <= 4 && (at.y - y).abs() <= 4;
    if twice {
        // a lost message: the reading goes on
        post_pick(1, 0);
    } else if ![VK_CONTROL, VK_MENU, VK_SHIFT].iter().any(|k| held(i32::from(k.0))) {
        // with one of these held the click means something else to the app
        PICKED.set(Some(at));
        crate::press::look(at);
    }
}

/// Its release: where it went down, if it did not become a drag (which selects).
fn pick_up(at: POINT) {
    let Some(from) = PICKED.take() else { return };
    if (at.x - from.x).abs() <= 4 && (at.y - from.y).abs() <= 4 {
        let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut core::ffi::c_void);
        // a lost message: click again
        let _ = unsafe { PostMessageW(Some(window), WM_PLAIN_AT, WPARAM(from.x as usize), LPARAM(from.y as isize)) };
    }
}

/// A press that is taken to be read from: `Ctrl` + `Alt`.
fn wanted(at: POINT) -> bool {
    // a window that no longer answers would swallow every click and do nothing with it
    // SAFETY: only asks about our window; never waits for it
    if unsafe { IsHungAppWindow(HWND(WINDOW.load(Ordering::Relaxed) as *mut core::ffi::c_void)) }.as_bool() {
        return false;
    }
    let keys = held(i32::from(VK_CONTROL.0)) && held(i32::from(VK_MENU.0));
    keys && !ours(at)
}

fn post_pick(what: usize, key: u32) -> bool {
    let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut core::ffi::c_void);
    unsafe { PostMessageW(Some(window), WM_PICK, WPARAM(what), LPARAM(key as isize)) }.is_ok()
}

/// A key pressed while a new pick key is waited for; false when the wait is over because another program has the keys.
fn choose(vk: u32) -> bool {
    let mut process = 0u32;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut process)) };
    if process != std::process::id() {
        wait(false);
        post_pick(2, 0);
        return false;
    }
    if vk == u32::from(VK_ESCAPE.0) {
        wait(false);
        post_pick(2, 0);
    } else if u16::try_from(vk).ok().and_then(key_name).is_some() {
        wait(false);
        PICK.store(vk, Ordering::Relaxed);
        // it is held now: its release is not a tap
        TAP.set((true, false));
        post_pick(2, vk);
    } else {
        REFUSED.store(true, Ordering::Relaxed);
        post_pick(2, 0);
    }
    true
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
        // `AltGr` (`Right Alt` on many layouts) comes with a `Left Ctrl` nobody pressed: it is no key of the user's
        if event.vkCode == u32::from(VK_LCONTROL.0) && event.scanCode & MADE_UP != 0 {
            ALTGR.set(matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN));
            return unsafe { CallNextHookEx(None, code, wp, lp) };
        }
        let key = PICK.load(Ordering::Relaxed);
        let pick = event.vkCode == key;
        // the arrows, `Page Up` / `Down`, `Home`, `End`: they scroll too
        if matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) && (u32::from(VK_PRIOR.0)..=u32::from(VK_DOWN.0)).contains(&event.vkCode) {
            glide::user_scrolled();
        }
        match wp.0 as u32 {
            WM_KEYDOWN | WM_SYSKEYDOWN if waiting() && choose(event.vkCode) => {}
            // a held key repeats: only its first press counts
            WM_KEYDOWN | WM_SYSKEYDOWN if pick => {
                if !TAP.get().0 {
                    let others = [VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU, VK_LWIN, VK_RWIN, VK_LBUTTON];
                    let alone = others.iter().all(|k| u32::from(k.0) == key || (*k == VK_LCONTROL && ALTGR.get()) || !held(i32::from(k.0)));
                    TAP.set((true, alone));
                }
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => spoil_tap(),
            WM_KEYUP | WM_SYSKEYUP if pick => {
                if TAP.replace((false, false)).1 {
                    post_pick(0, 0);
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
        // the user's own scroll: the reading is not followed for a moment
        if wp.0 as u32 == WM_MOUSEWHEEL && !ours(at) {
            glide::user_scrolled();
        }
        match wp.0 as u32 {
            // while something is read, a right click stops it and opens no menu, `Click to read` on or off
            WM_RBUTTONDOWN if !ours(at) && !other::shell(unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) }) && reading() => {
                if post_pick(1, 0) {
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
            WM_LBUTTONDOWN => {
                note(at, event.time);
                pick_down(at, event.time);
            }
            WM_LBUTTONUP => {
                released(at);
                pick_up(at);
            }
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
