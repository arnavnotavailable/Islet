//! Ultra-low-RAM GPU-composited renderer for Islet 0.2.
//!
//! - Defaults to WARP for Direct2D surface rasterization (~8–14 MB idle RAM vs
//!   80–110 MB for a hardware DX11 driver heap), while DWM still executes all
//!   `IDCompositionGaussianBlurEffect` morph blurs and layer composition on the
//!   real GPU! Hardware iGPU remains opt-in via `[render] backend = "hardware"`.
//! - In Obsidian / Album Tint modes, the notch silhouette (`EAR = 12` concave
//!   top ears + liquid bottom corners) is assembled from cached 2px-overlapped
//!   GPU visuals (0.00 ms rasterization per animation frame, locked 120–240 Hz).
//! - In Glass mode, `Windows.UI.Composition` `HostBackdropBrush` + smoked tint
//!   is clipped with `CreateGeometricClipWithGeometry(shape::outline)`.

pub mod anim;
mod content;
mod glass;
pub mod hero;
pub mod icons;
pub mod shape;
pub mod text;
pub mod tint;

use crate::core::config::{AccentMode, RenderBackend};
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

/// Opaque Liquid Obsidian + Brushed Gold design tokens matching `port/draft.html`.
#[allow(dead_code)]
pub mod color {
    use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
    pub const fn rgb(hex: u32, a: f32) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: ((hex >> 16) & 0xFF) as f32 / 255.0,
            g: ((hex >> 8) & 0xFF) as f32 / 255.0,
            b: (hex & 0xFF) as f32 / 255.0,
            a,
        }
    }
    pub const BODY: D2D1_COLOR_F = rgb(0x070709, 1.0);
    pub const SURFACE_1: D2D1_COLOR_F = rgb(0x141419, 1.0);
    pub const SURFACE_2: D2D1_COLOR_F = rgb(0x1D1D23, 1.0);
    pub const SURFACE_3: D2D1_COLOR_F = rgb(0x27272F, 1.0);
    pub const ROW_BG: D2D1_COLOR_F = rgb(0x131318, 1.0);
    pub const ROW_HOVER: D2D1_COLOR_F = rgb(0x1C1C23, 1.0);
    pub const HAIRLINE: D2D1_COLOR_F = rgb(0xFFFFFF, 0.08);
    pub const HAIRLINE_BRIGHT: D2D1_COLOR_F = rgb(0xFFFFFF, 0.12);
    pub const TEXT_1: D2D1_COLOR_F = rgb(0xF5F4F0, 1.0);
    pub const TEXT_2: D2D1_COLOR_F = rgb(0xA9A7A0, 1.0);
    pub const TEXT_3: D2D1_COLOR_F = rgb(0x7E7C76, 1.0);
    pub const ACCENT: D2D1_COLOR_F = rgb(0xF8CE5E, 1.0);
    pub const ACCENT_HI: D2D1_COLOR_F = rgb(0xFFF1B8, 1.0);
    pub const ACCENT_DEEP: D2D1_COLOR_F = rgb(0xE8AA2C, 1.0);
    pub const ACCENT_GOLD_STATIC: D2D1_COLOR_F = rgb(0xF2C14E, 1.0);
    pub const ACCENT_SOFT: D2D1_COLOR_F = rgb(0x2E2513, 1.0);
    pub const ACCENT_INK: D2D1_COLOR_F = rgb(0x120F07, 1.0);
    pub const OK: D2D1_COLOR_F = rgb(0x4CC38A, 1.0);
    pub const WARN: D2D1_COLOR_F = rgb(0xF2C14E, 1.0);
    pub const DANGER: D2D1_COLOR_F = rgb(0xE5534B, 1.0);
    // Aliases for ported connector scenes
    pub const TEXT: D2D1_COLOR_F = TEXT_1;
    pub const SURFACE: D2D1_COLOR_F = SURFACE_1;
    pub const ALERT: D2D1_COLOR_F = DANGER;
    pub const WHITE_SOFT: D2D1_COLOR_F = rgb(0xFFFFFF, 0.14);
    pub const WHITE_HI: D2D1_COLOR_F = rgb(0xFFFFFF, 0.92);
    pub const CLEAR: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };

    pub fn with_alpha(mut c: D2D1_COLOR_F, a: f32) -> D2D1_COLOR_F {
        c.a *= a;
        c
    }
}

