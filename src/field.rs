//! A one-line text box (`rsp2d` `searchbox.rs`, looks as `rsb` `pronbox/draw.rs` `field`): draw, click place, keys.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::DirectWrite::{IDWriteTextLayout, DWRITE_HIT_TEST_METRICS};

use crate::clipboard;
use crate::draw::{rgb, Color, Gfx, Rect};
use crate::editor::Editor;

const SIZE: f32 = 14.0 * 1.2;
const PITCH: f32 = 22.0;
const IN: f32 = 8.0;
/// Wider than any line, so nothing wraps.
const FAR: f32 = 100_000.0;
const PASTE_MAX: usize = 1000;
const BOX: Color = rgb(0x00, 0x1a, 0x20);
const EDGE: Color = rgb(0x37, 0x4e, 0x53);
const ACCENT: Color = rgb(0x2a, 0xa1, 0x98);
const HINT: Color = rgb(0x68, 0x7b, 0x7d);
const SELECTION: Color = rgb(0x85, 0x99, 0x00);

fn layout(g: &Gfx, ed: &Editor) -> Option<IDWriteTextLayout> {
    let wide: Vec<u16> = ed.text().encode_utf16().collect();
    g.layout(&wide, FAR, SIZE, PITCH).map(|(layout, _)| layout)
}

/// Left edge of the character at byte `at`.
fn x_of(made: &IDWriteTextLayout, ed: &Editor, at: usize) -> f32 {
    let (mut x, mut y) = (0.0, 0.0);
    let mut m = DWRITE_HIT_TEST_METRICS::default();
    // a failed call leaves the start
    let _ = unsafe { made.HitTestTextPosition(ed.units(at), false, &mut x, &mut y, &mut m) };
    x
}

/// How far the text is moved left so that the caret of the box with the keys is in sight.
fn shift(made: &IDWriteTextLayout, ed: &Editor, r: Rect, focused: bool) -> f32 {
    if !focused {
        return 0.0;
    }
    (x_of(made, ed, ed.caret()) - (r.right - r.left - 2.0 * IN - 2.0)).max(0.0)
}

/// `focused`: the keys are here. `caret_on`: the caret shows now.
#[allow(clippy::too_many_arguments)]
pub fn paint(g: &mut Gfx, ed: &Editor, r: Rect, hint: &str, ink: Color, focused: bool, hover: bool, caret_on: bool) {
    g.round_rect(r, 6.0, BOX);
    g.round_frame(r, 6.0, 1.5, if focused || hover { ACCENT } else { EDGE });
    let Some(made) = layout(g, ed) else { return };
    let off = shift(&made, ed, r, focused);
    let left = r.left + IN - off;
    let top = (r.top + r.bottom - PITCH) / 2.0;
    g.clip(Rect::new(r.left + IN - 1.0, r.top, r.right - IN + 1.0, r.bottom));
    let (a, b) = ed.selection();
    if focused && a != b {
        g.round_rect(Rect::new(left + x_of(&made, ed, a), top, left + x_of(&made, ed, b), top + PITCH), 0.0, Color { a: 0.43, ..SELECTION });
    }
    if ed.text().is_empty() {
        g.text(hint, Rect::new(left + 3.0, top, r.right - IN, top + PITCH), SIZE, false, false, HINT);
    } else {
        g.draw_layout(&made, left, top, ink);
    }
    if focused && caret_on {
        let x = left + x_of(&made, ed, ed.caret());
        g.round_rect(Rect::new(x, top + 2.0, x + 1.5, top + PITCH - 2.0), 0.0, ACCENT);
    }
    g.unclip();
}

/// The byte place under the window x.
pub fn at(g: &Gfx, ed: &Editor, r: Rect, focused: bool, x: f32) -> usize {
    let Some(made) = layout(g, ed) else { return 0 };
    let x = x - r.left - IN + shift(&made, ed, r, focused);
    let (mut trailing, mut inside) = (windows::core::BOOL(0), windows::core::BOOL(0));
    let mut m = DWRITE_HIT_TEST_METRICS::default();
    if unsafe { made.HitTestPoint(x, PITCH / 2.0, &mut trailing, &mut inside, &mut m) }.is_err() {
        return 0;
    }
    ed.place(m.textPosition + if trailing.as_bool() { m.length } else { 0 })
}

/// A key in a one-line box. True = it was used.
pub fn key(ed: &mut Editor, hwnd: HWND, vk: u32, shift: bool, ctrl: bool) -> bool {
    match vk {
        // End, Home
        0x23 => ed.go(ed.text().len(), shift),
        0x24 => ed.go(0, shift),
        0x25 | 0x27 => ed.step(vk == 0x25, shift),
        0x2E => ed.delete(),
        0x41 if ctrl => ed.select_all(),
        // C, X
        0x43 | 0x58 if ctrl && !ed.selected().is_empty() => {
            if clipboard::copy(hwnd, ed.selected()) && vk == 0x58 {
                ed.replace("");
            }
        }
        0x56 if ctrl => {
            let Some(text) = clipboard::paste(Some(hwnd), PASTE_MAX) else { return false };
            ed.replace(&text.trim_end().replace(['\r', '\n'], " "));
        }
        _ => return false,
    }
    true
}

/// One UTF-16 unit of typed text; Tab, Enter and Esc are not text here.
pub fn typed(ed: &mut Editor, unit: u16) {
    if !matches!(unit, 9 | 10 | 13 | 27) {
        ed.type_unit(unit);
    }
}
