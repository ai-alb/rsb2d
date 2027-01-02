//! The floating bar: a small window over the other apps with pick (click text to read from there), read selection,
//! previous, play / pause, next, stop and close. It never takes the keys from the app being read. Held and moved
//! from any spot, buttons too, it is dragged.

use std::cell::Cell;

use windows::core::{w, Result, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{TOOLTIPS_CLASSW, TTF_SUBCLASS, TTM_ADDTOOLW, TTM_NEWTOOLRECTW, TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::draw::Rect;
use crate::{client_px, hook, icons, in_points, panel, point_of, scale_of, strip, with_app, App};

const CLASS: PCWSTR = w!("rsb2d-bar");
/// In points: the grip at the left, a button, the room round the buttons and between them.
const GRIP: f32 = 16.0;
const BUTTON: f32 = 32.0;
const IN: f32 = 6.0;
const BETWEEN: f32 = 2.0;
const ICON: f32 = 18.0;
/// From a click that reads to the bar: clear of the clicked line.
const CLEAR: f32 = 24.0;
/// Between our window and the bar by it.
const GAP: f32 = 4.0;
const NAMES: [&str; 7] = ["Pick: click text to read from there (its key is in Settings; right click stops reading)", "Read selection: what you select is read", "Previous", "Play / pause", "Next", "Stop", "Close the bar (Settings brings it back)"];
const SIZE: (f32, f32) = (GRIP + NAMES.len() as f32 * BUTTON + (NAMES.len() - 1) as f32 * BETWEEN + 2.0 * IN, BUTTON + 2.0 * IN);

fn button(i: usize) -> Rect {
    let x = GRIP + IN + i as f32 * (BUTTON + BETWEEN);
    Rect::new(x, IN, x + BUTTON, IN + BUTTON)
}

fn over(x: f32, y: f32) -> Option<usize> {
    (0..NAMES.len()).find(|&i| button(i).contains(x, y))
}

/// A held button on the bar: where the pointer and the bar were, and whether it has moved far enough to be a drag.
#[derive(Clone, Copy)]
struct Drag {
    pointer: (i32, i32),
    bar: (i32, i32),
    moved: bool,
}
/// Less than this many pixels is a click by a hand that trembles.
const SLACK: i32 = 4;

thread_local!(static DRAG: Cell<Option<Drag>> = const { Cell::new(None) });

fn hold(bar: HWND) {
    let (mut at, mut r) = (POINT::default(), RECT::default());
    unsafe {
        if GetCursorPos(&mut at).is_err() || GetWindowRect(bar, &mut r).is_err() {
            return;
        }
        SetCapture(bar);
    }
    DRAG.set(Some(Drag { pointer: (at.x, at.y), bar: (r.left, r.top), moved: false }));
}

/// Moves a held bar with the pointer.
fn drag(bar: HWND) {
    let Some(mut held) = DRAG.get() else { return };
    let mut at = POINT::default();
    if unsafe { GetCursorPos(&mut at) }.is_err() {
        return;
    }
    let (x, y) = (at.x - held.pointer.0, at.y - held.pointer.1);
    held.moved |= x.abs() > SLACK || y.abs() > SLACK;
    DRAG.set(Some(held));
    if held.moved {
        // a failed move: the next one tries again
        let _ = unsafe { SetWindowPos(bar, None, held.bar.0 + x, held.bar.1 + y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
    }
}

/// The window behind the bar's clicks.
fn main_of(bar: HWND) -> HWND {
    HWND(unsafe { GetWindowLongPtrW(bar, GWLP_USERDATA) } as *mut core::ffi::c_void)
}

/// Makes the hidden bar and its tooltips.
pub fn create(main: HWND) -> Result<HWND> {
    unsafe {
        let inst = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc), hInstance: inst.into(), hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: CLASS, ..Default::default() };
        RegisterClassExW(&wc);
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let bar = CreateWindowExW(style, CLASS, w!("rsb2d bar"), WS_POPUP, 0, 0, 0, 0, None, None, Some(inst.into()), None)?;
        SetWindowLongPtrW(bar, GWLP_USERDATA, main.0 as isize);
        let round = DWMWCP_ROUND;
        // an older Windows keeps square corners
        let _ = DwmSetWindowAttribute(bar, DWMWA_WINDOW_CORNER_PREFERENCE, std::ptr::from_ref(&round).cast(), std::mem::size_of_val(&round) as u32);
        let s = scale_of(bar);
        SetWindowPos(bar, Some(HWND_TOPMOST), 0, 0, (SIZE.0 * s) as i32, (SIZE.1 * s) as i32, SWP_NOMOVE | SWP_NOACTIVATE)?;
        tips(bar, true);
        Ok(bar)
    }
}

/// Makes the tooltips of the buttons (`new`), or moves them after a change of scale.
fn tips(bar: HWND, new: bool) {
    thread_local!(static TIPS: std::cell::Cell<isize> = const { std::cell::Cell::new(0) });
    unsafe {
        if new {
            let style = WINDOW_STYLE(WS_POPUP.0 | TTS_ALWAYSTIP | TTS_NOPREFIX);
            // without them the bar still works
            let Ok(tip) = CreateWindowExW(WS_EX_TOPMOST, TOOLTIPS_CLASSW, PCWSTR::null(), style, 0, 0, 0, 0, Some(bar), None, None, None) else { return };
            TIPS.set(tip.0 as isize);
        }
        let tip = HWND(TIPS.get() as *mut core::ffi::c_void);
        let s = scale_of(bar);
        for (i, name) in NAMES.iter().enumerate() {
            let mut words: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            let r = button(i);
            let info = TTTOOLINFOW {
                // the size the common controls without a manifest know
                cbSize: (std::mem::size_of::<TTTOOLINFOW>() - std::mem::size_of::<*mut core::ffi::c_void>()) as u32,
                uFlags: TTF_SUBCLASS,
                hwnd: bar,
                uId: i + 1,
                rect: RECT { left: (r.left * s) as i32, top: (r.top * s) as i32, right: (r.right * s) as i32, bottom: (r.bottom * s) as i32 },
                // copied by the control
                lpszText: PWSTR(words.as_mut_ptr()),
                ..Default::default()
            };
            let message = if new { TTM_ADDTOOLW } else { TTM_NEWTOOLRECTW };
            SendMessageW(tip, message, Some(WPARAM(0)), Some(LPARAM(std::ptr::from_ref(&info) as isize)));
        }
    }
}

/// The bar as the setting and the reading have it. Called outside the borrow of the app.
pub fn sync() {
    let Some(Some((bar, on))) = with_app(|a| a.bar.map(|b| (b, a.settings.float_bar))) else { return };
    unsafe {
        if !on {
            let _ = ShowWindow(bar, SW_HIDE);
            return;
        }
        if !IsWindowVisible(bar).as_bool() {
            beside(bar, main_of(bar));
            let _ = ShowWindow(bar, SW_SHOWNOACTIVATE);
        }
        let _ = InvalidateRect(Some(bar), None, false);
    }
}

/// A plain click read text: a bar that was closed comes back. Called outside the borrow of the app.
pub fn open() {
    with_app(|a| {
        if !a.settings.float_bar {
            a.settings.float_bar = true;
            a.settings.save();
        }
    });
    sync();
}

/// Puts the bar by our window as it comes up: above it, below when there is no room, else at the top of the screen.
fn beside(bar: HWND, main: HWND) {
    unsafe {
        let mut r = RECT::default();
        if GetWindowRect(main, &mut r).is_err() {
            return;
        }
        let x = (r.left + r.right) / 2;
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromPoint(POINT { x, y: r.top }, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            return;
        }
        // onto that screen first: the bar takes its scale there
        let _ = SetWindowPos(bar, None, x, r.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        let s = scale_of(bar);
        let (width, height, gap) = ((SIZE.0 * s) as i32, (SIZE.1 * s) as i32, (GAP * s) as i32);
        let area = info.rcWork;
        let left = (x - width / 2).min(area.right - width).max(area.left);
        let (above, below) = (r.top - gap - height, r.bottom + gap);
        let top = if above >= area.top {
            above
        } else if below + height <= area.bottom {
            below
        } else {
            area.top
        };
        let _ = SetWindowPos(bar, None, left, top, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Moves the bar just above a click (or the top of a selection) that reads from (`x`, `y`) on the screen, below it when there is no room, inside
/// that screen: the reading goes on downwards, so above covers none of it. Called outside the borrow of the app.
pub fn near(x: i32, y: i32) {
    at(x, y, false);
}

/// Moves the bar just below the pointer, above it when there is no room: it was turned on by a click there.
pub fn under_pointer() {
    let mut p = POINT::default();
    // no pointer to be had: the bar stays where it came up
    if unsafe { GetCursorPos(&mut p) }.is_ok() {
        at(p.x, p.y, true);
    }
}

/// The bar centred on `x`, `CLEAR` above or below `y`: the side asked for when it has room, inside that screen.
fn at(x: i32, y: i32, below: bool) {
    let Some(Some(bar)) = with_app(|a| a.bar.filter(|_| a.settings.float_bar)) else { return };
    unsafe {
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            return;
        }
        // onto that screen first: the bar takes its scale there
        let _ = SetWindowPos(bar, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        let s = scale_of(bar);
        let (width, height, clear) = ((SIZE.0 * s) as i32, (SIZE.1 * s) as i32, (CLEAR * s) as i32);
        let area = info.rcWork;
        let left = (x - width / 2).min(area.right - width).max(area.left);
        let (above, under) = (y - clear - height, y + clear);
        let top = match below {
            true if under + height <= area.bottom => under,
            true => above.max(area.top),
            false if above >= area.top => above,
            false => under.min(area.bottom - height),
        };
        let _ = SetWindowPos(bar, None, left, top, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Pulls the bar back into the work area of the nearest screen: the one it was on may be gone.
fn keep_inside(bar: HWND) {
    unsafe {
        let mut r = RECT::default();
        if GetWindowRect(bar, &mut r).is_err() {
            return;
        }
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let middle = POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 };
        if !GetMonitorInfoW(MonitorFromPoint(middle, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            return;
        }
        let area = info.rcWork;
        let left = r.left.min(area.right - (r.right - r.left)).max(area.left);
        let top = r.top.min(area.bottom - (r.bottom - r.top)).max(area.top);
        let _ = SetWindowPos(bar, None, left, top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

impl App {
    fn paint_bar(&mut self, hwnd: HWND) {
        let (size, s) = (client_px(hwnd), scale_of(hwnd));
        if !self.bar_gfx.begin(hwnd, size, s, panel::BOX) {
            return;
        }
        let g = &mut self.bar_gfx;
        // the grip: two rows of dots
        for i in 0..3 {
            for x in [7.0, 12.0] {
                g.circle(x, SIZE.1 / 2.0 + (i as f32 - 1.0) * 5.0, 1.5, panel::MUTED);
            }
        }
        let playing = self.voice.busy() && !self.voice.paused();
        let shown = [icons::POINTER, icons::TEXT_SCAN_2, icons::PLAYER_SKIP_BACK, if playing { icons::PLAYER_PAUSE } else { icons::PLAYER_PLAY }, icons::PLAYER_SKIP_FORWARD, icons::PLAYER_STOP, icons::X];
        for (i, icon) in shown.into_iter().enumerate() {
            let r = button(i);
            let chosen = (i == 0 && hook::armed()) || (i == 1 && hook::selecting());
            if chosen {
                g.round_rect(r, panel::RADIUS, panel::ACCENT);
            } else if self.bar_hover == Some(i) {
                g.round_rect(r, panel::RADIUS, panel::EDGE);
            }
            g.icon(icon, r, ICON, if chosen { panel::ON_ACCENT } else { panel::FG });
        }
        // a lost device is made again at the next change
        let _ = g.end();
    }

    fn press_bar(&mut self, main: HWND, i: usize) {
        match i {
            0 => hook::arm(!hook::armed()),
            1 => {
                let on = !hook::selecting();
                hook::arm_select(on);
                if !on {
                    // a selection still on its way is not read
                    crate::other::newer();
                }
            }
            2 => self.voice.skip(-1),
            3 if self.voice.busy() => self.toggle_pause(),
            3 => self.play(main),
            4 => self.voice.skip(1),
            5 => self.stop_reading(),
            _ => {
                // picking must not stay on with its button gone
                hook::arm(false);
                hook::arm_select(false);
                self.settings.float_bar = false;
                self.settings.save();
            }
        }
    }
}

fn hover(hwnd: HWND, now: Option<usize>) {
    if with_app(|a| std::mem::replace(&mut a.bar_hover, now) != now) == Some(true) {
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe { BeginPaint(hwnd, &mut ps) };
            with_app(|a| a.paint_bar(hwnd));
            let _ = unsafe { EndPaint(hwnd, &ps) };
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN => {
            hold(hwnd);
            LRESULT(0)
        }
        // the hold was taken away
        WM_CAPTURECHANGED => {
            DRAG.set(None);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = unsafe { TrackMouseEvent(&mut track) };
            let at = in_points(hwnd, point_of(lp));
            hover(hwnd, over(at.0, at.1));
            drag(hwnd);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            hover(hwnd, None);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            // taken before the release, which clears it
            let dragged = DRAG.take().is_some_and(|d| d.moved);
            let _ = unsafe { ReleaseCapture() };
            let at = in_points(hwnd, point_of(lp));
            if let Some(i) = over(at.0, at.1).filter(|_| !dragged) {
                let main = main_of(hwnd);
                with_app(|a| a.press_bar(main, i));
                strip::sync();
                sync();
                let _ = unsafe { InvalidateRect(Some(main), None, false) };
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            keep_inside(hwnd);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let r = unsafe { &*(lp.0 as *const RECT) };
            let _ = unsafe { SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE) };
            tips(hwnd, false);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