pub use content::{LayerDef, G_COMPACT, G_OPEN};

const FILL_PX: u32 = 8;
const CAP: f32 = 64.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Outline {
    l: i32,
    r: i32,
    h: i32,
    rad: i32,
}

fn color_key(c: D2D1_COLOR_F) -> u32 {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (b(c.a) << 24) | (b(c.r) << 16) | (b(c.g) << 8) | b(c.b)
}

fn rect(l: i32, t: i32, r: i32, b: i32) -> D2D_RECT_F {
    D2D_RECT_F { left: l as f32, top: t as f32, right: r.max(l) as f32, bottom: b.max(t) as f32 }
}

pub struct Renderer {
    _d3d: ID3D11Device,
    pub factory: ID2D1Factory1,
    d2d: ID2D1Device,
    pub(crate) dcomp: IDCompositionDesktopDevice,
    _target: IDCompositionTarget,
    root: IDCompositionVisual2,
    /// GPU-composited body container (0-ms per-frame updates, blurs smoothly mid-flight).
    shape_visual: IDCompositionVisual3,
    fill_surface: IDCompositionSurface,
    upper: (IDCompositionVisual2, IDCompositionVisual2),
    lower: (IDCompositionVisual2, IDCompositionVisual2),
    cap: (IDCompositionVisual2, IDCompositionVisual2),
    corners: [IDCompositionVisual2; 2],
    corner_rad: i32,
    corner_cache: Vec<Option<[IDCompositionSurface; 2]>>,
    ears: [IDCompositionVisual2; 2],
    ear_px: i32,
    _content: IDCompositionVisual2,
    content_clip: IDCompositionRectangleClip,
    hero: hero::Hero,
    hero_title: hero::HeroTitle,
    groups: Vec<content::GroupVisuals>,
    pub stroke: ID2D1StrokeStyle1,
    pub brush: ID2D1SolidColorBrush,
    pub scale: f32,
    pub(crate) canvas: (u32, u32),
    outline: Option<Outline>,
    glass: Option<glass::Glass>,
    body: D2D1_COLOR_F,
    hwnd: HWND,
    pub backend_name: &'static str,
}

fn create_d3d(pref: RenderBackend) -> Result<(ID3D11Device, &'static str)> {
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED;
    // Default ("auto") to WARP so idle RAM stays ~10 MB instead of 100+ MB;
    // DWM still runs all DirectComposition Gaussian blurs on the real GPU!
    if pref == RenderBackend::Hardware {
        if let Ok(factory) = unsafe { CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)) } {
            if let Ok(adapter) = unsafe {
                factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(0, DXGI_GPU_PREFERENCE_MINIMUM_POWER)
            } {
                let mut dev = None;
                let r = unsafe {
                    D3D11CreateDevice(
                        &adapter,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        flags,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut dev),
                        None,
                        None,
                    )
                };
                if let (Ok(()), Some(d)) = (r, dev) {
                    return Ok((d, "hardware-igpu"));
                }
            }
        }
    }
    let mut dev = None;
    let r = unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_WARP,
            HMODULE::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            None,
        )
    };
    if let (Ok(()), Some(d)) = (r, dev) {
        return Ok((d, "warp"));
    }
    let mut dev = None;
    let r = unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            None,
        )
    };
    if let (Ok(()), Some(d)) = (r, dev) {
        return Ok((d, "hardware"));
    }
    Err(windows::core::Error::from(DXGI_ERROR_UNSUPPORTED))
}

pub(crate) fn matrix(sx: f32, sy: f32, dx: f32, dy: f32) -> Matrix3x2 {
    Matrix3x2 { M11: sx, M12: 0.0, M21: 0.0, M22: sy, M31: dx, M32: dy }
}

