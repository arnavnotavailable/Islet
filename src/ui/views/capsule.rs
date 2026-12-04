//! The resting capsule's content: a glyph on each side of the camera area.
//!
//! One activity fills both sides (music: art + bars). With two concurrent
//! activities the capsule splits: the primary's left glyph and the
//! secondary's badge on the right. Privacy dots sit beside the right glyph.

use crate::features::media::Art;
use crate::render::color;
use crate::render::icons::{self, Icon};
use crate::render::text::Style;
use crate::ui::views::player::draw_art;
use crate::ui::{DrawCx, LayerDef, View};
use std::sync::Arc;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::Vector2;

#[derive(Clone)]
pub enum Glyph {
    None,
    Art(Option<Arc<Art>>),
    /// Audio bars, animated by composition.
    Bars,
    Icon(Icon, D2D1_COLOR_F),
    Text(String, D2D1_COLOR_F),
    IconText(Icon, String, D2D1_COLOR_F),
    Battery { pct: u8, charging: bool, color: D2D1_COLOR_F },
    /// Small ring gauge (0..1).
    Ring(f32, D2D1_COLOR_F),
    /// Ring gauge followed by its percentage.
    RingText(f32, D2D1_COLOR_F),
    /// Album art with the audio bars beside it (music sharing the capsule).
    ArtBars(Option<Arc<Art>>),
    /// Googly eyes that follow the pointer (`[appearance] googly_eyes`).
    Eyes,
}

impl PartialEq for Glyph {
    fn eq(&self, o: &Self) -> bool {
        use Glyph::*;
        let c = |a: &D2D1_COLOR_F, b: &D2D1_COLOR_F| a.r == b.r && a.g == b.g && a.b == b.b && a.a == b.a;
        match (self, o) {
            (None, None) | (Bars, Bars) | (Eyes, Eyes) => true,
            (Art(a), Art(b)) => match (a, b) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (Option::None, Option::None) => true,
                _ => false,
            },
            (Icon(a, x), Icon(b, y)) => a == b && c(x, y),
            (Text(a, x), Text(b, y)) => a == b && c(x, y),
            (IconText(i, a, x), IconText(j, b, y)) => i == j && a == b && c(x, y),
            (Battery { pct: a, charging: x, color: p }, Battery { pct: b, charging: y, color: q }) => a == b && x == y && c(p, q),
            (Ring(a, x), Ring(b, y)) | (RingText(a, x), RingText(b, y)) => (a * 100.0).round() == (b * 100.0).round() && c(x, y),
            (ArtBars(a), ArtBars(b)) => match (a, b) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (Option::None, Option::None) => true,
                _ => false,
            },
            _ => false,
        }
    }
}

const DIGIT_W: f32 = 7.4;
const ART_BARS_GAP: f32 = 11.0;
/// The capsule's waveform: four slim bars.
const WAVE_W: f32 = 17.0;
const WAVE_BARS: usize = 4;

fn pct_text(f: f32) -> String {
    format!("{}%", (f * 100.0).round() as u32)
}

impl Glyph {
    /// Approximate width in logical px (mono digits are fixed-width).
    fn width(&self) -> f32 {
        match self {
            Glyph::None => 0.0,
            Glyph::Art(_) => 22.0,
            Glyph::Bars => WAVE_W,
            Glyph::Icon(..) => 16.0,
            Glyph::Text(s, _) => s.chars().count() as f32 * DIGIT_W,
            Glyph::IconText(_, s, _) => 20.0 + s.chars().count() as f32 * DIGIT_W,
            Glyph::Battery { pct, .. } => 30.0 + pct.to_string().len() as f32 * DIGIT_W + DIGIT_W,
            Glyph::Ring(..) => 16.0,
            Glyph::RingText(f, _) => 21.0 + pct_text(*f).chars().count() as f32 * DIGIT_W,
            Glyph::ArtBars(_) => 22.0 + ART_BARS_GAP + WAVE_W,
            Glyph::Eyes => EYES_W,
        }
    }
}

#[derive(Clone)]
pub struct Capsule {
    pub left: Glyph,
    pub right: Glyph,
    pub mic: bool,
    pub cam: bool,
    pub idle_w: f32,
    pub idle_h: f32,
    /// Bar colour (album-art tint while music plays).
    pub bar_color: D2D1_COLOR_F,
    /// Where the eyes look: pupil offset, each axis -1..=1.
    pub gaze: (f32, f32),
    /// Eyelids, 0 open .. 1 shut.
    pub blink: f32,
}

