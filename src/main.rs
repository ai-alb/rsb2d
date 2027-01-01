//! rsb2d: read aloud app. On top the reading bar and the buttons for other apps; under it the pronunciation list, or the
//! text box, or the settings.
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
mod field;
mod g2p;
mod gpu;
mod hook;
mod icons;
mod lexicon;
mod maker;
mod mouse;
mod names;
mod numbers;
mod onnxpatch;
mod other;
mod panel;
mod phonemize;
mod pipe;
// copied whole: rules of one book, not there yet, use the rest
#[allow(dead_code)]
mod pron;
mod pronbox;
mod pronfile;
mod proninput;
mod pronmerge;
mod pronpaste;
mod pronscan;
mod prons;
mod settings;
mod sound;
mod stress;
mod strip;
mod tagger;
mod textbox;
mod tip;
mod tokens;
mod views;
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
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

use draw::Gfx;
use mouse::{press, release, wheel};
use panel::{Hit, Panel, State, View};
use pronbox::PronBox;
use settings::Settings;
use textbox::TextBox;
use voice::{Voice, WM_VOICE};

/// Client size at the start and at the least, in points. Anything that does not fit is scrolled to.
const START: (f32, f32) = (660.0, 720.0);
const LEAST: (f32, f32) = (620.0, 460.0);
/// The timer of the caret blink.
const BLINK: usize = 1;

struct App {
    gfx: Gfx,
    panel: Panel,
    settings: Settings,
    voice: Voice,
    /// Says the word of a row of the pronunciation list.
    preview: Voice,
    pron: PronBox,
    text: TextBox,
    /// Where each paragraph of the text being read starts, in bytes.
    lines: Vec<usize>,
    /// The sentence being read, in bytes of the text.
    read_at: Option<(usize, usize)>,
    /// Where the pointer is over the window, in points.
    pointer: Option<(f32, f32)>,
    /// What the left button went down on.
    pressed: Option<Hit>,
    /// The text being read came from another app: the caption strip shows it.
    other: bool,
    /// Point-to-read is on.
    hover: bool,
    /// The paragraph last read from a point.
    last_para: String,
    strip: Option<HWND>,
    strip_gfx: Gfx,
}

