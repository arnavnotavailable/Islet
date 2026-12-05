//! GPU composition: a DirectComposition visual tree bound to a
//! `WS_EX_NOREDIRECTIONBITMAP` window, with Direct2D drawing into its surfaces.
//!
//! The notch morph almost never re-rasterizes. The body is assembled from
//! pixel-snapped pieces that are moved and clipped as composition properties:
//!
//! ```text
//! root
//! ├── ear L, ear R        concave top corners (pre-drawn, AA)
//! ├── upper               black fill, clip [L,R]×[0,H-r]
//! ├── lower               black fill, clip [L+r,R-r]×[H-r-1,H]
//! ├── corner L, corner R  AA quarter discs, redrawn only when the
//! │                       integer radius r changes (a few times per morph)
//! └── content             clip [L,R]×[0,H]
//!     ├── layer 0         view content, primary
//!     └── layer 1         view content, secondary (fades in later)
//! ```
//!
//! Adjacent pieces overlap by 1 px so there are no seams. All are opaque
//! black, so overlap is invisible. An animation frame sets a handful of
//! floats and commits; DWM composites on the GPU.
//!
//! Rasterization uses the WARP software device: for a few small surfaces that
//! is far cheaper in memory than loading a GPU vendor's user-mode driver,
//! which alone costs 20+ MB and a dozen threads.

pub mod anim;
mod content;
mod glass;
mod hero;
pub mod icons;
pub mod shape;
pub mod text;
pub mod tint;

use windows::core::{Interface, Result};
use windows::Win32::Foundation::{HMODULE, HWND, POINT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows_numerics::{Matrix3x2, Vector2};

/// Palette. The notch body is true black so it merges with the bezel.
#[allow(dead_code)]
pub mod color {
    use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
    const fn rgb(hex: u32, a: f32) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: ((hex >> 16) & 0xFF) as f32 / 255.0,
            g: ((hex >> 8) & 0xFF) as f32 / 255.0,
            b: (hex & 0xFF) as f32 / 255.0,
            a,
        }
    }
    pub const BODY: D2D1_COLOR_F = rgb(0x000000, 1.0);
    pub const SURFACE: D2D1_COLOR_F = rgb(0x141210, 1.0);
    pub const HAIRLINE: D2D1_COLOR_F = rgb(0xFFFFFF, 0.06);
    pub const TEXT: D2D1_COLOR_F = rgb(0xF3EEE6, 1.0);
    pub const TEXT_2: D2D1_COLOR_F = rgb(0xF3EEE6, 0.62);
    pub const ACCENT: D2D1_COLOR_F = rgb(0xD97757, 1.0);
    pub const OK: D2D1_COLOR_F = rgb(0x5DBB63, 1.0);
    pub const ALERT: D2D1_COLOR_F = rgb(0xE5534B, 1.0);
    pub const CLEAR: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };

    pub fn with_alpha(mut c: D2D1_COLOR_F, a: f32) -> D2D1_COLOR_F {
        c.a *= a;
        c
    }
}

pub use content::{Group, LayerDef, G_COMPACT, G_OPEN};
const FILL_PX: u32 = 8;
/// How far the black fill extends above the screen edge (off screen).
const CAP: f32 = 64.0;

/// Body pieces, in pixel coordinates on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Outline {
    l: i32,
    r: i32,
    h: i32,
    rad: i32,
}

