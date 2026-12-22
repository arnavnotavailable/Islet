//! Travelling "hero" album art + travelling track title with deterministic
//! anchors matching `music.rs`, subtle mid-flight motion softness (never
//! washing out the cover art), and rotation support for compact track changes.

use super::content::BlurSlot;
use super::text::{Style, Text};
use super::{color, matrix, paint, Renderer};
use crate::features::media::Art;
use std::sync::Arc;
use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_numerics::{Matrix3x2, Vector2};

pub(crate) struct HeroTitle {
    pub visual: IDCompositionVisual3,
    surface: Option<IDCompositionSurface>,
    key: (String, bool, i32),
    scale: f32,
    shown: bool,
    blur: BlurSlot,
}

impl HeroTitle {
    pub fn new(dcomp: &IDCompositionDesktopDevice) -> Result<Self> {
        unsafe {
            let visual: IDCompositionVisual3 = dcomp.CreateVisual()?.cast()?;
            visual.SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)?;
            visual.SetOpacity2(0.0)?;
            Ok(HeroTitle {
                visual,
                surface: None,
                key: (String::new(), false, 0),
                scale: 0.0,
                shown: false,
                blur: BlurSlot::default(),
            })
        }
    }
}

pub(crate) struct Hero {
    pub frame: IDCompositionVisual3,
    clip: IDCompositionRectangleClip,
    image: IDCompositionVisual3,
    surface: Option<IDCompositionSurface>,
    art: Option<Arc<Art>>,
    full: f32,
    radius: f32,
    scale: f32,
    shown: bool,
    blur: BlurSlot,
}

impl Hero {
    pub fn new(dcomp: &IDCompositionDesktopDevice) -> Result<Self> {
        unsafe {
            let frame: IDCompositionVisual3 = dcomp.CreateVisual()?.cast()?;
            let image: IDCompositionVisual3 = dcomp.CreateVisual()?.cast()?;
            image.SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)?;
            frame.AddVisual(&image, false, None)?;
            let clip = dcomp.CreateRectangleClip()?;
            frame.SetClip(&clip)?;
            frame.SetOpacity2(0.0)?;
            Ok(Hero {
                frame,
                clip,
                image,
                surface: None,
                art: None,
                full: 86.0,
                radius: 20.0,
                scale: 0.0,
                shown: false,
                blur: BlurSlot::default(),
            })
        }
    }
}

/// Deterministic expanded title anchor `(x_from_center, y, max_w)` matching `music::draw_player`.
pub fn expanded_title_anchor(bulk: bool) -> (f32, f32, f32) {
    if bulk {
        // ew=680, pad_x=22, art_s=86, gap=14 => x=-340+22+100=-218, sy=79, ty=79+23=102, mw=194
        (-218.0, 102.0, 194.0)
    } else {
        // ew=480, pad_x=18, art_s=72, gap=14 => x=-240+18+86=-136, sy=66, ty=66+16=82, mw=334
        (-136.0, 82.0, 334.0)
    }
}

/// Deterministic expanded art anchor relative to canvas center, matching `draft.html`.
pub fn expanded_art_anchor(bulk: bool) -> (f32, f32, f32, f32) {
    // Bulk OFF: (158, 66) in 760px canvas => x = 158 - 380 = -222, y = 66, size = 72, rad = 18
    // Bulk ON:  (62, 79)  in 760px canvas => x = 62 - 380 = -318,  y = 79, size = 86, rad = 20
    if bulk {
        (-318.0, 79.0, 86.0, 20.0)
    } else {
        (-222.0, 66.0, 72.0, 18.0)
    }
}

