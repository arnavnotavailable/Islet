//! Clean-slate UI design system & view primitives matching `port/draft.html`
//! and `port/PLAN.md` (Opaque Liquid Obsidian + 3-mode Accent + Bulk Mode).

pub mod navbar;
pub mod views;

use crate::core::config::AccentMode;
use crate::features::media::Art;
use crate::render::icons::{self, Icon};
use crate::render::text::{self, Style, Text};
use crate::render::{accent_brush, color, matrix, Renderer};
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_numerics::Vector2;

pub const EXPANDED_COMPACT: (f32, f32) = (480.0, 256.0);
pub const EXPANDED_BULK: (f32, f32) = (680.0, 292.0);

pub fn expanded_size(bulk: bool) -> (f32, f32) {
    if bulk { EXPANDED_BULK } else { EXPANDED_COMPACT }
}

pub fn expanded_padding(bulk: bool) -> (f32, f32, f32) {
    // (pad_x, pad_top, pad_bottom)
    if bulk { (22.0, 16.0, 20.0) } else { (18.0, 14.0, 18.0) }
}

pub fn nav_height(bulk: bool) -> f32 {
    if bulk { 34.0 + 14.0 } else { 32.0 + 12.0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavTab {
    Music,
    Calendar,
    Ai,
    Tray,
    Controls,
    SettingsChooser,
    Settings,
    Privacy,
    Connector,
}

pub const MAIN_TABS: [NavTab; 5] = [
    NavTab::Music,
    NavTab::Calendar,
    NavTab::Ai,
    NavTab::Tray,
    NavTab::Controls,
];

impl NavTab {
    pub fn icon(self) -> Icon {
        match self {
            NavTab::Music => Icon::Music,
            NavTab::Calendar => Icon::Calendar,
            NavTab::Ai => Icon::Sparkle,
            NavTab::Tray => Icon::Tray,
            NavTab::Controls => Icon::Controls,
            NavTab::SettingsChooser | NavTab::Settings => Icon::Settings,
            NavTab::Privacy => Icon::Camera,
            NavTab::Connector => Icon::Timer,
        }
    }

    pub fn order(self) -> i32 {
        match self {
            NavTab::Music => 0,
            NavTab::Calendar => 1,
            NavTab::Ai => 2,
            NavTab::Tray => 3,
            NavTab::Controls => 4,
            NavTab::Connector => 5,
            NavTab::Privacy => 6,
            NavTab::SettingsChooser => 7,
            NavTab::Settings => 8,
        }
    }

    pub fn cycle(self, dir: i32) -> NavTab {
        let idx = MAIN_TABS.iter().position(|&t| t == self).unwrap_or(0) as i32;
        let n = MAIN_TABS.len() as i32;
        MAIN_TABS[(idx + dir).rem_euclid(n) as usize]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub accent: AccentMode,
    pub gold_phase: f32,
    pub bulk: bool,
    pub glass: bool,
    pub reduce_motion: bool,
}

impl Theme {
    pub fn accent_color(&self) -> D2D1_COLOR_F {
        match self.accent {
            AccentMode::Off => color::WHITE_HI,
            AccentMode::Gold => color::ACCENT_GOLD_STATIC,
            AccentMode::Liquid => color::ACCENT,
        }
    }

    pub fn active_pill_fill(&self) -> D2D1_COLOR_F {
        match self.accent {
            AccentMode::Off => color::WHITE_SOFT,
            AccentMode::Gold | AccentMode::Liquid => color::ACCENT_SOFT,
        }
    }

    pub fn active_icon_color(&self) -> D2D1_COLOR_F {
        match self.accent {
            AccentMode::Off => color::TEXT_1,
            AccentMode::Gold | AccentMode::Liquid => color::ACCENT_HI,
        }
    }

    pub fn accent_ink(&self) -> D2D1_COLOR_F {
        color::ACCENT_INK
    }
}

/// Shared D2D drawing helper wrappers so every view stays crisp and concise.
#[allow(clippy::too_many_arguments)]
pub fn fill_rrect(
    dc: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    c: D2D1_COLOR_F,
) {
    let rad = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h },
        radiusX: rad,
        radiusY: rad,
    };
    unsafe {
        brush.SetColor(&c);
        dc.FillRoundedRectangle(&rr, brush);
    }
}

pub fn fill_rrect_accent(
    dc: &ID2D1DeviceContext,
    theme: &Theme,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
) -> Result<()> {
    let rad = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let b = accent_brush(dc, theme.accent, x, y, x + w, y + h, theme.gold_phase)?;
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h },
        radiusX: rad,
        radiusY: rad,
    };
    unsafe {
        dc.FillRoundedRectangle(&rr, &b);
    }
    Ok(())
}

