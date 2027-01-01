//! The mouse: press, release and wheel, and the folder dialog a button opens.

use std::sync::atomic::{AtomicI32, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_MENU};

use crate::panel::{Hit, Row, View};
use crate::{floatbar, hook, in_points, install, maker, other, point_of, proninput, redraw, settings, strip, with_app, Action, Owner};

pub fn press(hwnd: HWND, at: (f32, f32)) {
    let dragging = with_app(|a| {
        if a.text.contains(at.0, at.1) {
            a.leave_field();
            a.box_press(at.0, at.1);
            return true;
        }
        a.pressed = a.panel.hit(at.0, at.1);
        match a.pressed {
            Some(hit) => {
                a.leave_field();
                if hit == Hit::Volume {
                    a.panel.drag(at.0, &mut a.settings);
                }
                true
            }
            None if a.pron.contains(at.0, at.1) => {
                a.pron_press(at.0, at.1, false);
                true
            }
            None => {
                a.leave_field();
                true
            }
        }
    });
    if dragging == Some(true) {
        unsafe { SetCapture(hwnd) };
        redraw(hwnd);
    }
}

pub fn release(hwnd: HWND, at: (f32, f32)) {
    let action = with_app(|a| {
        if a.text.dragging {
            a.box_release(hwnd);
            return Action::None;
        }
        let Some(pressed) = a.pressed.take() else {
            return if a.pron.open { a.pron_release(hwnd, at.0, at.1) } else { Action::None };
        };
        // any other button gives up the wait for a new key
        if pressed != Hit::PickKey {
            hook::wait(false);
        }
        match pressed {
            Hit::Volume => a.settings.save(),
            // a button acts only when let go on itself
            _ if a.panel.hit(at.0, at.1) != Some(pressed) => {}
            Hit::SpeedDown | Hit::SpeedUp => {
                let step = if pressed == Hit::SpeedUp { settings::SPEED_STEP } else { -settings::SPEED_STEP };
                a.settings.speed = settings::stepped(a.settings.speed + step, &a.settings.speed_range(), settings::SPEED_STEP);
                a.settings.save();
            }
            Hit::Choose => return Action::ChooseFolder(a.settings.folder()),
            Hit::Play => a.play(hwnd),
            Hit::Previous => a.voice.skip(-1),
            Hit::Next => a.voice.skip(1),
            Hit::Stop => a.stop_reading(),
            Hit::ReadSelection => return Action::ReadSelection,
            Hit::ClickRead => hook::arm(!hook::armed()),
            Hit::ShowText => a.show_view(View::Text),
            Hit::ShowSettings => a.show_view(View::Settings),
            Hit::Close => a.show_view(View::Pron),
            Hit::DefaultFolder => {
                a.stop_reading();
                a.settings.chosen = None;
                a.settings.save();
                a.panel.missing = a.settings.missing();
                a.load_pron();
            }
            // the voice already chosen: a reading goes on
            Hit::Engine(on) if on == a.settings.engine => {}
            Hit::Engine(on) => {
                // a reading keeps the model it began with: stop it
                a.stop_reading();
                a.preview.stop();
                a.settings.engine = on;
                a.settings.limit_speed();
                a.settings.save();
                a.panel.missing = a.settings.missing();
                // loaded now, so the next reading need not wait for it
                if a.panel.missing.is_empty() {
                    maker::preload(a.settings.folder());
                }
            }
            Hit::Speaker(i) if i == a.settings.voice => {}
            Hit::Speaker(i) => {
                // a reading keeps the voice it began with: stop it
                a.stop_reading();
                a.preview.stop();
                a.settings.voice = i;
                a.settings.save();
                a.panel.missing = a.settings.missing();
                // loaded now, so the next reading need not wait for it
                if a.panel.missing.is_empty() {
                    maker::preload(a.settings.folder());
                }
            }
            Hit::Highlight(i) => {
                a.settings.highlight = i;
                a.settings.save();
                a.mark_page();
            }
            Hit::InstallVoice | Hit::RemoveVoice => {
                a.panel.voice_busy = true;
                install::ask(hwnd, if pressed == Hit::InstallVoice { install::INSTALL } else { install::REMOVE });
            }
            Hit::TextSmaller | Hit::TextLarger => {
                let step = if pressed == Hit::TextLarger { settings::BOX_SIZE_STEP } else { -settings::BOX_SIZE_STEP };
                a.settings.box_size = settings::stepped(a.settings.box_size + step, &settings::BOX_SIZE, settings::BOX_SIZE_STEP);
                a.settings.save();
            }
            Hit::LinesCloser | Hit::LinesApart => {
                let step = if pressed == Hit::LinesApart { settings::BOX_LINE_STEP } else { -settings::BOX_LINE_STEP };
                a.settings.box_line = settings::stepped(a.settings.box_line + step, &settings::BOX_LINE, settings::BOX_LINE_STEP);
                a.settings.save();
            }
            Hit::Font(i) => {
                a.settings.box_font = i;
                a.settings.save();
            }
            Hit::PickKey => hook::wait(true),
            Hit::PickDefault => {
                a.settings.pick = hook::PICK_DEFAULT;
                a.settings.save();
            }
            Hit::Bar(_) | Hit::ToggleBar => {
                let on = if let Hit::Bar(on) = pressed { on } else { !a.settings.float_bar };
                if !on {
                    hook::arm(false);
                    hook::arm_select(false);
                }
                a.settings.float_bar = on;
                a.settings.save();
            }
            Hit::Speak(on) => {
                a.settings.speak = on;
                a.settings.save();
                crate::tell::set(on);
                a.panel.missing = a.settings.missing();
            }
            Hit::Caption(on) => {
                a.settings.caption = on;
                a.settings.save();
            }
        }
        Action::None
    });
    let _ = unsafe { ReleaseCapture() };
    // Stop or `Caption window` may have changed what the strip does
    strip::sync();
    floatbar::sync();
    redraw(hwnd);
    match action {
        Some(Action::ChooseFolder(start)) => choose_folder(hwnd, start),
        Some(Action::ReadSelection) => {
            if !other::fetch_last(hwnd) {
                with_app(|a| a.panel.failed = Some("Select text in another app first.".to_owned()));
                redraw(hwnd);
            }
        }
        Some(Action::Import) => proninput::import(hwnd),
        Some(Action::Export(lines)) => proninput::export(hwnd, &lines),
        Some(Action::None) | None => {}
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
        a.load_pron();
    });
    redraw(hwnd);
}

