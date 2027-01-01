//! rsb2d: read aloud app. A text box, and beside it the settings of the voice and the buttons of the reading.
#![windows_subsystem = "windows"]

mod abbr;
mod boxinput;
mod breaks;
mod chunks;
mod clauses;
mod clipboard;
mod db;
mod draw;
mod editor;
mod g2p;
mod gpu;
mod lexicon;
mod names;
mod numbers;
mod onnxpatch;
mod panel;
mod phonemize;
// copied whole: the pronunciation panel, not there yet, uses the rest
#[allow(dead_code)]
mod pron;
mod settings;
mod sound;
mod stress;
mod tagger;
mod textbox;
mod tokens;
// copied whole: parts of `rsb` not there yet use the rest
#[allow(dead_code)]
mod voice;
mod words;
mod years;

use std::cell::RefCell;
use std::num::NonZeroIsize;

use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, ScreenToClient, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_MENU};
use windows::Win32::UI::WindowsAndMessaging::*;

use draw::{Gfx, Rect};
use panel::{Hit, Panel, Row};
use settings::Settings;
use textbox::TextBox;
use voice::{Voice, WM_VOICE};

/// Client size at the start and at the least, in points. Anything that does not fit is scrolled to.
const START: (f32, f32) = (1040.0, 780.0);
const LEAST: (f32, f32) = (700.0, 360.0);
/// The timer of the caret blink.
const BLINK: usize = 1;

struct App {
    gfx: Gfx,
    panel: Panel,
    settings: Settings,
    voice: Voice,
    text: TextBox,
    /// Where each paragraph of the text being read starts, in bytes.
    lines: Vec<usize>,
    /// The sentence being read, in bytes of the text.
    read_at: Option<(usize, usize)>,
    /// What the left button went down on.
    pressed: Option<Hit>,
}

/// Work that sends messages back into `wndproc`: done outside the borrow of the app.
enum Action {
    None,
    ChooseFolder(std::path::PathBuf),
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app; None while the app is not there yet or already borrowed.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

struct Owner(isize);

impl HasWindowHandle for Owner {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        let hwnd = NonZeroIsize::new(self.0).ok_or(HandleError::Unavailable)?;
        // SAFETY: the window lives as long as the program shows the dialog
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))) })
    }
}

impl HasDisplayHandle for Owner {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

/// Pixels per point.
fn scale_of(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

fn client_px(hwnd: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut r) };
    ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32)
}

/// Window size in pixels for a client size in points.
fn outer_size(hwnd: HWND, points: (f32, f32)) -> (i32, i32) {
    let s = scale_of(hwnd);
    let mut r = RECT { left: 0, top: 0, right: (points.0 * s) as i32, bottom: (points.1 * s) as i32 };
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    // a failed call leaves the client size: the window is then a little small, and scrolls
    let _ = unsafe { AdjustWindowRectExForDpi(&mut r, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0), dpi) };
    (r.right - r.left, r.bottom - r.top)
}

fn point_of(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xffff) as u16 as i16 as i32, ((lp.0 >> 16) & 0xffff) as u16 as i16 as i32)
}

fn in_points(hwnd: HWND, at: (i32, i32)) -> (f32, f32) {
    let s = scale_of(hwnd);
    (at.0 as f32 / s, at.1 as f32 / s)
}

fn redraw(hwnd: HWND) {
    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
}

fn paint(hwnd: HWND) {
    let (size, s) = (client_px(hwnd), scale_of(hwnd));
    let shown = with_app(|a| {
        if !a.gfx.begin(hwnd, size, s, panel::GROUND) {
            return true;
        }
        let (w, h) = (size.0 as f32 / s, size.1 as f32 / s);
        let lit = a.lit();
        let area = Rect::new(panel::PAD, panel::PAD, (w - panel::COLUMN).max(panel::PAD + 100.0), (h - panel::PAD).max(panel::PAD + 60.0));
        a.text.paint(&mut a.gfx, area, lit);
        a.panel.paint(&mut a.gfx, &a.settings, (w, h), (a.voice.busy(), a.voice.paused()));
        a.gfx.end()
    });
    if shown == Some(false) {
        redraw(hwnd);
    }
}

fn press(hwnd: HWND, at: (f32, f32)) {
    let dragging = with_app(|a| {
        if a.text.contains(at.0, at.1) {
            a.box_press(at.0, at.1);
            return true;
        }
        a.pressed = a.panel.hit(at.0, at.1);
        match a.pressed {
            Some(hit @ (Hit::Speed | Hit::Volume)) => {
                a.panel.drag(hit, at.0, &mut a.settings);
                true
            }
            Some(_) => true,
            None => false,
        }
    });
    if dragging == Some(true) {
        unsafe { SetCapture(hwnd) };
        redraw(hwnd);
    }
}

