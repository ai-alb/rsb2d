//! The mouse: press, release and wheel, and the folder dialog a button opens.

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, VK_MENU};

use crate::panel::{Hit, Row};
use crate::{in_points, point_of, proninput, redraw, settings, with_app, Action, Owner};

pub fn press(hwnd: HWND, at: (f32, f32)) {
    let dragging = with_app(|a| {
        if a.text.contains(at.0, at.1) {
            a.leave_field();
            a.box_press(at.0, at.1);
            return true;
        }
        if a.pron.open {
            // the settings are under the panel
            if a.pron.contains(at.0, at.1) {
                a.pron_press(at.0, at.1, false);
            } else {
                a.leave_field();
            }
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

pub fn release(hwnd: HWND, at: (f32, f32)) {
    let action = with_app(|a| {
        if a.text.dragging {
            a.box_release(hwnd);
            return Action::None;
        }
        if a.pron.open {
            return a.pron_release(hwnd, at.0, at.1);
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
            Hit::Pron => a.open_pron(),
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
    match action {
        Some(Action::ChooseFolder(start)) => choose_folder(hwnd, start),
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
    });
    redraw(hwnd);
}

/// Wheel: scrolls; with Alt over Speed, Volume or Highlight it changes that one, a step per notch.
pub fn wheel(hwnd: HWND, wp: WPARAM, lp: LPARAM) {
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
        if a.pron.contains(at.0, at.1) {
            a.pron.scroll -= notches * 60.0;
            return;
        }
        if a.pron.open {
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
