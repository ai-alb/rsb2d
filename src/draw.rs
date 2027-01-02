//! Direct2D / DirectWrite drawing in points (DIPs). The frames go through a flip swap chain shown by DirectComposition.
//! Everything made from the device is re-created after a loss.

use std::collections::HashMap;

use windows::core::{w, Interface, Result, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::DirectComposition::{DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;
use windows::Win32::Graphics::Dxgi::*;
use windows_numerics::{Matrix3x2, Vector2};

use crate::gpu::{bitmap, d3d, swap_chain};
use crate::icons::Seg;

pub type Color = D2D1_COLOR_F;

pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
    D2D1_COLOR_F { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub fn new(left: f32, top: f32, right: f32, bottom: f32) -> Rect {
        Rect { left, top, right, bottom }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.left, top: self.top, right: self.right, bottom: self.bottom }
    }
}

const BUFFERS: u32 = 2;

struct Target {
    dc: ID2D1DeviceContext,
    /// `dc` seen as a plain render target: what all the drawing uses.
    rt: ID2D1RenderTarget,
    swap: IDXGISwapChain1,
    /// Back buffer of `swap`; None only while it is resized.
    back: Option<ID2D1Bitmap1>,
    /// Keeps the swap chain on the window.
    _composition: (IDCompositionDevice, IDCompositionTarget, IDCompositionVisual),
    brush: ID2D1SolidColorBrush,
    size: (u32, u32),
    scale: f32,
}

pub struct Gfx {
    devices: ID2D1Factory1,
    write: IDWriteFactory,
    fonts: HashMap<(u32, bool, bool), IDWriteTextFormat>,
    /// `devices` seen as the first factory: makes the icon shapes.
    plain: ID2D1Factory,
    /// Round ends and corners of the icon lines.
    round: ID2D1StrokeStyle,
    /// The icons made so far, by the address of their segments.
    shapes: HashMap<usize, ID2D1PathGeometry>,
    /// Where this frame has something with a tooltip, and its words.
    tips: Vec<(Rect, String)>,
    target: Option<Target>,
    /// Why the last target could not be made.
    pub failed: Option<String>,
}

/// How far below a line's top its baseline is in `Gfx::layout`. By Segoe UI (the other fonts are near enough): 1.08 of the
/// size above the baseline, 1.33 in all.
pub fn baseline(size: f32, pitch: f32) -> f32 {
    (pitch - 1.33 * size) / 2.0 + 1.08 * size
}

impl Gfx {
    pub fn new() -> Result<Gfx> {
        unsafe {
            let devices: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let plain: ID2D1Factory = devices.cast()?;
            let caps = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                dashStyle: D2D1_DASH_STYLE_SOLID,
                dashOffset: 0.0,
            };
            let round = plain.CreateStrokeStyle(&caps, None)?;
            Ok(Gfx { devices, write, fonts: HashMap::new(), plain, round, shapes: HashMap::new(), tips: Vec::new(), target: None, failed: None })
        }
    }

    fn create(&self, hwnd: HWND, size: (u32, u32), scale: f32) -> Result<Target> {
        let device = d3d(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| d3d(D3D_DRIVER_TYPE_WARP))?;
        let dxgi: IDXGIDevice = device.cast()?;
        let swap = swap_chain(&device, size, BUFFERS)?;
        unsafe {
            let dc = self.devices.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let back = bitmap(&dc, &swap, scale)?;
            dc.SetDpi(96.0 * scale, 96.0 * scale);
            let composition: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let tree = composition.CreateTargetForHwnd(hwnd, true)?;
            let visual = composition.CreateVisual()?;
            visual.SetContent(&swap)?;
            tree.SetRoot(&visual)?;
            composition.Commit()?;
            let rt: ID2D1RenderTarget = dc.cast()?;
            let brush = rt.CreateSolidColorBrush(&rgb(255, 255, 255), None)?;
            Ok(Target { dc, rt, swap, back: Some(back), _composition: (composition, tree, visual), brush, size, scale })
        }
    }

    /// Makes the target for this window size (pixels) and scale and starts a frame. False = nothing can be drawn now.
    pub fn begin(&mut self, hwnd: HWND, size: (u32, u32), scale: f32, ground: Color) -> bool {
        if size.0 == 0 || size.1 == 0 {
            return false;
        }
        if self.target.is_none() {
            match self.create(hwnd, size, scale) {
                Ok(target) => self.target = Some(target),
                Err(e) => self.failed = Some(e.to_string()),
            }
        }
        let Some(t) = self.target.as_mut() else { return false };
        if t.size != size || t.scale != scale {
            // the buffers can only be resized once nothing holds them
            t.back = None;
            let resized = unsafe {
                t.dc.SetTarget(None::<&ID2D1Image>);
                t.swap.ResizeBuffers(BUFFERS, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)).and_then(|()| bitmap(&t.dc, &t.swap, scale))
            };
            let Ok(back) = resized else {
                self.target = None;
                return false;
            };
            unsafe { t.dc.SetDpi(96.0 * scale, 96.0 * scale) };
            t.back = Some(back);
            t.size = size;
            t.scale = scale;
        }
        let Some(back) = t.back.as_ref() else { return false };
        unsafe {
            t.dc.SetTarget(back);
            t.rt.BeginDraw();
            t.rt.Clear(Some(&ground));
        }
        self.tips.clear();
        true
    }

    /// Shows the frame. False = the device was lost: draw again.
    pub fn end(&mut self) -> bool {
        let Some(t) = self.target.as_ref() else { return true };
        let drawn = unsafe { t.rt.EndDraw(None, None) }.is_ok();
        let shown = drawn && unsafe { t.swap.Present(1, DXGI_PRESENT(0)) }.is_ok();
        if !shown {
            self.target = None;
        }
        shown
    }

    fn brush(&self, c: Color) -> Option<(&ID2D1RenderTarget, &ID2D1SolidColorBrush)> {
        let t = self.target.as_ref()?;
        unsafe { t.brush.SetColor(&c) };
        Some((&t.rt, &t.brush))
    }

    pub fn round_rect(&self, r: Rect, radius: f32, c: Color) {
        let Some((rt, b)) = self.brush(c) else { return };
        unsafe { rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, b) };
    }

    /// Outline of a rounded box, inside `r`.
    pub fn round_frame(&self, r: Rect, radius: f32, width: f32, c: Color) {
        let Some((rt, b)) = self.brush(c) else { return };
        let h = width / 2.0;
        let rect = Rect::new(r.left + h, r.top + h, r.right - h, r.bottom - h).d2d();
        unsafe { rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: radius, radiusY: radius }, b, width, None) };
    }

    pub fn circle(&self, x: f32, y: f32, radius: f32, c: Color) {
        let Some((rt, b)) = self.brush(c) else { return };
        unsafe { rt.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: radius, radiusY: radius }, b) };
    }

    fn font(&mut self, size: f32, bold: bool, centre: bool) -> Option<IDWriteTextFormat> {
        let key = ((size * 10.0) as u32, bold, centre);
        if let Some(f) = self.fonts.get(&key) {
            return Some(f.clone());
        }
        let weight = if bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let align = if centre { DWRITE_TEXT_ALIGNMENT_CENTER } else { DWRITE_TEXT_ALIGNMENT_LEADING };
        unsafe {
            let f = self.write.CreateTextFormat(w!("Segoe UI"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us")).ok()?;
            f.SetTextAlignment(align).ok()?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER).ok()?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
            self.fonts.insert(key, f.clone());
            Some(f)
        }
    }

    /// One line of text, centred vertically in `r`, cut at its edges.
    pub fn text(&mut self, s: &str, r: Rect, size: f32, bold: bool, centre: bool, c: Color) {
        let Some(f) = self.font(size, bold, centre) else { return };
        let wide: Vec<u16> = s.encode_utf16().collect();
        let Some((rt, b)) = self.brush(c) else { return };
        unsafe { rt.DrawText(&wide, &f, &r.d2d(), b, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL) };
    }

    /// Text wrapped to `width`, whole (a word longer than a line breaks anywhere). Gives its height.
    pub fn wrapped(&mut self, s: &str, left: f32, top: f32, width: f32, size: f32, c: Color) -> f32 {
        let Some(format) = self.font(size, false, false) else { return 0.0 };
        let wide: Vec<u16> = s.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        let layout = unsafe {
            let Ok(layout) = self.write.CreateTextLayout(&wide, &format, width.max(40.0), 10_000.0) else { return 0.0 };
            if layout.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK).is_err() || layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR).is_err() || layout.GetMetrics(&mut m).is_err() {
                return 0.0;
            }
            layout
        };
        if let Some((rt, b)) = self.brush(c) {
            unsafe { rt.DrawTextLayout(Vector2 { X: left, Y: top }, &layout, b, D2D1_DRAW_TEXT_OPTIONS_NONE) };
        }
        m.height
    }

    /// Width of one line of `s`.
    pub fn width(&mut self, s: &str, size: f32) -> f32 {
        let Some(format) = self.font(size, false, false) else { return 0.0 };
        let wide: Vec<u16> = s.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let Ok(layout) = self.write.CreateTextLayout(&wide, &format, 10_000.0, 100.0) else { return 0.0 };
            if layout.GetMetrics(&mut m).is_err() {
                return 0.0;
            }
        }
        m.widthIncludingTrailingWhitespace
    }

    fn shape(&self, segs: &[Seg]) -> Result<ID2D1PathGeometry> {
        let point = |x: f32, y: f32| Vector2 { X: x, Y: y };
        unsafe {
            let shape = self.plain.CreatePathGeometry()?;
            let sink = shape.Open()?;
            let mut open = false;
            for seg in segs {
                match *seg {
                    Seg::M(x, y) => {
                        if open {
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        }
                        sink.BeginFigure(point(x, y), D2D1_FIGURE_BEGIN_HOLLOW);
                        open = true;
                    }
                    Seg::L(x, y) if open => sink.AddLine(point(x, y)),
                    Seg::C(a, b, c, d, x, y) if open => sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: point(a, b), point2: point(c, d), point3: point(x, y) }),
                    _ => {}
                }
            }
            if open {
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
            }
            sink.Close()?;
            Ok(shape)
        }
    }

    /// An icon of `icons.rs`, `size` points wide, in the middle of `r`.
    pub fn icon(&mut self, segs: &'static [Seg], r: Rect, size: f32, c: Color) {
        let key = segs.as_ptr() as usize;
        if !self.shapes.contains_key(&key) {
            let Ok(shape) = self.shape(segs) else { return };
            self.shapes.insert(key, shape);
        }
        let Some(shape) = self.shapes.get(&key) else { return };
        let Some((rt, b)) = self.brush(c) else { return };
        let s = size / 24.0;
        let to = Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: (r.left + r.right - size) / 2.0, M32: (r.top + r.bottom - size) / 2.0 };
        let back = Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: 0.0 };
        unsafe {
            rt.SetTransform(&to);
            rt.DrawGeometry(shape, b, 2.0, &self.round);
            rt.SetTransform(&back);
        }
    }

    /// `r` of this frame shows `words` while the pointer rests on it.
    pub fn tip(&mut self, r: Rect, words: impl Into<String>) {
        self.tips.push((r, words.into()));
    }

    pub fn tip_at(&self, at: (f32, f32)) -> Option<&(Rect, String)> {
        self.tips.iter().find(|(r, _)| r.contains(at.0, at.1))
    }

    /// A wrapped layout of a whole text with lines `pitch` apart, and its height.
    pub fn layout(&self, wide: &[u16], width: f32, family: &str, size: f32, pitch: f32) -> Option<(IDWriteTextLayout, f32)> {
        let family: Vec<u16> = family.encode_utf16().chain(Some(0)).collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let format = self.write.CreateTextFormat(PCWSTR(family.as_ptr()), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us")).ok()?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK).ok()?;
            format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, pitch, baseline(size, pitch)).ok()?;
            let layout = self.write.CreateTextLayout(wide, &format, width, 10_000.0).ok()?;
            layout.GetMetrics(&mut m).ok()?;
            Some((layout, m.height))
        }
    }

    pub fn draw_layout(&self, layout: &IDWriteTextLayout, left: f32, top: f32, c: Color) {
        let Some((rt, b)) = self.brush(c) else { return };
        unsafe { rt.DrawTextLayout(Vector2 { X: left, Y: top }, layout, b, D2D1_DRAW_TEXT_OPTIONS_NONE) };
    }

    /// What is drawn until `unclip` is cut to `r`.
    pub fn clip(&self, r: Rect) {
        if let Some(t) = self.target.as_ref() {
            unsafe { t.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) };
        }
    }

    pub fn unclip(&self) {
        if let Some(t) = self.target.as_ref() {
            unsafe { t.rt.PopAxisAlignedClip() };
        }
    }
}