fn release(hwnd: HWND, at: (f32, f32)) {
    let action = with_app(|a| {
        if a.text.dragging {
            a.box_release(hwnd);
            return Action::None;
        }
        let Some(pressed) = a.pressed.take() else { return Action::None };
        match pressed {
            Hit::Speed | Hit::Volume => a.settings.save(),
            // a button acts only when let go on itself
            _ if a.panel.hit(at.0, at.1) != Some(pressed) => {}
            Hit::Choose => return Action::ChooseFolder(a.settings.folder()),
            Hit::Play => a.play(hwnd),
            Hit::Previous => a.voice.skip(-1),
            Hit::Next => a.voice.skip(1),
            Hit::Stop => a.stop_reading(),
            Hit::DefaultFolder => {
                a.stop_reading();
                a.settings.chosen = None;
                a.settings.save();
                a.panel.missing = a.settings.missing();
            }
            Hit::Highlight(i) => {
                a.settings.highlight = i;
                a.settings.save();
            }
        }
        Action::None
    });
    let _ = unsafe { ReleaseCapture() };
    redraw(hwnd);
    if let Some(Action::ChooseFolder(start)) = action {
        choose_folder(hwnd, start);
    }
}

fn choose_folder(hwnd: HWND, start: std::path::PathBuf) {
    let owner = Owner(hwnd.0 as isize);
    let mut dialog = rfd::FileDialog::new().set_parent(&owner);
    if start.is_dir() {
        dialog = dialog.set_directory(start);
    }
    let Some(folder) = dialog.pick_folder() else { return };
    with_app(|a| {
        a.stop_reading();
        a.settings.chosen = Some(folder);
        a.settings.save();
        a.panel.missing = a.settings.missing();
    });
    redraw(hwnd);
}

