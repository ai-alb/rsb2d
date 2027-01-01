//! The floating bar: a small window over the other apps with pick (click text to read from there), read selection,
//! previous, play / pause, next, stop and close. It never takes the keys from the app being read; dragged by any other spot.

use windows::core::{w, Result, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{TOOLTIPS_CLASSW, TTF_SUBCLASS, TTM_ADDTOOLW, TTM_NEWTOOLRECTW, TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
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
const NAMES: [&str; 7] = ["Pick: click text to read from there (Right Ctrl; right click stops reading)", "Read selection: what you select is read", "Previous", "Play / pause", "Next", "Stop", "Close the bar (Settings brings it back)"];
const SIZE: (f32, f32) = (GRIP + NAMES.len() as f32 * BUTTON + (NAMES.len() - 1) as f32 * BETWEEN + 2.0 * IN, BUTTON + 2.0 * IN);

fn button(i: usize) -> Rect {
    let x = GRIP + IN + i as f32 * (BUTTON + BETWEEN);
    Rect::new(x, IN, x + BUTTON, IN + BUTTON)
}

fn over(x: f32, y: f32) -> Option<usize> {
    (0..NAMES.len()).find(|&i| button(i).contains(x, y))
}

/// The window behind the bar's clicks.
fn main_of(bar: HWND) -> HWND {
    HWND(unsafe { GetWindowLongPtrW(bar, GWLP_USERDATA) } as *mut core::ffi::c_void)
}

/// Makes the hidden bar at the bottom right of the work area, and its tooltips.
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
        let mut area = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&mut area as *mut RECT).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))?;
        let s = scale_of(bar);
        let (width, height) = ((SIZE.0 * s) as i32, (SIZE.1 * s) as i32);
        let margin = (16.0 * s) as i32;
        SetWindowPos(bar, Some(HWND_TOPMOST), area.right - width - margin, area.bottom - height - margin, width, height, SWP_NOACTIVATE)?;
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
            let _ = ShowWindow(bar, SW_SHOWNOACTIVATE);
        }
        let _ = InvalidateRect(Some(bar), None, false);
    }
}

/// Moves the bar just above a click (or the top of a selection) that reads from (`x`, `y`) on the screen, below it when there is no room, inside
/// that screen: the reading goes on downwards, so above covers none of it. Called outside the borrow of the app.
pub fn near(x: i32, y: i32) {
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
        let above = y - clear - height;
        let top = if above >= area.top { above } else { (y + clear).min(area.bottom - height) };
        let _ = SetWindowPos(bar, None, left, top, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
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
            1 => hook::arm_select(!hook::selecting()),
            2 => self.voice.skip(-1),
            3 if self.voice.busy() => self.voice.toggle_pause(),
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
        // off the buttons the bar is its own title bar: it drags
        WM_NCHITTEST => {
            let (x, y) = point_of(lp);
            let mut p = POINT { x, y };
            let _ = unsafe { ScreenToClient(hwnd, &mut p) };
            let at = in_points(hwnd, (p.x, p.y));
            LRESULT(if over(at.0, at.1).is_some() { HTCLIENT } else { HTCAPTION } as isize)
        }
        // no maximising by a double click on the grip
        WM_NCLBUTTONDBLCLK => LRESULT(0),
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = unsafe { TrackMouseEvent(&mut track) };
            let at = in_points(hwnd, point_of(lp));
            hover(hwnd, over(at.0, at.1));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            hover(hwnd, None);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let at = in_points(hwnd, point_of(lp));
            if let Some(i) = over(at.0, at.1) {
                let main = main_of(hwnd);
                with_app(|a| a.press_bar(main, i));
                strip::sync();
                sync();
                let _ = unsafe { InvalidateRect(Some(main), None, false) };
            }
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
