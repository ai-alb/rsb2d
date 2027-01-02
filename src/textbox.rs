//! The box of the text to read: layout, scrolling, painting (selection, word being read, caret) and hit tests.
//! Colours, size and marks of the word as the book view of `rsb` at its defaults.

use windows::Win32::Graphics::DirectWrite::{IDWriteTextLayout, DWRITE_HIT_TEST_METRICS};

use crate::draw::{baseline, rgb, Color, Gfx, Rect};
use crate::editor::Editor;
use crate::panel::{ACCENT as CARET, BOX as GROUND, EDGE, MUTED as HINT};

/// Size and line height before the first `look`.
const SIZE: f32 = 28.0;
const LINES: f32 = 1.6;
const INNER: f32 = 16.0;
const TEXT: Color = rgb(0xc9, 0xcb, 0xd1);
pub const LINK: Color = rgb(0x91, 0x6e, 0x00);
const SELECTION: Color = rgb(0x4f, 0x86, 0xe8);
/// The sentence being read is kept this far down the view.
const READ_LINE: f32 = 0.25;

/// What is marked as being read: bytes of the text, and the way (0 soft block, 1 underline, 2 strong block).
pub type Lit = (usize, usize, usize);

struct Made {
    layout: IDWriteTextLayout,
    version: u32,
    width: f32,
    height: f32,
}

#[derive(Default)]
pub struct TextBox {
    pub ed: Editor,
    area: Rect,
    scroll: f32,
    made: Option<Made>,
    /// The caret is in the dark half of its blink.
    pub dark: bool,
    pub focused: bool,
    /// A box of the pronunciation panel has the keys.
    pub away: bool,
    /// A mouse selection is being dragged.
    pub dragging: bool,
    /// The next frame scrolls to the caret.
    follow_caret: bool,
    /// The x that Up and Down keep to.
    goal: Option<f32>,
    /// Font family, size and line height (a multiple of the size), from the settings.
    family: &'static str,
    size: f32,
    line: f32,
}

impl TextBox {
    /// Not on screen: no layout (it would go stale) and no place to click.
    pub fn hide(&mut self) {
        self.made = None;
        self.area = Rect::default();
        self.dragging = false;
    }

    /// The chosen font, size and line height; a change lays the text out again.
    pub fn look(&mut self, family: &'static str, size: f32, line: f32) {
        if self.family != family || self.size != size || self.line != line {
            (self.family, self.size, self.line) = (family, size, line);
            self.made = None;
            self.follow_caret = true;
        }
    }

    fn size(&self) -> f32 {
        if self.size > 0.0 { self.size } else { SIZE }
    }

    fn pitch(&self) -> f32 {
        self.size() * if self.line > 0.0 { self.line } else { LINES }
    }

    pub fn hidden(&self) -> bool {
        self.made.is_none()
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.area.contains(x, y)
    }

    /// The caret moved or the text changed by hand: it shows solid, in sight.
    pub fn touched(&mut self) {
        self.dark = false;
        self.follow_caret = true;
        self.goal = None;
    }

    /// Height of what can be seen of the text.
    fn view(&self) -> f32 {
        (self.area.bottom - self.area.top - 2.0 * INNER).max(0.0)
    }

    pub fn scroll_by(&mut self, points: f32) {
        let max = self.made.as_ref().map_or(0.0, |m| (m.height - self.view()).max(0.0));
        self.scroll = (self.scroll + points).clamp(0.0, max);
    }

    fn make(&mut self, g: &mut Gfx, width: f32) {
        if self.made.as_ref().is_some_and(|m| m.version == self.ed.version() && m.width == width) {
            return;
        }
        let wide: Vec<u16> = self.ed.text().encode_utf16().collect();
        let started = std::time::Instant::now();
        self.made = g.layout(&wide, width, self.family, self.size(), self.pitch()).map(|(layout, height)| Made { layout, version: self.ed.version(), width, height });
        let took = started.elapsed().as_millis();
        if took >= 50 {
            crate::buttons::note(&format!("layout {} units, {took} ms", wide.len()));
        }
    }

    /// Top left of UTF-16 unit `at` in the layout.
    fn point(&self, at: u32) -> (f32, f32) {
        let (mut x, mut y) = (0.0, 0.0);
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        if let Some(made) = &self.made {
            // a failed call leaves the corner
            let _ = unsafe { made.layout.HitTestTextPosition(at, false, &mut x, &mut y, &mut m) };
        }
        (x, y)
    }

    /// The byte place nearest to (x, y) of the layout.
    fn nearest(&self, x: f32, y: f32) -> usize {
        let Some(made) = &self.made else { return 0 };
        let (mut trailing, mut inside) = (windows::core::BOOL(0), windows::core::BOOL(0));
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        if unsafe { made.layout.HitTestPoint(x, y, &mut trailing, &mut inside, &mut m) }.is_err() {
            return 0;
        }
        let to = self.ed.place(m.textPosition);
        // the far side of a line end is the next line: a hit there stays before it
        if trailing.as_bool() && !self.ed.text()[to..].starts_with('\n') {
            self.ed.place(m.textPosition + m.length)
        } else {
            to
        }
    }

    /// The byte place under the window point.
    pub fn at(&self, x: f32, y: f32) -> usize {
        self.nearest(x - self.area.left - INNER, y - self.area.top - INNER + self.scroll)
    }