/// Molten liquid-gold / static-gold / off-white surface with subtle top specular bevel
/// matching `--gold-inset: inset 0 1px 0 rgba(255, 252, 232, 0.50)` in `draft.html`.
#[allow(clippy::too_many_arguments)]
pub fn fill_rrect_accent_bevel(
    dc: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    theme: &Theme,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
) -> Result<()> {
    fill_rrect_accent(dc, theme, x, y, w, h, r)?;
    let inset_rad = r.min(w * 0.5).min(h * 0.5).max(0.0);
    if w > inset_rad * 2.0 + 4.0 {
        let hi = match theme.accent {
            AccentMode::Off => color::rgb(0xFFFFFF, 0.35),
            AccentMode::Gold | AccentMode::Liquid => color::rgb(0xFFFCE8, 0.48),
        };
        unsafe {
            brush.SetColor(&hi);
            dc.DrawLine(
                Vector2 { X: x + inset_rad * 0.65, Y: y + 0.75 },
                Vector2 { X: x + w - inset_rad * 0.65, Y: y + 0.75 },
                brush,
                1.0,
                None,
            );
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn stroke_rrect(
    dc: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    c: D2D1_COLOR_F,
    width: f32,
) {
    let rad = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h },
        radiusX: rad,
        radiusY: rad,
    };
    unsafe {
        brush.SetColor(&c);
        dc.DrawRoundedRectangle(&rr, brush, width, None);
    }
}

/// Draws a premultiplied-BGRA `Art` bitmap aspect-fitted inside `(x, y, w, h)`
/// and clipped to a rounded rectangle of radius `r`.
#[allow(clippy::too_many_arguments)]
pub fn draw_art_rrect(
    dc: &ID2D1DeviceContext,
    art: &Art,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
) -> bool {
    if art.w == 0 || art.h == 0 || art.px.len() < (art.w * art.h * 4) as usize || w <= 0.0 || h <= 0.0 {
        return false;
    }
    unsafe {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let Ok(bmp) = dc.CreateBitmap(
            D2D_SIZE_U { width: art.w, height: art.h },
            Some(art.px.as_ptr() as *const _),
            art.w * 4,
            &props,
        ) else {
            return false;
        };
        let bp = D2D1_BITMAP_BRUSH_PROPERTIES1 {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
        };
        let Ok(bb) = dc.CreateBitmapBrush(&bmp, Some(&bp), None) else {
            return false;
        };
        // Aspect-preserving contain fit centered inside (x, y, w, h).
        let scale = (w / art.w as f32).min(h / art.h as f32);
        let dw = art.w as f32 * scale;
        let dh = art.h as f32 * scale;
        let dx = x + (w - dw) * 0.5;
        let dy = y + (h - dh) * 0.5;
        bb.SetTransform(&matrix(scale, scale, dx, dy));
        let rad = r.min(dw * 0.5).min(dh * 0.5).max(0.0);
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F { left: dx, top: dy, right: dx + dw, bottom: dy + dh },
            radiusX: rad,
            radiusY: rad,
        };
        dc.FillRoundedRectangle(&rr, &bb);
        true
    }
}

pub fn fill_circle(
    dc: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    r: f32,
    c: D2D1_COLOR_F,
) {
    unsafe {
        brush.SetColor(&c);
        dc.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: cx, Y: cy }, radiusX: r, radiusY: r }, brush);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    dc: &ID2D1DeviceContext,
    text: &mut Text,
    brush: &ID2D1SolidColorBrush,
    s: &str,
    style: Style,
    x: f32,
    y: f32,
    max_w: f32,
    c: D2D1_COLOR_F,
) {
    let Ok(layout) = text.layout_trimmed(s, style, max_w) else { return };
    unsafe {
        brush.SetColor(&c);
        dc.DrawTextLayout(Vector2 { X: x, Y: y }, &layout, brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
    }
}

/// Left-aligned, vertically centered inside `y..y+h`.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_vcenter(
    dc: &ID2D1DeviceContext,
    text: &mut Text,
    brush: &ID2D1SolidColorBrush,
    s: &str,
    style: Style,
    x: f32,
    y: f32,
    max_w: f32,
    h: f32,
    c: D2D1_COLOR_F,
) {
    let Ok(layout) = text.layout_trimmed(s, style, max_w) else { return };
    let (_, th) = text::size(&layout);
    unsafe {
        brush.SetColor(&c);
        dc.DrawTextLayout(
            Vector2 { X: x, Y: y + (h - th) * 0.5 },
            &layout,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
        );
    }
}