/// Gaze and blink change every few frames; they aren't a new capsule (that
/// would morph it), only a redraw.
impl PartialEq for Capsule {
    fn eq(&self, o: &Self) -> bool {
        self.left == o.left
            && self.right == o.right
            && self.mic == o.mic
            && self.cam == o.cam
            && self.idle_w == o.idle_w
            && self.idle_h == o.idle_h
            && self.bar_color == o.bar_color
    }
}

const EYE_RX: f32 = 5.2;
const EYE_RY: f32 = 6.2;
const EYE_GAP: f32 = 2.2;
const EYES_W: f32 = EYE_RX * 4.0 + EYE_GAP;
/// How far a pupil travels from the middle of its eye.
const PUPIL_REACH: (f32, f32) = (2.1, 2.5);

/// Two eyes, `x` the left edge, looking along `gaze`.
fn draw_eyes(cx: &mut DrawCx, x: f32, cy: f32, gaze: (f32, f32), blink: f32) {
    let b = &cx.r.brush;
    let open = (1.0 - blink).clamp(0.08, 1.0);
    for i in 0..2 {
        let ex = x + EYE_RX + i as f32 * (EYE_RX * 2.0 + EYE_GAP);
        unsafe {
            // A soft blue-white eye, shrinking vertically as it blinks.
            b.SetColor(&D2D1_COLOR_F { r: 0.91, g: 0.95, b: 1.0, a: 1.0 });
            cx.dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: ex, Y: cy }, radiusX: EYE_RX, radiusY: EYE_RY * open }, b);
            if open < 0.35 {
                continue;
            }
            let (px, py) = (ex + gaze.0 * PUPIL_REACH.0, cy + gaze.1 * PUPIL_REACH.1 * open);
            b.SetColor(&D2D1_COLOR_F { r: 0.11, g: 0.23, b: 0.42, a: 1.0 });
            cx.dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: px, Y: py }, radiusX: 2.9, radiusY: 3.2 * open }, b);
            b.SetColor(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.9 });
            cx.dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: px - 1.0, Y: py - 1.2 * open }, radiusX: 0.9, radiusY: 0.9 * open }, b);
        }
    }
}

const EDGE: f32 = 14.0;
const DOT: f32 = 6.0;
const DOT_GAP: f32 = 5.0;

impl Capsule {
    pub fn empty(idle_w: f32, idle_h: f32) -> Self {
        Capsule { left: Glyph::None, right: Glyph::None, mic: false, cam: false, idle_w, idle_h, bar_color: color::ACCENT, gaze: (0.0, 0.0), blink: 0.0 }
    }

    pub fn is_empty(&self) -> bool {
        self.left == Glyph::None && self.right == Glyph::None && !self.mic && !self.cam
    }

    /// The middle of the eyes in capsule coordinates, if it shows them.
    pub fn eyes_at(&self) -> Option<(f32, f32)> {
        let (w, h) = self.size();
        if self.right == Glyph::Eyes {
            Some((w - EDGE - EYES_W * 0.5, h * 0.5))
        } else if self.left == Glyph::Eyes {
            Some((EDGE + EYES_W * 0.5, h * 0.5))
        } else {
            None
        }
    }

    fn dots(&self) -> usize {
        self.mic as usize + self.cam as usize
    }

    fn right_w(&self) -> f32 {
        let d = self.dots() as f32;
        let gap = if self.right != Glyph::None && d > 0.0 { DOT_GAP + 2.0 } else { 0.0 };
        self.right.width() + d * DOT + (d - 1.0).max(0.0) * DOT_GAP + gap
    }
}

