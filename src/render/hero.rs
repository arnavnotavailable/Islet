//! The "hero" album art: one composition visual that carries the cover
//! between the resting capsule (small, round) and the open player (large,
//! rounded square). The art is rasterized once at full size with antialiased
//! corners; each frame only sets a scale, an offset and a rounded clip.

use super::{matrix, paint, Renderer};
use crate::features::media::Art;
use std::sync::Arc;
use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

pub(crate) struct Hero {
    /// Clips (rounded) and fades; in canvas pixels.
    pub frame: IDCompositionVisual3,
    clip: IDCompositionRectangleClip,
    /// Holds the art surface and is scaled into place.
    image: IDCompositionVisual2,
    surface: Option<IDCompositionSurface>,
    art: Option<Arc<Art>>,
    /// Full size in logical px and its corner radius.
    full: f32,
    radius: f32,
    scale: f32,
    shown: bool,
    blur: Option<IDCompositionGaussianBlurEffect>,
}

impl Hero {
    pub fn new(dcomp: &IDCompositionDesktopDevice) -> Result<Self> {
        unsafe {
            let frame: IDCompositionVisual3 = dcomp.CreateVisual()?.cast()?;
            let image = dcomp.CreateVisual()?;
            image.SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)?;
            frame.AddVisual(&image, false, None)?;
            let clip = dcomp.CreateRectangleClip()?;
            frame.SetClip(&clip)?;
            frame.SetOpacity2(0.0)?;
            Ok(Hero { frame, clip, image, surface: None, art: None, full: 66.0, radius: 14.0, scale: 0.0, shown: false, blur: None })
        }
    }
}

impl Renderer {
    /// Sets the hero's art and its full size / corner radius (logical px).
    pub fn hero_art(&mut self, art: Option<&Arc<Art>>, full: f32, radius: f32) -> Result<()> {
        let same = match (&self.hero.art, art) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same && self.hero.full == full && self.hero.scale == self.scale && self.hero.surface.is_some() {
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
            let rr = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: 0.0, top: 0.0, right: full, bottom: full }, radiusX: radius, radiusY: radius };
            match &a {
                Some(a) => {
                    let props = D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        ..Default::default()
                    };
                    let bmp = dc.CreateBitmap(D2D_SIZE_U { width: a.w, height: a.h }, Some(a.px.as_ptr() as *const _), a.w * 4, &props)?;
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
                    brush.SetColor(&super::color::SURFACE);
                    dc.FillRoundedRectangle(&rr, &brush);
                }
            }
            Ok(())
        })?;
        unsafe { self.hero.image.SetContent(&surface)? };
        self.hero.surface = Some(surface);
        Ok(())
    }

    /// Blurs the travelling art by `sigma` logical px (0 = sharp, detached).
    pub fn hero_blur(&mut self, sigma: f32) -> Result<()> {
        let dcomp = self.dcomp.clone();
        let v = self.hero.frame.clone();
        super::content::blur_effect(&dcomp, &mut self.hero.blur, &v, sigma * self.scale)
    }

    /// Places the hero at (`x` from the canvas centre, `y`) with side `size`
    /// and corner `radius`, all logical px. `opacity` 0 hides it.
    pub fn hero_place(&mut self, x: f32, y: f32, size: f32, radius: f32, opacity: f32) -> Result<()> {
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
            h.image.SetTransform2(&matrix(k, k, px, py))?;
            let c = &h.clip;
            c.SetLeft2(px)?;
            c.SetTop2(py)?;
            c.SetRight2(px + size * s)?;
            c.SetBottom2(py + size * s)?;
            // At full size the drawn (antialiased) corner is exact, so the clip
            // backs off; while moving it rounds the corners as they change.
            let r = if (size - h.full).abs() < 0.5 { 0.0 } else { radius * s };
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
}