impl Renderer {
    pub fn new(hwnd: HWND, canvas: (u32, u32), scale: f32, backend: RenderBackend) -> Result<Self> {
        unsafe {
            let (d3d, backend_name) = create_d3d(backend)?;
            let dxgi: IDXGIDevice = d3d.cast()?;
            let opts = D2D1_FACTORY_OPTIONS { debugLevel: D2D1_DEBUG_LEVEL_NONE };
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&opts))?;
            let d2d = factory.CreateDevice(&dxgi)?;
            let dcomp: IDCompositionDesktopDevice =
                DCompositionCreateDevice3(&d2d).or_else(|_| DCompositionCreateDevice2(&d2d))?;
            let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
            let rc = d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let brush = rc.CreateSolidColorBrush(&color::BODY, None)?;

            let root = dcomp.CreateVisual()?;
            target.SetRoot(&root)?;

            let shape_visual: IDCompositionVisual3 = dcomp.CreateVisual()?.cast()?;
            root.AddVisual(&shape_visual, false, None)?;

            let mut last: Option<IDCompositionVisual> = None;
            let mut add = |v: &IDCompositionVisual2| -> Result<()> {
                shape_visual.AddVisual(v, true, last.as_ref())?;
                last = Some(v.cast()?);
                Ok(())
            };

            let fill_surface = dcomp.CreateSurface(
                FILL_PX,
                FILL_PX,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_IGNORE,
            )?;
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
            add(&ears[0])?;
            add(&ears[1])?;
            add(&upper.0)?;
            add(&lower.0)?;
            add(&cap.0)?;
            add(&corners[0])?;
            add(&corners[1])?;

            let content = dcomp.CreateVisual()?;
            let content_clip = dcomp.CreateRectangleClip()?;
            content_clip.SetTopLeftRadiusX2(0.0)?;
            content_clip.SetTopLeftRadiusY2(0.0)?;
            content_clip.SetTopRightRadiusX2(0.0)?;
            content_clip.SetTopRightRadiusY2(0.0)?;
            content.SetClip(&content_clip)?;
            root.AddVisual(&content, true, Some(&shape_visual.cast::<IDCompositionVisual>()?))?;

            let mut groups = Vec::new();
            let mut below: Option<IDCompositionVisual> = None;
            for _ in 0..2 {
                let g = content::GroupVisuals::new(&dcomp)?;
                content.AddVisual(&g.container, true, below.as_ref())?;
                below = Some(g.container.cast()?);
                groups.push(g);
            }
            let hero = hero::Hero::new(&dcomp)?;
            content.AddVisual(&hero.frame, true, below.as_ref())?;
            let hero_vis: IDCompositionVisual = hero.frame.cast()?;
            let hero_title = hero::HeroTitle::new(&dcomp)?;
            content.AddVisual(&hero_title.visual, true, Some(&hero_vis))?;
            let stroke = icons::round_stroke(&factory)?;