fn draw_glyph(cx: &mut DrawCx, g: &Glyph, x: f32, cy: f32) -> Result<()> {
    let b = &cx.r.brush;
    match g {
        // The eyes need the gaze: Capsule::draw draws them.
        Glyph::None | Glyph::Bars | Glyph::Eyes => {}
        Glyph::Ring(f, c) => crate::ui::views::claude::ring(cx, x + 8.0, cy, 6.5, 2.4, *f, *c)?,
        Glyph::RingText(f, c) => {
            crate::ui::views::claude::ring(cx, x + 8.0, cy, 6.5, 2.4, *f, *c)?;
            let l = cx.text.layout(&pct_text(*f), Style::Mono, 60.0)?;
            unsafe {
                b.SetColor(&color::TEXT);
                cx.dc.DrawTextLayout(Vector2 { X: x + 21.0, Y: cy - 7.5 }, &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        // The bars are composition visuals placed by bars().
        Glyph::ArtBars(a) => draw_art(cx, a.as_deref(), x, cy - 11.0, 22.0, 11.0)?,
        // Round in the capsule.
        Glyph::Art(a) => draw_art(cx, a.as_deref(), x, cy - 11.0, 22.0, 11.0)?,
        Glyph::Icon(i, c) => {
            unsafe { b.SetColor(c) };
            icons::draw(cx.dc, &cx.r.factory, &cx.r.stroke, b, *i, x, cy - 8.0, 16.0)?;
        }
        Glyph::Text(s, c) => {
            let l = cx.text.layout(s, Style::Mono, 120.0)?;
            unsafe {
                b.SetColor(c);
                cx.dc.DrawTextLayout(Vector2 { X: x, Y: cy - 7.5 }, &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Glyph::IconText(i, s, c) => {
            unsafe { b.SetColor(&color::TEXT_2) };
            icons::draw(cx.dc, &cx.r.factory, &cx.r.stroke, b, *i, x, cy - 8.0, 16.0)?;
            let l = cx.text.layout(s, Style::Mono, 120.0)?;
            unsafe {
                b.SetColor(c);
                cx.dc.DrawTextLayout(Vector2 { X: x + 20.0, Y: cy - 7.5 }, &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Glyph::Battery { pct, charging, color: c } => {
            icons::battery(cx.dc, &cx.r.factory, b, x, cy - 6.0, *pct, *charging, *c)?;
            let l = cx.text.layout(&format!("{pct}%"), Style::Mono, 120.0)?;
            unsafe {
                b.SetColor(c);
                cx.dc.DrawTextLayout(Vector2 { X: x + 31.0, Y: cy - 7.5 }, &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
    }
    Ok(())
}

impl View for Capsule {
    fn size(&self) -> (f32, f32) {
        if self.is_empty() {
            return (self.idle_w, self.idle_h);
        }
        // Symmetric around the camera area, sized for the wider side.
        let side = self.left.width().max(self.right_w());
        (self.idle_w + 2.0 * (side + 10.0), self.idle_h)
    }

    fn layers(&self) -> Vec<LayerDef> {
        let (w, h) = self.size();
        vec![LayerDef::new(0.0, 0.0, w, h, false)]
    }

    fn draw(&mut self, cx: &mut DrawCx, _i: usize) -> Result<()> {
        let (w, h) = self.size();
        let cy = h * 0.5;
        draw_glyph(cx, &self.left, EDGE, cy)?;
        let rw = self.right.width();
        draw_glyph(cx, &self.right, w - EDGE - rw, cy)?;
        if self.left == Glyph::Eyes {
            draw_eyes(cx, EDGE, cy, self.gaze, self.blink);
        }
        if self.right == Glyph::Eyes {
            draw_eyes(cx, w - EDGE - rw, cy, self.gaze, self.blink);
        }
        // Privacy dots: microphone orange, camera green.
        let mut x = w - EDGE - self.right_w();
        let b = &cx.r.brush;
        for (on, c) in [(self.mic, color::ACCENT), (self.cam, color::OK)] {
            if on {
                unsafe {
                    b.SetColor(&c);
                    let e = D2D1_ELLIPSE { point: Vector2 { X: x + DOT * 0.5, Y: cy }, radiusX: DOT * 0.5, radiusY: DOT * 0.5 };
                    cx.dc.FillEllipse(&e, b);
                }
                x += DOT + DOT_GAP;
            }
        }
        Ok(())
    }

    fn bar_color(&self) -> D2D1_COLOR_F {
        self.bar_color
    }

    fn bars(&self) -> Option<(usize, [f32; 4])> {
        let (w, h) = self.size();
        let bh = (h - 14.0).clamp(10.0, 18.0);
        if matches!(self.left, Glyph::ArtBars(_)) {
            return Some((WAVE_BARS, [EDGE + 22.0 + ART_BARS_GAP, (h - bh) * 0.5, WAVE_W, bh]));
        }
        if self.right != Glyph::Bars {
            return None;
        }
        Some((WAVE_BARS, [w - EDGE - WAVE_W, (h - bh) * 0.5, WAVE_W, bh]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaze_and_blink_are_not_a_new_capsule() {
        let mut a = Capsule::empty(170.0, 32.0);
        a.right = Glyph::Eyes;
        let mut b = a.clone();
        b.gaze = (0.7, -0.3);
        b.blink = 0.5;
        assert!(a == b);
        b.right = Glyph::None;
        assert!(a != b);
    }

    #[test]
    fn eyes_sit_on_their_side() {
        let mut c = Capsule::empty(170.0, 32.0);
        assert_eq!(c.eyes_at(), None);
        c.right = Glyph::Eyes;
        let (w, h) = c.size();
        let (x, y) = c.eyes_at().unwrap();
        assert!(x > w * 0.5 && y == h * 0.5);
        c.right = Glyph::None;
        c.left = Glyph::Eyes;
        assert!(c.eyes_at().unwrap().0 < w * 0.5);
    }
}
