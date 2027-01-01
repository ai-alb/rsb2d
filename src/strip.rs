//! The caption strip: a small window on top of the others with the sentence being read, its word marked.

use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::DirectWrite::DWRITE_HIT_TEST_METRICS;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::draw::{Color, Gfx, Rect};
use crate::textbox::LINK;
use crate::{client_px, panel, scale_of, with_app, App};

const CLASS: windows::core::PCWSTR = w!("rsb2d-strip");
/// Size in points at the most.
const SIZE: (f32, f32) = (900.0, 110.0);
const PAD: f32 = 16.0;
const FONT: f32 = 20.0;
const PITCH: f32 = 30.0;

/// Makes the hidden strip at the bottom middle of the work area.
/// `main` is drawn again when a click here changes the reading.
pub fn create(main: HWND) -> Result<HWND> {
    unsafe {
        let inst = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc), hInstance: inst.into(), hCursor: LoadCursorW(None, IDC_HAND)?, lpszClassName: CLASS, ..Default::default() };
        RegisterClassExW(&wc);
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let strip = CreateWindowExW(style, CLASS, w!("rsb2d caption"), WS_POPUP, 0, 0, 0, 0, None, None, Some(inst.into()), None)?;
        SetWindowLongPtrW(strip, GWLP_USERDATA, main.0 as isize);
        Ok(strip)
    }
}

/// The strip as the reading and the `Caption window` setting have it. Called outside the borrow of the app.
pub fn sync() {
    if let Some(Some((strip, on))) = with_app(|a| a.strip.map(|s| (s, a.settings.caption && a.other && a.voice.busy()))) {
        show(strip, on);
    }
}

/// Shows or hides the strip and draws it again. Called outside the borrow of the app.
pub fn show(strip: HWND, on: bool) {
    unsafe {
        if !on {
            let _ = ShowWindow(strip, SW_HIDE);
            return;
        }
        if !IsWindowVisible(strip).as_bool() {
            let mut area = RECT::default();
            if SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&mut area as *mut RECT).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_err() {
                return;
            }
            let s = scale_of(strip);
            let w = ((SIZE.0 * s) as i32).min(area.right - area.left);
            let h = (SIZE.1 * s) as i32;
            let x = area.left + (area.right - area.left - w) / 2;
            let _ = SetWindowPos(strip, Some(HWND_TOPMOST), x, area.bottom - h - (12.0 * s) as i32, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        let _ = InvalidateRect(Some(strip), None, false);
    }
}

impl App {
    fn paint_strip(&mut self, hwnd: HWND) {
        let (size, s) = (client_px(hwnd), scale_of(hwnd));
        if !self.strip_gfx.begin(hwnd, size, s, panel::GROUND) {
            return;
        }
        let (w, h) = (size.0 as f32 / s, size.1 as f32 / s);
        if let Some((from, to)) = self.read_at {
            let text = self.text.ed.text();
            if let Some(sentence) = text.get(from..to) {
                let word = self.voice.word().and_then(|(block, r)| {
                    let base = self.lines.get(block).copied().unwrap_or(0);
                    let (a, b) = (base + r.start, base + r.end);
                    (a >= from && b <= to && a <= b).then(|| (a - from, b - from))
                });
                draw(&mut self.strip_gfx, sentence, word, self.settings.highlight, Rect::new(PAD, PAD / 2.0, w - PAD, h - PAD / 2.0));
            }
        }
        // a lost device is made again at the next word
        let _ = self.strip_gfx.end();
    }
}

/// The sentence wrapped into `area`, rolled so that the line of the word is seen. `way` is the `Highlight` choice.
fn draw(gfx: &mut Gfx, sentence: &str, word: Option<(usize, usize)>, way: usize, area: Rect) {
    let wide: Vec<u16> = sentence.encode_utf16().collect();
    let Some((layout, height)) = gfx.layout(&wide, area.right - area.left, "Segoe UI", FONT, PITCH) else { return };
    let units = |at: usize| sentence.get(..at).map_or(0, |s| s.encode_utf16().count()) as u32;
    let mut marks = [DWRITE_HIT_TEST_METRICS::default(); 8];
    let mut n = 0u32;
    if let Some((a, b)) = word {
        let (start, end) = (units(a), units(b));
        if unsafe { layout.HitTestTextRange(start, end.saturating_sub(start), 0.0, 0.0, Some(&mut marks), &mut n) }.is_err() {
            n = 0;
        }
    }
    let marks = &marks[..(n as usize).min(8)];
    let seen = area.bottom - area.top;
    let scroll = marks.first().map_or(0.0, |m| (m.top - PITCH).max(0.0)).min((height - seen).max(0.0));
    gfx.clip(area);
    for m in marks {
        let (left, top) = (area.left + m.left, area.top + m.top - scroll);
        // the looks of the text box (`textbox.rs`); 3 = Off
        match way {
            1 => gfx.round_rect(Rect::new(left, top + m.height - 3.0, left + m.width, top + m.height - 1.0), 0.0, LINK),
            0 | 2 => gfx.round_rect(Rect::new(left - 2.0, top, left + m.width + 2.0, top + m.height), 4.0, Color { a: if way == 2 { 0.75 } else { 0.4 }, ..LINK }),
            _ => {}
        }
    }
    gfx.draw_layout(&layout, area.left, area.top - scroll, panel::FG);
    gfx.unclip();
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe { BeginPaint(hwnd, &mut ps) };
            with_app(|a| a.paint_strip(hwnd));
            let _ = unsafe { EndPaint(hwnd, &ps) };
            LRESULT(0)
        }
        // a click must not take the keys from the app being read
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // click: pause or go on; right click: stop
        WM_LBUTTONUP => {
            with_app(|a| a.voice.toggle_pause());
            crate::floatbar::sync();
            let main = HWND(unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut core::ffi::c_void);
            let _ = unsafe { InvalidateRect(Some(main), None, false) };
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            with_app(|a| a.stop_reading());
            show(hwnd, false);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