/// Right-aligned, vertically centered inside `(x..x+w, y..y+h)`.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_right_vcenter(
    dc: &ID2D1DeviceContext,
    text: &mut Text,
    brush: &ID2D1SolidColorBrush,
    s: &str,
    style: Style,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    c: D2D1_COLOR_F,
) {
    let Ok(layout) = text.layout_trimmed(s, style, w) else { return };
    let (tw, th) = text::size(&layout);
    unsafe {
        brush.SetColor(&c);
        dc.DrawTextLayout(
            Vector2 { X: x + (w - tw).max(0.0), Y: y + (h - th) * 0.5 },
            &layout,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_text_center(
    dc: &ID2D1DeviceContext,
    text: &mut Text,
    brush: &ID2D1SolidColorBrush,
    s: &str,
    style: Style,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    c: D2D1_COLOR_F,
) {
    let Ok(layout) = text.layout_trimmed(s, style, w) else { return };
    let (tw, th) = text::size(&layout);
    unsafe {
        brush.SetColor(&c);
        dc.DrawTextLayout(
            Vector2 { X: x + (w - tw) * 0.5, Y: y + (h - th) * 0.5 },
            &layout,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
        );
    }
}

pub fn draw_icon(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    icon: Icon,
    cx: f32,
    cy: f32,
    size: f32,
    c: D2D1_COLOR_F,
) {
    unsafe { r.brush.SetColor(&c) };
    icons::draw(dc, &r.factory, &r.stroke, &windows::core::Interface::cast(&r.brush).unwrap(), icon, cx, cy, size);
}

/// Draws an icon filled/stroked directly with the active seamless liquid-gold / gold / white accent brush.
pub fn draw_icon_accent(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    theme: &Theme,
    icon: Icon,
    cx: f32,
    cy: f32,
    size: f32,
) {
    let half = size * 0.5;
    if let Ok(b) = accent_brush(dc, theme.accent, cx - half, cy - half, cx + half, cy + half, theme.gold_phase) {
        icons::draw(dc, &r.factory, &r.stroke, &b, icon, cx, cy, size);
    }
}

/// Draws a smooth progress arc ring centered at `(cx, cy)` with radius `rad`.
#[allow(clippy::too_many_arguments)]
pub fn draw_ring(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    theme: &Theme,
    cx: f32,
    cy: f32,
    rad: f32,
    stroke_w: f32,
    pct: f32,
) {
    let track_c = color::with_alpha(color::TEXT_1, 0.10);
    unsafe {
        r.brush.SetColor(&track_c);
        dc.DrawEllipse(
            &D2D1_ELLIPSE { point: Vector2 { X: cx, Y: cy }, radiusX: rad, radiusY: rad },
            &r.brush,
            stroke_w,
            &r.stroke,
        );
    }
    let p = pct.clamp(0.0, 1.0);
    if p <= 0.005 {
        return;
    }
    let steps = 44;
    let end_angle = -std::f32::consts::FRAC_PI_2 + p * std::f32::consts::TAU;
    unsafe {
        let Ok(geo) = r.factory.CreatePathGeometry() else { return };
        let Ok(sink) = geo.Open() else { return };
        let a0 = -std::f32::consts::FRAC_PI_2;
        sink.BeginFigure(
            Vector2 { X: cx + rad * a0.cos(), Y: cy + rad * a0.sin() },
            D2D1_FIGURE_BEGIN_HOLLOW,
        );
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let a = a0 + (end_angle - a0) * t;
            sink.AddLine(Vector2 { X: cx + rad * a.cos(), Y: cy + rad * a.sin() });
        }
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        if sink.Close().is_ok() {
            if let Ok(b) = accent_brush(dc, theme.accent, cx - rad, cy - rad, cx + rad, cy + rad, theme.gold_phase) {
                dc.DrawGeometry(&geo, &b, stroke_w, &r.stroke);
            }
        }
    }
}

pub fn draw_toggle(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    theme: &Theme,
    x: f32,
    y: f32,
    on: bool,
) {
    let (w, h) = (36.0, 20.0);
    if on {
        let _ = fill_rrect_accent_bevel(dc, &r.brush, theme, x, y, w, h, h * 0.5);
        fill_circle(dc, &r.brush, x + w - 10.0, y + 10.0, 7.0, color::ACCENT_INK);
    } else {
        fill_rrect(dc, &r.brush, x, y, w, h, h * 0.5, color::SURFACE_3);
        stroke_rrect(dc, &r.brush, x + 0.5, y + 0.5, w - 1.0, h - 1.0, (h - 1.0) * 0.5, color::HAIRLINE, 1.0);
        fill_circle(dc, &r.brush, x + 10.0, y + 10.0, 7.0, color::TEXT_1);
    }
}

pub fn hit(x: f32, y: f32, rx: f32, ry: f32, rw: f32, rh: f32) -> bool {
    x >= rx && x <= rx + rw && y >= ry && y <= ry + rh
}