/// Wheel: scrolls; with Alt over Speed, Volume or Highlight it changes that one, a step per notch.
fn wheel(hwnd: HWND, wp: WPARAM, lp: LPARAM) {
    let (x, y) = point_of(lp);
    let mut p = POINT { x, y };
    let _ = unsafe { ScreenToClient(hwnd, &mut p) };
    let at = in_points(hwnd, (p.x, p.y));
    let notches = f32::from((wp.0 >> 16) as u16 as i16) / 120.0;
    let alt = unsafe { GetKeyState(i32::from(VK_MENU.0)) } < 0;
    with_app(|a| {
        if a.text.contains(at.0, at.1) {
            a.text.scroll_by(-notches * 90.0);
            return;
        }
        let row = if alt { a.panel.row(at.0, at.1) } else { None };
        let s = &mut a.settings;
        match row {
            Some(Row::Speed) => s.speed = settings::stepped(s.speed + notches * settings::SPEED_STEP, &settings::SPEED, settings::SPEED_STEP),
            Some(Row::Volume) => s.volume = settings::stepped(s.volume + notches * settings::VOLUME_STEP, &settings::VOLUME, settings::VOLUME_STEP),
            // wheel up = the choice before
            Some(Row::Highlight) => s.highlight = (s.highlight as i32 - notches as i32).clamp(0, settings::HIGHLIGHTS.len() as i32 - 1) as usize,
            None => {
                a.panel.scroll_by(-notches * 48.0);
                return;
            }
        }
        s.save();
    });
    redraw(hwnd);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe { BeginPaint(hwnd, &mut ps) };
            paint(hwnd);
            let _ = unsafe { EndPaint(hwnd, &ps) };
            LRESULT(0)
        }
        // a new sentence or word, or the reading failed
        WM_VOICE => {
            with_app(App::on_voice);
            redraw(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_KEYDOWN => {
            if with_app(|a| a.key(hwnd, wp.0 as u32)) == Some(true) {
                redraw(hwnd);
            }
            LRESULT(0)
        }
        WM_CHAR => {
            with_app(|a| a.typed(wp.0 as u16));
            redraw(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == BLINK => {
            // no caret to blink while another window has the keys
            let blinked = with_app(|a| {
                a.text.dark = a.text.focused && !a.text.dark;
                a.text.focused
            });
            if blinked == Some(true) {
                redraw(hwnd);
            }
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            with_app(|a| a.text.focused = false);
            redraw(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let at = in_points(hwnd, point_of(lp));
            let in_box = with_app(|a| {
                let in_box = a.text.contains(at.0, at.1);
                if in_box {
                    a.box_double(at.0, at.1);
                }
                in_box
            });
            if in_box == Some(true) {
                redraw(hwnd);
            } else {
                // a second quick click on a button or slider is a click
                press(hwnd, at);
            }
            LRESULT(0)
        }
        // the I-beam over the text
        WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => {
            let mut p = POINT::default();
            let _ = unsafe { GetCursorPos(&mut p) };
            let _ = unsafe { ScreenToClient(hwnd, &mut p) };
            let at = in_points(hwnd, (p.x, p.y));
            let shape = if with_app(|a| a.text.contains(at.0, at.1)) == Some(true) { IDC_IBEAM } else { IDC_ARROW };
            if let Ok(cursor) = unsafe { LoadCursorW(None, shape) } {
                unsafe { SetCursor(Some(cursor)) };
            }
            LRESULT(1)
        }
        WM_SIZE => {
            redraw(hwnd);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let r = unsafe { &*(lp.0 as *const RECT) };
            let _ = unsafe { SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE) };
            redraw(hwnd);
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let (w, h) = outer_size(hwnd, LEAST);
            let m = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            m.ptMinTrackSize.x = w;
            m.ptMinTrackSize.y = h;
            LRESULT(0)
        }
        // back from the file manager: the voice files may have been put in
        WM_SETFOCUS => {
            with_app(|a| {
                a.panel.missing = a.settings.missing();
                a.text.focused = true;
                a.text.dark = false;
            });
            redraw(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            press(hwnd, in_points(hwnd, point_of(lp)));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            release(hwnd, in_points(hwnd, point_of(lp)));
            LRESULT(0)
        }
        // the button was taken away (another window came up): keep what the slider shows
        WM_CAPTURECHANGED => {
            with_app(|a| {
                a.text.dragging = false;
                if a.pressed.take().is_some() {
                    a.settings.save();
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let at = in_points(hwnd, point_of(lp));
            let mut track = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            // a failed call only leaves the hover mark on after the pointer has gone
            let _ = unsafe { TrackMouseEvent(&mut track) };
            let changed = with_app(|a| {
                if a.text.dragging {
                    return a.box_drag(at.0, at.1);
                }
                if let Some(hit @ (Hit::Speed | Hit::Volume)) = a.pressed {
                    a.panel.drag(hit, at.0, &mut a.settings);
                    return true;
                }
                let over = a.panel.hit(at.0, at.1);
                std::mem::replace(&mut a.panel.hover, over) != over
            });
            if changed == Some(true) {
                redraw(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_app(|a| a.panel.hover = None);
            redraw(hwnd);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            wheel(hwnd, wp, lp);
            LRESULT(0)
        }
        // Alt is for the wheel: let go alone it must not open the window menu
        WM_SYSCOMMAND if (wp.0 & 0xfff0) == SC_KEYMENU as usize && lp.0 == 0 => LRESULT(0),
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn run() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst = GetModuleHandleW(None)?;
        let class = w!("rsb2d");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let settings = Settings::load();
        let mut panel = Panel::default();
        panel.missing = settings.missing();
        let app = App { gfx: Gfx::new()?, panel, settings, voice: Voice::default(), text: TextBox::default(), lines: Vec::new(), read_at: None, pressed: None };
        APP.with(|a| *a.borrow_mut() = Some(app));
        // no GDI surface under the composition picture
        let hwnd = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP, class, w!("rsb2d"), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, None, None, Some(inst.into()), None)?;
        let dark = windows::core::BOOL(1);
        // an older Windows keeps its light title bar
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const windows::core::BOOL).cast(), 4);
        // the start size, never past the desktop's free area
        let mut area = RECT::default();
        let (mut w, mut h) = outer_size(hwnd, START);
        let (mut x, mut y) = (0, 0);
        let mut flags = SWP_NOZORDER | SWP_NOMOVE;
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&mut area as *mut RECT).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok() {
            w = w.min(area.right - area.left);
            h = h.min(area.bottom - area.top);
            x = area.left + (area.right - area.left - w) / 2;
            y = area.top + (area.bottom - area.top - h) / 2;
            flags = SWP_NOZORDER;
        }
        SetWindowPos(hwnd, None, x, y, w, h, flags)?;
        let _ = ShowWindow(hwnd, SW_SHOW);
        let blink = GetCaretBlinkTime();
        // 0 = the system call failed, the maximum = blinking is switched off
        if blink != 0 && blink != u32::MAX {
            SetTimer(Some(hwnd), BLINK, blink, None);
        }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        APP.with(|a| *a.borrow_mut() = None);
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        let text: Vec<u16> = format!("The window cannot be opened.\n\n{e}").encode_utf16().chain(Some(0)).collect();
        unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), w!("rsb2d"), MB_ICONERROR) };
    }
}