/// Work that sends messages back into `wndproc`: done outside the borrow of the app.
enum Action {
    None,
    ChooseFolder(std::path::PathBuf),
    /// The selection of the app used last: it gets the keys first.
    ReadSelection,
    /// The two file dialogs of the pronunciation list.
    Import,
    Export(String),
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
        let state = State { busy: a.voice.busy(), paused: a.voice.paused(), armed: hook::armed() };
        let area = a.panel.paint(&mut a.gfx, &a.settings, (w, h), state);
        let caret_on = a.text.focused && !a.text.dark;
        let mut moved = false;
        if a.panel.view == View::Text {
            let fresh = a.text.hidden();
            a.text.away = a.pron.focus.is_some();
            a.text.paint(&mut a.gfx, area, lit);
            // opened while reading: the sentence comes into view, in a second frame
            if let Some((from, to)) = a.read_at.filter(|_| fresh) {
                a.text.follow(from, to, true);
                moved = true;
            }
        } else {
            a.text.hide();
        }
        if a.pron.open {
            a.pron.paint(&mut a.gfx, area, caret_on);
        }
        tip::paint(&mut a.gfx, a.pointer, (w, h));
        a.gfx.end() && !moved
    });
    if shown == Some(false) {
        redraw(hwnd);
    }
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
            let strip = with_app(|a| {
                a.on_voice();
                a.tend_jobs(hwnd);
                a.strip.map(|s| (s, a.other && a.voice.busy()))
            });
            if let Some(Some((strip, on))) = strip {
                strip::show(strip, on);
            }
            redraw(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_HOTKEY if wp.0 == other::HOTKEY as usize => {
            other::fetch(hwnd);
            LRESULT(0)
        }
        WM_HOTKEY if wp.0 == other::HOTKEY_HOVER as usize => {
            hook::toggle_hover(hwnd);
            LRESULT(0)
        }
        other::WM_OTHER => {
            other::arrived(hwnd, lp);
            redraw(hwnd);
            LRESULT(0)
        }
        hook::WM_CLICK_AT => {
            other::fetch_at(hwnd, wp.0 as i32, lp.0 as i32, other::How::Click);
            // `Click to read` is no longer waiting
            redraw(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == hook::WATCH => {
            hook::watch(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wp.0 as u32;
            if with_app(|a| if a.pron.focus.is_some() { a.pron_key(hwnd, vk) } else { a.key(hwnd, vk) }) == Some(true) {
                redraw(hwnd);
            }
            LRESULT(0)
        }
        WM_CHAR => {
            with_app(|a| if a.pron.focus.is_some() { a.pron_typed(wp.0 as u16) } else { a.typed(wp.0 as u16) });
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
            with_app(|a| {
                a.text.focused = false;
                a.save_pron();
            });
            redraw(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let at = in_points(hwnd, point_of(lp));
            let in_box = with_app(|a| {
                let in_box = a.text.contains(at.0, at.1);
                if in_box {
                    a.leave_field();
                    a.box_double(at.0, at.1);
                } else if matches!(a.pron.spot(at.0, at.1), Some(pronbox::Spot::In(_))) {
                    a.pron_press(at.0, at.1, true);
                    return true;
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
            let shape = if with_app(|a| a.text.contains(at.0, at.1) || matches!(a.pron.spot(at.0, at.1), Some(pronbox::Spot::In(_)))) == Some(true) { IDC_IBEAM } else { IDC_ARROW };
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
                a.pron.dragging = false;
                a.pron.pressed = None;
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
                let old = a.pointer.replace(at).and_then(|p| a.gfx.tip_at(p).map(|t| t.0));
                let tip_new = old != a.gfx.tip_at(at).map(|t| t.0);
                if a.text.dragging {
                    return a.box_drag(at.0, at.1);
                }
                if a.pron.dragging {
                    a.pron_drag(at.0);
                    return true;
                }
                if a.pressed == Some(Hit::Volume) {
                    a.panel.drag(at.0, &mut a.settings);
                    return true;
                }
                a.pron.over = a.pron.contains(at.0, at.1);
                let spot = a.pron.spot(at.0, at.1);
                let spot_new = std::mem::replace(&mut a.pron.hover, spot) != spot;
                let over = a.panel.hit(at.0, at.1);
                std::mem::replace(&mut a.panel.hover, over) != over || spot_new || tip_new
            });
            if changed == Some(true) {
                redraw(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_app(|a| {
                a.pointer = None;
                a.panel.hover = None;
                a.pron.hover = None;
                a.pron.over = false;
            });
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
            with_app(App::save_pron);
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
        let app = App { gfx: Gfx::new()?, panel, settings, voice: Voice::default(), preview: Voice::default(), pron: PronBox::default(), text: TextBox::default(), lines: Vec::new(), read_at: None, pointer: None, pressed: None, other: false, hover: false, last_para: String::new(), strip: None, strip_gfx: Gfx::new()? };
        APP.with(|a| *a.borrow_mut() = Some(app));
        with_app(|a| a.show_view(View::Pron));
        // before our window takes the foreground
        other::watch_foreground();
        pipe::serve();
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
        // without the strip the reading still works
        let caption = strip::create(hwnd).ok();
        with_app(|a| a.strip = caption);
        if !other::register(hwnd) {
            with_app(|a| a.panel.failed = Some("Ctrl+Alt+R or Ctrl+Alt+H is taken by another program.".to_owned()));
        }
        if hook::install(hwnd).is_err() {
            with_app(|a| a.panel.failed = Some("Ctrl+Alt+click cannot be watched.".to_owned()));
        }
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