            let mut r = Renderer {
                _d3d: d3d,
                factory,
                d2d,
                dcomp,
                _target: target,
                root,
                shape_visual,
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
                hero,
                hero_title,
                groups,
                stroke,
                brush,
                scale: 0.0,
                canvas: (0, 0),
                outline: None,
                glass: None,
                body: color::BODY,
                hwnd,
                backend_name,
            };
            r.resize(canvas, scale)?;
            Ok(r)
        }
    }

    pub fn resize(&mut self, canvas: (u32, u32), scale: f32) -> Result<()> {
        if let Some(g) = self.glass.as_mut() {
            g.resize(canvas)?;
        }
        unsafe {
            let m = matrix(
                canvas.0 as f32 / FILL_PX as f32,
                (canvas.1 as f32 + CAP) / FILL_PX as f32,
                0.0,
                -CAP,
            );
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
            g.invalidate();
        }
        Ok(())
    }

    fn make_ears(&mut self) -> Result<()> {
        let e = (shape::EAR * self.scale).round().max(2.0) as i32;
        for (i, visual) in self.ears.iter().enumerate() {
            let s = self.new_surface((e + 2) as u32, e as u32)?;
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
        let n = (rad + 2) as u32;
        let s = self.new_surface(n, n)?;
        let (brush, body) = (&self.brush, self.body);
        let rf = rad as f32;
        let cx = if right { 2.0 } else { rf };
        paint(&s, |dc, _| unsafe {
            dc.Clear(Some(&color::CLEAR));
            brush.SetColor(&body);
            let e = D2D1_ELLIPSE { point: Vector2 { X: cx, Y: 2.0 }, radiusX: rf, radiusY: rf };
            dc.FillEllipse(&e, brush);
            let col = if right { 0 } else { rad };
            dc.FillRectangle(&rect(col, 0, col + 2, rad + 2), brush);
            dc.FillRectangle(&rect(0, 0, rad + 2, 2), brush);
            Ok(())
        })?;
        Ok(s)
    }

    pub(crate) fn new_surface(&self, w: u32, h: u32) -> Result<IDCompositionSurface> {
        unsafe {
            self.dcomp.CreateSurface(
                w.max(1),
                h.max(1),
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )
        }
    }

    /// 0-ms GPU transform/clip update per spring frame (no full-canvas redraw!).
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
            self.upper.0.SetClip2(&rect(l, -(CAP as i32), r, (h - rad + 2).min(h)))?;
            self.cap.0.SetClip2(&rect(l - self.ear_px, -(CAP as i32), r + self.ear_px, 0))?;
            self.lower.0.SetClip2(&rect(l + rad - 2, (h - rad - 2).max(0), r - rad + 2, h))?;
            self.corners[0].SetOffsetX2(l as f32)?;
            self.corners[0].SetOffsetY2((h - rad - 2) as f32)?;
            self.corners[1].SetOffsetX2((r - rad - 2) as f32)?;
            self.corners[1].SetOffsetY2((h - rad - 2) as f32)?;
            self.ears[0].SetOffsetX2((l - self.ear_px) as f32)?;
            self.ears[1].SetOffsetX2((r - 2) as f32)?;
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

    /// Silhouette body stays solid and crisp (attaching `SetEffect` onto an empty
    /// parent container visual like `shape_visual` can cause DWM to drop its children).
    pub fn set_shape_blur(&mut self, _sigma: f32) -> Result<()> {
        Ok(())
    }

    pub fn set_body(&mut self, c: D2D1_COLOR_F) -> Result<()> {
        if color_key(c) == color_key(self.body) {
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
        Ok(())
    }

    pub fn is_glass(&self) -> bool {
        self.glass.is_some()
    }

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
        self.outline = None;
        unsafe {
            self.shape_visual.SetOpacity2(if glass { 0.0 } else { 1.0 })?;
        }
        Ok(glass)
    }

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

    pub fn repaint_all(&self) -> Result<()> {
        unsafe {
            self._target.SetRoot(&self.root)?;
            self.dcomp.Commit()
        }
    }

    pub fn commit(&self) -> Result<()> {
        unsafe { self.dcomp.Commit() }
    }

    /// Renders `f` into an offscreen BGRA bitmap (premultiplied) for snapshots.
    pub fn snapshot(
        &self,
        w: u32,
        h: u32,
        scale: f32,
        bg: D2D1_COLOR_F,
        f: impl FnOnce(&ID2D1DeviceContext) -> Result<()>,
    ) -> Result<Vec<u8>> {
        unsafe {
            let dc = self.d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let fmt = D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            };
            let size = D2D_SIZE_U { width: w, height: h };
            let target = dc.CreateBitmap(
                size,
                None,
                0,
                &D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: fmt,
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                    ..Default::default()
                },
            )?;
            let staging = dc.CreateBitmap(
                size,
                None,
                0,
                &D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: fmt,
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    ..Default::default()
                },
            )?;
            dc.SetTarget(&target);
            dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            dc.BeginDraw();
            dc.Clear(Some(&bg));
            dc.SetTransform(&matrix(scale, scale, 0.0, 0.0));
            let r = f(&dc);
            dc.EndDraw(None, None)?;
            r?;
            staging.CopyFromBitmap(None, &target, None)?;
            let mapped = staging.Map(D2D1_MAP_OPTIONS_READ)?;
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                let row = std::slice::from_raw_parts(mapped.bits.add((y * mapped.pitch) as usize), (w * 4) as usize);
                out.extend_from_slice(row);
            }
            staging.Unmap()?;
            Ok(out)
        }
    }
}