    /// Up or Down by `lines`.
    pub fn up_down(&mut self, lines: f32, keep: bool) {
        let (x, y) = self.point(self.ed.units(self.ed.caret()));
        let x = self.goal.unwrap_or(x);
        let to = self.nearest(x, (y + self.pitch() / 2.0 + lines * self.pitch()).max(0.0));
        self.ed.go(to, keep);
        self.touched();
        self.goal = Some(x);
    }

    pub fn page_lines(&self) -> f32 {
        (self.view() / self.pitch()).floor().max(1.0)
    }

    /// Home or End of the shown line.
    pub fn line_end(&mut self, end: bool, keep: bool) {
        let (_, y) = self.point(self.ed.units(self.ed.caret()));
        let to = self.nearest(if end { 100_000.0 } else { 0.0 }, y + self.pitch() / 2.0);
        self.ed.go(to, keep);
        self.touched();
    }

    /// Byte place of the first line on screen.
    pub fn first_seen(&self) -> usize {
        self.nearest(0.0, self.scroll + self.pitch() / 2.0)
    }

    /// Top and bottom in the layout of the bytes `from..to`.
    fn span(&self, from: usize, to: usize) -> (f32, f32) {
        (self.point(self.ed.units(from)).1, self.point(self.ed.units(to)).1 + self.pitch())
    }

    pub fn shows(&self, from: usize, to: usize) -> bool {
        let (a, b) = self.span(from, to);
        b > self.scroll && a < self.scroll + self.view()
    }

    /// A sentence has begun: it is kept a quarter of the way down. Text above that line is left alone, and the first one
    /// (or one after Previous / Next) only comes into view if it is not.
    pub fn follow(&mut self, from: usize, to: usize, first: bool) {
        let (a, b) = self.span(from, to);
        let line = self.scroll + self.view() * READ_LINE;
        let stay = if first { self.shows(from, to) } else { a <= line + 6.0 && b <= self.scroll + self.view() - 8.0 };
        if !stay {
            let to = a - self.view() * READ_LINE;
            self.scroll_by(to - self.scroll);
        }
    }

    /// The boxes of the bytes `from..to` on screen.
    fn boxes(&self, from: usize, to: usize) -> Vec<Rect> {
        let Some(made) = &self.made else { return Vec::new() };
        let (start, length) = (self.ed.units(from), self.ed.units(to).saturating_sub(self.ed.units(from)));
        if length == 0 {
            return Vec::new();
        }
        let mut n = 0;
        // without room for them the call only counts
        let _ = unsafe { made.layout.HitTestTextRange(start, length, 0.0, 0.0, None, &mut n) };
        let mut m = vec![DWRITE_HIT_TEST_METRICS::default(); n as usize];
        if unsafe { made.layout.HitTestTextRange(start, length, 0.0, 0.0, Some(&mut m), &mut n) }.is_err() {
            return Vec::new();
        }
        let (left, top) = (self.area.left + INNER, self.area.top + INNER - self.scroll);
        m.iter()
            .take(n as usize)
            .map(|m| Rect::new(left + m.left, top + m.top, left + m.left + m.width, top + m.top + m.height))
            .filter(|r| r.bottom > self.area.top && r.top < self.area.bottom)
            .collect()
    }

    pub fn paint(&mut self, g: &mut Gfx, area: Rect, lit: Option<Lit>) {
        self.area = area;
        let (size, pitch) = (self.size(), self.pitch());
        self.make(g, (area.right - area.left - 2.0 * INNER).max(40.0));
        g.round_rect(area, 8.0, GROUND);
        g.round_frame(area, 8.0, 2.0, EDGE);
        let (x, y) = self.point(self.ed.units(self.ed.caret()));
        if std::mem::take(&mut self.follow_caret) {
            let to = self.scroll.min(y).max(y + pitch - self.view());
            self.scroll_by(to - self.scroll);
        } else {
            // the window grew or the text got shorter
            self.scroll_by(0.0);
        }
        g.clip(Rect::new(area.left + 2.0, area.top + INNER, area.right - 2.0, area.bottom - INNER));
        let (a, b) = self.ed.selection();
        for r in self.boxes(a, b) {
            g.round_rect(r, 0.0, Color { a: 0.43, ..SELECTION });
        }
        if let Some((from, to, way)) = lit {
            for r in self.boxes(from, to) {
                if way == 1 {
                    g.round_rect(Rect::new(r.left, r.bottom - 3.0, r.right, r.bottom - 1.0), 0.0, LINK);
                } else {
                    g.round_rect(r, 2.0, Color { a: if way == 2 { 0.75 } else { 0.4 }, ..LINK });
                }
            }
        }
        let (left, top) = (area.left + INNER, area.top + INNER - self.scroll);
        if self.ed.text().is_empty() {
            g.text("Type or paste text here", Rect::new(left + 4.0, top, area.right - INNER, top + pitch), size, false, false, HINT);
        } else if let Some(made) = &self.made {
            g.draw_layout(&made.layout, left, top, TEXT);
        }
        if self.focused && !self.away && !self.dark {
            // about the letters: from the baseline of its line. `y` is not the line's top but the top of the letters' box,
            // which differs with the font, so it only tells which line
            let base = top + (y / pitch).round() * pitch + baseline(size, pitch);
            g.round_rect(Rect::new(left + x, base - 0.85 * size, left + x + 2.0, base + 0.15 * size), 0.0, CARET);
        }
        g.unclip();
    }
}
