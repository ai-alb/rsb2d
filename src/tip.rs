//! The tooltip: the name of what the pointer is on, just under it (over it at the bottom of the window).

use crate::draw::{Gfx, Rect};
use crate::panel::{BOX, EDGE, FG, RADIUS};

const SIZE: f32 = 12.0;
const HIGH: f32 = 26.0;

pub fn paint(g: &mut Gfx, pointer: Option<(f32, f32)>, window: (f32, f32)) {
    let Some((at, words)) = pointer.and_then(|p| g.tip_at(p)).cloned() else { return };
    let wide = g.width(&words, SIZE) + 18.0;
    let left = ((at.left + at.right - wide) / 2.0).min(window.0 - wide - 4.0).max(4.0);
    let below = at.bottom + 4.0;
    let top = if below + HIGH <= window.1 { below } else { at.top - 4.0 - HIGH };
    let r = Rect::new(left, top, left + wide, top + HIGH);
    g.round_rect(r, RADIUS, BOX);
    g.round_frame(r, RADIUS, 1.0, EDGE);
    g.text(&words, r, SIZE, false, true, FG);
}