impl Renderer {
    pub fn hero_art(&mut self, art: Option<&Arc<Art>>, full: f32, radius: f32) -> Result<()> {
        let same = match (&self.hero.art, art) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same
            && self.hero.full == full
            && self.hero.scale == self.scale
            && self.hero.surface.is_some()
        {
            return Ok(());
        }
        self.hero.art = art.cloned();
        self.hero.full = full;
        self.hero.radius = radius;
        self.hero.scale = self.scale;
        let px = (full * self.scale).round().max(1.0) as u32;
        let surface = self.new_surface(px, px)?;
        let s = self.scale;
        let a = self.hero.art.clone();
        let brush = self.brush.clone();
        paint(&surface, |dc, off| unsafe {
            dc.SetTransform(&matrix(s, s, off.x as f32, off.y as f32));
            dc.Clear(Some(&super::color::CLEAR));
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: 0.0, top: 0.0, right: full, bottom: full },
                radiusX: radius,
                radiusY: radius,
            };
            match &a {
                Some(a) => {
                    let props = D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        ..Default::default()
                    };
                    let bmp = dc.CreateBitmap(
                        D2D_SIZE_U { width: a.w, height: a.h },
                        Some(a.px.as_ptr() as *const _),
                        a.w * 4,
                        &props,
                    )?;
                    let bp = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    };
                    let bb = dc.CreateBitmapBrush(&bmp, Some(&bp), None)?;
                    bb.SetTransform(&matrix(full / a.w as f32, full / a.h as f32, 0.0, 0.0));
                    dc.FillRoundedRectangle(&rr, &bb);
                }
                None => {
                    brush.SetColor(&super::color::SURFACE_2);
                    dc.FillRoundedRectangle(&rr, &brush);
                }
            }
            // Quiet hairline rim around cover art.
            brush.SetColor(&super::color::HAIRLINE_BRIGHT);
            dc.DrawRoundedRectangle(&rr, &brush, 1.0, None);
            Ok(())
        })?;
        unsafe { self.hero.image.SetContent(&surface)? };
        self.hero.surface = Some(surface);
        Ok(())
    }

    /// Applies Gaussian blur directly to the leaf `hero.image` visual (which owns
    /// `SetContent`), never onto the clipped parent container `hero.frame`.
    pub fn hero_blur(&mut self, sigma: f32) -> Result<()> {
        let dcomp = self.dcomp.clone();
        let v = self.hero.image.clone();
        self.hero.blur.apply(&dcomp, &v, sigma * self.scale)
    }

    /// Places the hero at (`x` from canvas center, `y`) with `size`, `radius`,
    /// `opacity`, and optional rotation angle (degrees, used for compact track spin).
    pub fn hero_place(
        &mut self,
        x: f32,
        y: f32,
        size: f32,
        radius: f32,
        opacity: f32,
        angle_deg: f32,
    ) -> Result<()> {
        let s = self.scale;
        let h = &mut self.hero;
        unsafe {
            if opacity <= 0.001 {
                if h.shown {
                    h.frame.SetOpacity2(0.0)?;
                    h.shown = false;
                }
                return Ok(());
            }
            h.shown = true;
            let px = (self.canvas.0 / 2) as f32 + x * s;
            let py = y * s;
            let k = size / h.full;
            let img2: &IDCompositionVisual2 = &h.image;
            if angle_deg.abs() < 0.05 {
                img2.SetTransform2(&matrix(k, k, px, py))?;
            } else {
                let rad = angle_deg.to_radians();
                let (sn, cs) = rad.sin_cos();
                let half = h.full * s * 0.5;
                let cx = px + size * s * 0.5;
                let cy = py + size * s * 0.5;
                let m = Matrix3x2 {
                    M11: k * cs,
                    M12: k * sn,
                    M21: -k * sn,
                    M22: k * cs,
                    M31: cx - k * (half * cs - half * sn),
                    M32: cy - k * (half * sn + half * cs),
                };
                img2.SetTransform2(&m)?;
            }
            let c = &h.clip;
            c.SetLeft2(px)?;
            c.SetTop2(py)?;
            c.SetRight2(px + size * s)?;
            c.SetBottom2(py + size * s)?;
            let r = if (size - h.full).abs() < 0.5 && angle_deg.abs() < 0.05 {
                0.0
            } else {
                radius * s
            };
            for f in [
                IDCompositionRectangleClip::SetTopLeftRadiusX2,
                IDCompositionRectangleClip::SetTopLeftRadiusY2,
                IDCompositionRectangleClip::SetTopRightRadiusX2,
                IDCompositionRectangleClip::SetTopRightRadiusY2,
                IDCompositionRectangleClip::SetBottomLeftRadiusX2,
                IDCompositionRectangleClip::SetBottomLeftRadiusY2,
                IDCompositionRectangleClip::SetBottomRightRadiusX2,
                IDCompositionRectangleClip::SetBottomRightRadiusY2,
            ] {
                f(c, r)?;
            }
            h.frame.SetOpacity2(opacity.min(1.0))?;
        }
        Ok(())
    }

    pub fn hero_title_set(
        &mut self,
        text: &mut Text,
        title: &str,
        bulk: bool,
        max_w: f32,
    ) -> Result<()> {
        let key = (title.to_string(), bulk, max_w.round() as i32);
        if self.hero_title.key == key
            && self.hero_title.scale == self.scale
            && self.hero_title.surface.is_some()
        {
            return Ok(());
        }
        self.hero_title.key = key;
        self.hero_title.scale = self.scale;
        let h_log = if bulk { 26.0 } else { 24.0 };
        let pw = (max_w * self.scale).ceil().max(1.0) as u32;
        let ph = (h_log * self.scale).ceil().max(1.0) as u32;
        let surface = self.new_surface(pw, ph)?;
        let s = self.scale;
        let brush = self.brush.clone();
        let style = if bulk { Style::TitleBulk } else { Style::Title };
        let layout = text.layout_trimmed(title, style, max_w).ok();
        paint(&surface, |dc, off| unsafe {
            dc.SetTransform(&matrix(s, s, off.x as f32, off.y as f32));
            dc.Clear(Some(&color::CLEAR));
            if let Some(l) = &layout {
                brush.SetColor(&color::TEXT_1);
                dc.DrawTextLayout(Vector2 { X: 0.0, Y: 0.0 }, l, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            }
            Ok(())
        })?;
        unsafe { self.hero_title.visual.SetContent(&surface)? };
        self.hero_title.surface = Some(surface);
        Ok(())
    }

    pub fn hero_title_place(&mut self, x: f32, y: f32, scale_k: f32, opacity: f32) -> Result<()> {
        let s = self.scale;
        let ht = &mut self.hero_title;
        unsafe {
            if opacity <= 0.002 {
                if ht.shown {
                    ht.visual.SetOpacity2(0.0)?;
                    ht.shown = false;
                }
                return Ok(());
            }
            ht.shown = true;
            let px = (self.canvas.0 / 2) as f32 + x * s;
            let py = y * s;
            let v2: &IDCompositionVisual2 = &ht.visual;
            v2.SetTransform2(&matrix(scale_k, scale_k, px, py))?;
            ht.visual.SetOpacity2(opacity.clamp(0.0, 1.0))?;
        }
        Ok(())
    }

    pub fn hero_title_blur(&mut self, sigma: f32) -> Result<()> {
        let dcomp = self.dcomp.clone();
        let v = self.hero_title.visual.clone();
        self.hero_title.blur.apply(&dcomp, &v, sigma * self.scale)
    }
}