/// Wheel travel not yet a whole notch, in the system's units of 120: a touchpad sends small parts.
static TRAVEL: AtomicI32 = AtomicI32::new(0);

/// The whole notches now reached with `delta` more travel.
fn whole_notches(delta: i32) -> f32 {
    let travel = TRAVEL.load(Ordering::Relaxed) + delta;
    TRAVEL.store(travel % 120, Ordering::Relaxed);
    (travel / 120) as f32
}

/// Wheel: scrolls; with Alt over Speed, Volume or Highlight it changes that one, a step per notch.
pub fn wheel(hwnd: HWND, wp: WPARAM, lp: LPARAM) {
    let (x, y) = point_of(lp);
    let mut p = POINT { x, y };
    let _ = unsafe { ScreenToClient(hwnd, &mut p) };
    let at = in_points(hwnd, (p.x, p.y));
    let delta = i32::from((wp.0 >> 16) as u16 as i16);
    let notches = delta as f32 / 120.0;
    let alt = unsafe { GetKeyState(i32::from(VK_MENU.0)) } < 0;
    let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
    with_app(|a| {
        if a.text.contains(at.0, at.1) {
            if ctrl {
                let whole = whole_notches(delta);
                if whole != 0.0 {
                    let size = a.settings.box_size + whole * settings::BOX_SIZE_STEP;
                    a.settings.box_size = settings::stepped(size, &settings::BOX_SIZE, settings::BOX_SIZE_STEP);
                    a.settings.save();
                }
                return;
            }
            a.text.scroll_by(-notches * 90.0);
            return;
        }
        if a.pron.contains(at.0, at.1) {
            a.pron.scroll -= notches * 60.0;
            return;
        }
        let row = if alt { a.panel.row(at.0, at.1) } else { None };
        // the panel scrolls smoothly; a value moves by whole notches
        let whole = if row.is_some() { whole_notches(delta) } else { 0.0 };
        if row.is_some() && whole == 0.0 {
            return;
        }
        let s = &mut a.settings;
        match row {
            Some(Row::Speed) => s.speed = settings::stepped(s.speed + whole * settings::SPEED_STEP, &s.speed_range(), settings::SPEED_STEP),
            Some(Row::Volume) => s.volume = settings::stepped(s.volume + whole * settings::VOLUME_STEP, &settings::VOLUME, settings::VOLUME_STEP),
            // wheel up = the choice before
            Some(Row::Highlight) => s.highlight = (s.highlight as i32 - whole as i32).clamp(0, settings::HIGHLIGHTS.len() as i32 - 1) as usize,
            None => {
                if a.panel.view == View::Settings {
                    a.panel.scroll_by(-notches * 48.0);
                }
                return;
            }
        }
        s.save();
        a.mark_page();
    });
    redraw(hwnd);
}
