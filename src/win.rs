//! Small things of the window: the dialog owner, sizes in points and pixels, the redraw request.

use std::num::NonZeroIsize;

use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW};

pub struct Owner(pub isize);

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
pub fn scale_of(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

pub fn client_px(hwnd: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut r) };
    ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32)
}

/// Window size in pixels for a client size in points.
pub fn outer_size(hwnd: HWND, points: (f32, f32)) -> (i32, i32) {
    let s = scale_of(hwnd);
    let mut r = RECT { left: 0, top: 0, right: (points.0 * s) as i32, bottom: (points.1 * s) as i32 };
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    // a failed call leaves the client size: the window is then a little small, and scrolls
    let _ = unsafe { AdjustWindowRectExForDpi(&mut r, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0), dpi) };
    (r.right - r.left, r.bottom - r.top)
}

pub fn point_of(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xffff) as u16 as i16 as i32, ((lp.0 >> 16) & 0xffff) as u16 as i16 as i32)
}

pub fn in_points(hwnd: HWND, at: (i32, i32)) -> (f32, f32) {
    let s = scale_of(hwnd);
    (at.0 as f32 / s, at.1 as f32 / s)
}

pub fn redraw(hwnd: HWND) {
    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
}