pub struct Renderer {
    _d3d: ID3D11Device,
    pub factory: ID2D1Factory1,
    d2d: ID2D1Device,
    pub(crate) dcomp: IDCompositionDesktopDevice,
    _target: IDCompositionTarget,
    root: IDCompositionVisual2,
    /// Container of the shape pieces (ears, fills, corners).
    shape: IDCompositionVisual2,
    /// Blur for content fading in, per group, plus one for the notch shape
    /// while it morphs (index 2). Detached at rest.
    blur: [Option<IDCompositionGaussianBlurEffect>; 3],
    blur_on: [bool; 3],
    fill_surface: IDCompositionSurface,
    upper: (IDCompositionVisual2, IDCompositionVisual2),
    lower: (IDCompositionVisual2, IDCompositionVisual2),
    /// Black above the screen's top edge, so a blurred notch stays solid
    /// where it meets the edge instead of fading (it looked detached).
    cap: (IDCompositionVisual2, IDCompositionVisual2),
    corners: [IDCompositionVisual2; 2],
    corner_rad: i32,
    /// Corner surfaces by radius in px. A few KB each; after the first morph
    /// at a given DPI, no animation frame rasterizes anything.
    corner_cache: Vec<Option<[IDCompositionSurface; 2]>>,
    ears: [IDCompositionVisual2; 2],
    ear_px: i32,
    _content: IDCompositionVisual2,
    content_clip: IDCompositionRectangleClip,
    hero: hero::Hero,
    groups: Vec<content::GroupVisuals>,
    pub stroke: ID2D1StrokeStyle1,
    /// Brushes are device-wide, so one made here works in every context
    /// DirectComposition hands back from BeginDraw.
    pub brush: ID2D1SolidColorBrush,
    pub scale: f32,
    pub(crate) canvas: (u32, u32),
    outline: Option<Outline>,
    /// Frosted glass behind the content (glass mode only).
    glass: Option<glass::Glass>,
    /// Colour of the body pieces: black, or the album tint.
    body: D2D1_COLOR_F,
    hwnd: HWND,
}

fn create_d3d() -> Result<ID3D11Device> {
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED;
    let order = match std::env::var("ISLET_DEVICE").as_deref() {
        Ok("hardware") => [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP],
        _ => [D3D_DRIVER_TYPE_WARP, D3D_DRIVER_TYPE_HARDWARE],
    };
    for driver in order {
        let mut dev = None;
        let r = unsafe {
            D3D11CreateDevice(None, driver, HMODULE::default(), flags, None, D3D11_SDK_VERSION, Some(&mut dev), None, None)
        };
        if let (Ok(()), Some(d)) = (r, dev) {
            return Ok(d);
        }
    }
    Err(windows::core::Error::from(DXGI_ERROR_UNSUPPORTED))
}

pub(crate) fn matrix(sx: f32, sy: f32, dx: f32, dy: f32) -> Matrix3x2 {
    Matrix3x2 { M11: sx, M12: 0.0, M21: 0.0, M22: sy, M31: dx, M32: dy }
}

fn rect(l: i32, t: i32, r: i32, b: i32) -> D2D_RECT_F {
    D2D_RECT_F { left: l as f32, top: t as f32, right: r.max(l) as f32, bottom: b.max(t) as f32 }
}

impl Renderer {
    pub fn new(hwnd: HWND, canvas: (u32, u32), scale: f32) -> Result<Self> {
        unsafe {
            let d3d = create_d3d()?;
            let dxgi: IDXGIDevice = d3d.cast()?;
            let opts = D2D1_FACTORY_OPTIONS { debugLevel: D2D1_DEBUG_LEVEL_NONE };
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&opts))?;
            let d2d = factory.CreateDevice(&dxgi)?;
            // Device3 is what supports filter effects (the morph's motion blur).
            let dcomp: IDCompositionDesktopDevice = DCompositionCreateDevice3(&d2d).or_else(|_| DCompositionCreateDevice2(&d2d))?;
            let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
            let rc = d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let brush = rc.CreateSolidColorBrush(&color::BODY, None)?;

            let root = dcomp.CreateVisual()?;
            target.SetRoot(&root)?;

            // The notch shape lives in its own container, so its motion blur
            // never touches the content (or the travelling album art) on top.
            let shape = dcomp.CreateVisual()?;
            root.AddVisual(&shape, false, None)?;

            // Visuals are appended in z-order, each above the previous one.
            let mut last: Option<IDCompositionVisual> = None;
            let mut add = |v: &IDCompositionVisual2| -> Result<()> {
                shape.AddVisual(v, true, last.as_ref())?;
                last = Some(v.cast()?);
                Ok(())
            };