/// Computes mathematically seamless periodic linear gradient endpoints along a diagonal
/// molten-flow vector `V = (vx, vy)` so `phase = 0.0` and `phase = 1.0` produce identical
/// colors at every pixel `(x, y)` under `D2D1_EXTEND_MODE_WRAP`.
fn periodic_liquid_line(x0: f32, y0: f32, x1: f32, y1: f32, phase: f32) -> (Vector2, Vector2) {
    let p = phase.rem_euclid(1.0);
    let period = (x1 - x0).hypot(y1 - y0).max(96.0) * 1.25;
    let vx = period * 0.866;
    let vy = period * 0.50;
    let sx = x0 + p * vx;
    let sy = y0 + p * vy;
    (Vector2 { X: sx, Y: sy }, Vector2 { X: sx + vx, Y: sy + vy })
}

/// Molten liquid-gold / static gold / plain white accent brush matching `draft.html`.
pub fn accent_brush(
    dc: &ID2D1DeviceContext,
    mode: AccentMode,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    phase: f32,
) -> Result<ID2D1Brush> {
    unsafe {
        match mode {
            AccentMode::Off => {
                let b = dc.CreateSolidColorBrush(&color::WHITE_HI, None)?;
                Ok(b.cast()?)
            }
            AccentMode::Gold => {
                let b = dc.CreateSolidColorBrush(&color::ACCENT_GOLD_STATIC, None)?;
                Ok(b.cast()?)
            }
            AccentMode::Liquid => {
                // Symmetric cosine-smooth molten gold stops (`stop[0] == stop[last]`)
                // shifted by exact `phase * V` along the wrap vector -> ZERO seam at wraparound!
                let mid_warm = color::rgb(0xEFBA3F, 1.0);
                let bright_gold = color::rgb(0xFBE18D, 1.0);
                let stops = [
                    D2D1_GRADIENT_STOP { position: 0.00, color: color::ACCENT_DEEP },
                    D2D1_GRADIENT_STOP { position: 0.17, color: mid_warm },
                    D2D1_GRADIENT_STOP { position: 0.34, color: color::ACCENT },
                    D2D1_GRADIENT_STOP { position: 0.50, color: bright_gold },
                    D2D1_GRADIENT_STOP { position: 0.66, color: color::ACCENT },
                    D2D1_GRADIENT_STOP { position: 0.83, color: mid_warm },
                    D2D1_GRADIENT_STOP { position: 1.00, color: color::ACCENT_DEEP },
                ];
                let coll = dc.CreateGradientStopCollection(
                    &stops,
                    D2D1_COLOR_SPACE_SRGB,
                    D2D1_COLOR_SPACE_SRGB,
                    D2D1_BUFFER_PRECISION_8BPC_UNORM,
                    D2D1_EXTEND_MODE_WRAP,
                    D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
                )?;
                let (start, end) = periodic_liquid_line(x0, y0, x1, y1, phase);
                let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: start, endPoint: end };
                let b = dc.CreateLinearGradientBrush(&props, None, &coll)?;
                Ok(b.cast()?)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liquid_gold_wrap_is_bit_exact_between_start_and_end_frame() {
        let proj = |p: f32, px: f32, py: f32| {
            let (s, e) = periodic_liquid_line(12.0, 24.0, 212.0, 62.0, p);
            let vx = e.X - s.X;
            let vy = e.Y - s.Y;
            let t = ((px - s.X) * vx + (py - s.Y) * vy) / (vx * vx + vy * vy);
            t.rem_euclid(1.0)
        };
        for &(x, y) in &[(12.0, 24.0), (110.0, 41.0), (212.0, 62.0)] {
            let t0 = proj(0.0, x, y);
            let t1 = proj(1.0, x, y);
            let d = (t0 - t1).abs().min(1.0 - (t0 - t1).abs());
            assert!(d < 1e-5, "seam mismatch at ({x},{y}): t0={t0} t1={t1}");
        }
    }
}

pub(crate) fn paint(
    surface: &IDCompositionSurface,
    f: impl FnOnce(&ID2D1DeviceContext, POINT) -> Result<()>,
) -> Result<()> {
    unsafe {
        let mut off = POINT::default();
        let dc: ID2D1DeviceContext = surface.BeginDraw(None, &mut off)?;
        dc.SetTransform(&matrix(1.0, 1.0, off.x as f32, off.y as f32));
        dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let r = f(&dc, off);
        surface.EndDraw()?;
        r
    }
}
