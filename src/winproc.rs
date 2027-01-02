//! The main window: its picture and its messages.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, ScreenToClient, PAINTSTRUCT};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::mouse::{press, release, wheel};
use crate::panel::{self, Hit, State, View};
use crate::voice::WM_VOICE;
use crate::win::{client_px, in_points, outer_size, point_of, redraw, scale_of};
use crate::{clipboard, floatbar, hook, install, other, pagemark, pronbox, settings, strip, tell, tip, with_app, App, BLINK, LEAST};

/// The last frame could not be shown.
static LOST: AtomicBool = AtomicBool::new(false);

/// Gives why nothing can be drawn, when so.
fn paint(hwnd: HWND) -> Option<String> {
    let (size, s) = (client_px(hwnd), scale_of(hwnd));
    let shown = with_app(|a| {
        if !a.gfx.begin(hwnd, size, s, panel::GROUND) {
            return (true, false, a.gfx.failed.take());
        }
        let (w, h) = (size.0 as f32 / s, size.1 as f32 / s);
        let lit = a.lit();
        let state = State { busy: a.voice.busy(), paused: a.voice.paused(), armed: hook::armed(), selecting: hook::selecting() };
        let area = a.panel.paint(&mut a.gfx, &a.settings, (w, h), state);
        let caret_on = a.text.focused && !a.text.dark;
        let mut moved = false;
        if a.panel.view == View::Text {
            let fresh = a.text.hidden();
            a.text.away = a.pron.focus.is_some();
            a.text.look(settings::BOX_FONTS[a.settings.box_font].1, a.settings.box_size, a.settings.box_line);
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
        (a.gfx.end(), moved, None)
    });
    let (ended, moved, failed) = shown?;
    // a lost device is tried again once; one that stays lost would have the window paint without end
    let again = !ended && !LOST.swap(true, Ordering::Relaxed);
    if ended {
        LOST.store(false, Ordering::Relaxed);
    }
    if moved || again {
        redraw(hwnd);
    }
    failed
}

/// The window stays blank without a graphics device: said once.
fn cannot_draw(why: &str) {
    static TOLD: AtomicBool = AtomicBool::new(false);
    if TOLD.swap(true, Ordering::Relaxed) {
        return;
    }
    let text: Vec<u16> = format!("The window cannot be drawn.\n\n{why}").encode_utf16().chain(Some(0)).collect();
    // SAFETY: a terminated string that outlives the call
    unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), w!("rsb2d"), MB_ICONERROR) };
}

pub unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe { BeginPaint(hwnd, &mut ps) };
            let failed = paint(hwnd);
            let _ = unsafe { EndPaint(hwnd, &ps) };
            // after the paint: the box has a message loop of its own
            if let Some(why) = failed {
                cannot_draw(&why);
            }
            LRESULT(0)
        }
        // a new sentence or word, or the reading failed
        WM_VOICE => {
            with_app(|a| {
                a.on_voice();
                a.tend_jobs(hwnd);
                a.mark_page();
                a.follow_nvim();
                a.read_on(hwnd);
                a.finish_other();
            });
            strip::sync();
            floatbar::sync();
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
        pagemark::WM_MARKS => {
            pagemark::apply(lp);
            LRESULT(0)
        }
        // our `Ctrl` + `C` was answered late
        clipboard::WM_PUTBACK => {
            other::late(hwnd, lp);
            redraw(hwnd);
            LRESULT(0)
        }
        other::WM_OTHER => {
            if let Some((x, y)) = other::arrived(hwnd, lp) {
                // only a plain click gives a place
                floatbar::open();
                floatbar::near(x, y);
            }
            floatbar::sync();
            redraw(hwnd);
            LRESULT(0)
        }
        hook::WM_CLICK_AT => {
            other::fetch_at(hwnd, wp.0 as i32, lp.0 as i32, other::How::Click);
            floatbar::near(wp.0 as i32, lp.0 as i32);
            redraw(hwnd);
            LRESULT(0)
        }
        // the bar moves only if text is found there
        hook::WM_PLAIN_AT => {
            other::fetch_at(hwnd, wp.0 as i32, lp.0 as i32, other::How::Plain);
            LRESULT(0)
        }
        hook::WM_PICK => {
            match wp.0 {
                0 => hook::arm(!hook::armed()),
                1 => {
                    with_app(|a| a.stop_reading());
                    strip::sync();
                }
                _ => {
                    if let Some(key) = u16::try_from(lp.0).ok().filter(|&k| k != 0) {
                        with_app(|a| {
                            a.settings.pick = key;
                            a.settings.save();
                        });
                    }
                }
            }
            floatbar::sync();
            redraw(hwnd);
            LRESULT(0)
        }
        // asked by the mouse hook, from its thread
        hook::WM_READING => LRESULT(isize::from(with_app(|a| a.reading()) == Some(true))),
        tell::WM_TELL => {
            tell::arrived(lp);
            LRESULT(0)
        }
        hook::WM_SELECTED => {
            other::fetch_selected(hwnd, hook::point(wp.0), hook::point(lp.0 as usize));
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
                // a view without a caret is not painted again for it
                a.text.focused && (a.panel.view == View::Text || a.pron.focus.is_some())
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
        // the elevated run that puts the Windows voice in or takes it out has ended
        install::WM_INSTALLED => {
            with_app(|a| {
                a.panel.voice_busy = false;
                a.panel.voice_installed = install::installed();
                a.panel.failed = match wp.0 {
                    install::DONE => None,
                    install::NO_DOWNLOAD => Some("The voice files could not be downloaded from GitHub. Nothing was changed.".to_owned()),
                    install::NOT_PLACED => Some("The voice files could not be saved in the voice folder. The Windows voice was not changed.".to_owned()),
                    install::NOT_REGISTERED => Some("The new voice files are saved, but Windows was not changed: the administrator prompt was refused, or writing failed.".to_owned()),
                    _ => Some("The Windows voice was not changed: the administrator prompt was refused, or writing failed.".to_owned()),
                };
            });
            redraw(hwnd);
            LRESULT(0)
        }
        // log off or shutdown: no `WM_DESTROY` comes, so a box still being edited is saved now
        WM_ENDSESSION if wp.0 != 0 => {
            with_app(App::save_pron);
            LRESULT(0)
        }
        WM_DESTROY => {
            with_app(App::save_pron);
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