            // A tiny black surface, stretched and clipped into the two body rects.
            let fill_surface = dcomp.CreateSurface(FILL_PX, FILL_PX, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_ALPHA_MODE_IGNORE)?;
            paint(&fill_surface, |dc, _| {
                dc.Clear(Some(&color::BODY));
                Ok(())
            })?;
            let make_fill = || -> Result<(IDCompositionVisual2, IDCompositionVisual2)> {
                let clipper = dcomp.CreateVisual()?;
                let fill = dcomp.CreateVisual()?;
                fill.SetContent(&fill_surface)?;
                fill.SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR)?;
                clipper.AddVisual(&fill, true, None)?;
                Ok((clipper, fill))
            };
            let upper = make_fill()?;
            let lower = make_fill()?;
            let cap = make_fill()?;
            let ears = [dcomp.CreateVisual()?, dcomp.CreateVisual()?];
            let corners = [dcomp.CreateVisual()?, dcomp.CreateVisual()?];
            let content = dcomp.CreateVisual()?;
            let content_clip = dcomp.CreateRectangleClip()?;
            content_clip.SetTopLeftRadiusX2(0.0)?;
            content_clip.SetTopLeftRadiusY2(0.0)?;
            content_clip.SetTopRightRadiusX2(0.0)?;
            content_clip.SetTopRightRadiusY2(0.0)?;
            content.SetClip(&content_clip)?;
            add(&ears[0])?;
            add(&ears[1])?;
            add(&upper.0)?;
            add(&lower.0)?;
            add(&cap.0)?;
            add(&corners[0])?;
            add(&corners[1])?;
            root.AddVisual(&content, true, Some(&shape.cast::<IDCompositionVisual>()?))?;

            let mut groups = Vec::new();
            let mut below: Option<IDCompositionVisual> = None;
            for _ in 0..2 {
                let g = content::GroupVisuals::new(&dcomp)?;
                content.AddVisual(&g.container, true, below.as_ref())?;
                below = Some(g.container.cast()?);
                groups.push(g);
            }
            // Album art travelling between capsule and player, above both groups.
            let hero = hero::Hero::new(&dcomp)?;
            content.AddVisual(&hero.frame, true, below.as_ref())?;
            let stroke = icons::round_stroke(&factory)?;
            let mut r = Renderer {
                _d3d: d3d,
                factory,
                d2d,
                dcomp,
                _target: target,
                root,
                shape,
                blur: [None, None, None],
                blur_on: [false, false, false],
                fill_surface,
                upper,
                lower,
                cap,
                corners,
                corner_rad: -1,
                corner_cache: Vec::new(),
                ears,
                ear_px: 0,
                _content: content,
                content_clip,
                groups,
                hero,
                stroke,
                brush,
                scale: 0.0,
                canvas: (0, 0),
                outline: None,
                glass: None,
                body: color::BODY,
                hwnd,
            };
            r.resize(canvas, scale)?;
            Ok(r)
        }
    }

    /// Applies a new canvas size / DPI scale. Content layers must be redrawn after.
    pub fn resize(&mut self, canvas: (u32, u32), scale: f32) -> Result<()> {
        if let Some(g) = self.glass.as_mut() {
            g.resize(canvas)?;
        }
        unsafe {
            // Fills reach CAP px above the canvas (off screen) for the cap.
            let m = matrix(canvas.0 as f32 / FILL_PX as f32, (canvas.1 as f32 + CAP) / FILL_PX as f32, 0.0, -CAP);
            self.upper.1.SetTransform2(&m)?;
            self.lower.1.SetTransform2(&m)?;
            self.cap.1.SetTransform2(&m)?;
        }
        if scale != self.scale {
            self.scale = scale;
            self.make_ears()?;
            self.corner_rad = -1;
            self.corner_cache.clear();
        }
        self.canvas = canvas;
        self.outline = None;
        for g in &mut self.groups {
            g.invalidate(); // re-create at the new scale on next draw
        }
        Ok(())
    }

    fn make_ears(&mut self) -> Result<()> {
        let e = (shape::EAR * self.scale).round().max(2.0) as i32;
        for (i, visual) in self.ears.iter().enumerate() {
            let s = self.new_surface((e + 1) as u32, e as u32)?;
            let geo = shape::ear(&self.factory, e as f32, i == 1)?;
            let (brush, body) = (&self.brush, self.body);
            paint(&s, |dc, _| unsafe {
                dc.Clear(Some(&color::CLEAR));
                brush.SetColor(&body);
                dc.FillGeometry(&geo, brush, None);
                Ok(())
            })?;
            unsafe { visual.SetContent(&s)? };
        }
        self.ear_px = e;
        Ok(())
    }

    /// Bottom corners: quarter discs of radius `rad` px, each with a 1 px solid
    /// row/column overlapping the neighbouring fills.
    fn make_corners(&mut self, rad: i32) -> Result<()> {
        let idx = rad.max(0) as usize;
        if self.corner_cache.len() <= idx {
            self.corner_cache.resize(idx + 1, None);
        }
        if self.corner_cache[idx].is_none() {
            self.corner_cache[idx] = Some([self.draw_corner(rad, false)?, self.draw_corner(rad, true)?]);
        }
        let pair = self.corner_cache[idx].as_ref().unwrap();
        unsafe {
            self.corners[0].SetContent(&pair[0])?;
            self.corners[1].SetContent(&pair[1])?;
        }
        self.corner_rad = rad;
        Ok(())
    }

    fn draw_corner(&self, rad: i32, right: bool) -> Result<IDCompositionSurface> {
        let n = (rad + 1) as u32;
        let s = self.new_surface(n, n)?;
        let (brush, body) = (&self.brush, self.body);
        let rf = rad as f32;
        // Disc centre: top-right of the left piece, top-left of the right piece.
        let cx = if right { 1.0 } else { rf };
        paint(&s, |dc, _| unsafe {
            dc.Clear(Some(&color::CLEAR));
            brush.SetColor(&body);
            let e = D2D1_ELLIPSE { point: Vector2 { X: cx, Y: 1.0 }, radiusX: rf, radiusY: rf };
            dc.FillEllipse(&e, brush);
            let col = if right { 0 } else { rad };
            dc.FillRectangle(&rect(col, 0, col + 1, rad + 1), brush);
            dc.FillRectangle(&rect(0, 0, rad + 1, 1), brush);
            Ok(())
        })?;
        Ok(s)
    }
    pub(crate) fn new_surface(&self, w: u32, h: u32) -> Result<IDCompositionSurface> {
        unsafe { self.dcomp.CreateSurface(w.max(1), h.max(1), DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_ALPHA_MODE_PREMULTIPLIED) }
    }

    /// Positions the notch outline for a body of `w`×`h` logical pixels.
    pub fn set_shape(&mut self, w: f32, h: f32) -> Result<()> {
        if let Some(g) = self.glass.as_mut() {
            g.set_shape(w, h, self.scale)?;
        }
        let s = self.scale;
        let half = (w * s * 0.5).round() as i32;
        let cx = self.canvas.0 as i32 / 2;
        let o = Outline {
            l: cx - half,
            r: cx + half,
            h: (h * s).round() as i32,
            rad: (shape::metrics(w, h).radius * s).round() as i32,
        };
        if self.outline == Some(o) {
            return Ok(());
        }
        if o.rad != self.corner_rad {
            self.make_corners(o.rad)?;
        }
        let Outline { l, r, h, rad } = o;
        unsafe {
            self.upper.0.SetClip2(&rect(l, -(CAP as i32), r, h - rad))?;
            self.cap.0.SetClip2(&rect(l - self.ear_px, -(CAP as i32), r + self.ear_px, 0))?;
            self.lower.0.SetClip2(&rect(l + rad, h - rad - 1, r - rad, h))?;
            self.corners[0].SetOffsetX2((l) as f32)?;
            self.corners[0].SetOffsetY2((h - rad - 1) as f32)?;
            self.corners[1].SetOffsetX2((r - rad - 1) as f32)?;
            self.corners[1].SetOffsetY2((h - rad - 1) as f32)?;
            self.ears[0].SetOffsetX2((l - self.ear_px) as f32)?;
            self.ears[1].SetOffsetX2((r - 1) as f32)?;
            let r_f = (rad.max(0) as f32).min(h.max(0) as f32).min(((r - l).max(0) as f32) * 0.5);
            self.content_clip.SetLeft2(l as f32)?;
            self.content_clip.SetTop2(0.0)?;
            self.content_clip.SetRight2(r.max(l) as f32)?;
            self.content_clip.SetBottom2(h.max(0) as f32)?;
            self.content_clip.SetBottomLeftRadiusX2(r_f)?;
            self.content_clip.SetBottomLeftRadiusY2(r_f)?;
            self.content_clip.SetBottomRightRadiusX2(r_f)?;
            self.content_clip.SetBottomRightRadiusY2(r_f)?;
        }
        self.outline = Some(o);
        Ok(())
    }

    /// Blurs one content group by `sigma` logical px (0 = sharp). Used for
    /// content that is fading in; the outline and settled content stay sharp.
    /// The effect is detached when sharp, so at rest it costs nothing.
    pub fn set_group_blur(&mut self, g: Group, sigma: f32) -> Result<()> {
        let v: IDCompositionVisual3 = self.groups[g].container.clone();
        self.blur_visual(g, &v, sigma)
    }

    /// Blurs the whole notch (shape and contents) while it morphs.
    pub fn set_shape_blur(&mut self, sigma: f32) -> Result<()> {
        let v: IDCompositionVisual3 = self.shape.cast()?;
        self.blur_visual(2, &v, sigma)
    }

    fn blur_visual(&mut self, g: usize, visual: &IDCompositionVisual3, sigma: f32) -> Result<()> {
        let px = sigma * self.scale;
        unsafe {
            if px < 0.25 {
                if self.blur_on[g] {
                    visual.SetEffect(None)?;
                    self.blur_on[g] = false;
                }
                return Ok(());
            }
            if self.blur[g].is_none() {
                let dev: IDCompositionDevice3 = self.dcomp.cast()?;
                let e = dev.CreateGaussianBlurEffect()?;
                e.SetBorderMode(D2D1_BORDER_MODE_SOFT)?;
                self.blur[g] = Some(e);
            }
            let e = self.blur[g].as_ref().unwrap();
            e.SetStandardDeviation2(px)?;
            if !self.blur_on[g] {
                visual.SetEffect(e)?;
                self.blur_on[g] = true;
            }
        }
        Ok(())
    }

    /// Recolours the body (fills, ears, corners): a handful of tiny surfaces,
    /// only while a tint changes.
    pub fn set_body(&mut self, c: D2D1_COLOR_F) -> Result<()> {
        if c == self.body {
            return Ok(());
        }
        self.body = c;
        paint(&self.fill_surface, |dc, _| {
            unsafe { dc.Clear(Some(&c)) };
            Ok(())
        })?;
        self.make_ears()?;
        self.corner_cache.clear();
        if self.corner_rad >= 0 {
            self.make_corners(self.corner_rad)?;
        }
        unsafe { self.dcomp.Commit() }
    }

    /// Glass mode: hides the black body so the frosted backdrop shows through.
    /// Returns false if the system can't do glass (it then stays black).
    pub fn set_glass(&mut self, on: bool) -> Result<bool> {
        if on && self.glass.is_none() {
            match glass::Glass::new(self.hwnd, &self.factory, self.canvas) {
                Ok(g) => self.glass = Some(g),
                Err(_e) => crate::log!("glass unavailable: {_e:?}"),
            }
        } else if !on {
            self.glass = None;
        }
        let glass = self.glass.is_some();
        self.outline = None; // reshape the glass on the next frame
        let v: IDCompositionVisual3 = self.shape.cast()?;
        unsafe {
            v.SetOpacity2(if glass { 0.0 } else { 1.0 })?;
            self.dcomp.Commit()?;
        }
        Ok(glass)
    }

    /// Slides the whole notch (body, content and glass) up by `dy` logical px.
    /// Used by auto-hide to tuck it above the top edge of the screen.
    pub fn set_lift(&mut self, dy: f32) -> Result<()> {
        let px = (dy * self.scale).round();
        unsafe { self.root.SetOffsetY2(-px)? };
        if let Some(g) = &self.glass {
            g.set_lift(px)?;
        }
        Ok(())
    }

    pub fn glass_visible(&self, on: bool) {
        if let Some(g) = &self.glass {
            let _ = g.set_visible(on);
        }
    }

    /// Re-attaches the visual tree, making DWM recompose the whole window.
    pub fn repaint_all(&self) -> Result<()> {
        unsafe {
            self._target.SetRoot(&self.root)?;
            self.dcomp.Commit()
        }
    }

    pub fn commit(&self) -> Result<()> {
        unsafe { self.dcomp.Commit() }
    }
}

/// BeginDraw/EndDraw on a composition surface. The context arrives with the
/// surface's update offset as its transform.
pub(crate) fn paint(surface: &IDCompositionSurface, f: impl FnOnce(&ID2D1DeviceContext, POINT) -> Result<()>) -> Result<()> {
    unsafe {
        let mut off = POINT::default();
        let dc: ID2D1DeviceContext = surface.BeginDraw(None, &mut off)?;
        dc.SetTransform(&matrix(1.0, 1.0, off.x as f32, off.y as f32));
        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        // Surfaces carry alpha, so ClearType is unavailable.
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let r = f(&dc, off);
        surface.EndDraw()?;
        r
    }
}
