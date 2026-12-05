//! Monoline icons drawn as Direct2D geometry: 1.75 px stroke, round caps and
//! joins. Defined on a 24-unit grid and scaled to the requested size, with the
//! stroke compensated so it stays 1.75 logical px at every size.

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::{Matrix3x2, Vector2};

pub const STROKE: f32 = 1.75;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Prev,
    Next,
    Headphones,
    Note,
    Back,
    Pin,
    Close,
    Inbox,
    Clipboard,
    Text,
    Camera,
    Mic,
    Moon,
    Speaker,
    Mute,
    Sun,
    Wifi,
    Bluetooth,
    Contrast,
    Snip,
    Lock,
    Gear,
    Sliders,
    Search,
    Glass,
    CapsLock,
    Offline,
}

struct Path<'a> {
    sink: &'a ID2D1GeometrySink,
    open: bool,
}

fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

impl Path<'_> {
    fn m(&mut self, x: f32, y: f32) {
        self.end(false);
        unsafe { self.sink.BeginFigure(v(x, y), D2D1_FIGURE_BEGIN_HOLLOW) };
        self.open = true;
    }
    fn l(&mut self, x: f32, y: f32) {
        unsafe { self.sink.AddLine(v(x, y)) };
    }
    fn arc(&mut self, x: f32, y: f32, r: f32, cw: bool) {
        unsafe {
            self.sink.AddArc(&D2D1_ARC_SEGMENT {
                point: v(x, y),
                size: D2D_SIZE_F { width: r, height: r },
                rotationAngle: 0.0,
                sweepDirection: if cw { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
                arcSize: D2D1_ARC_SIZE_SMALL,
            })
        };
    }
    fn circle(&mut self, cx: f32, cy: f32, r: f32) {
        self.m(cx - r, cy);
        self.arc(cx + r, cy, r, true);
        self.arc(cx - r, cy, r, true);
        self.end(true);
    }
    fn end(&mut self, closed: bool) {
        if self.open {
            unsafe { self.sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN }) };
            self.open = false;
        }
    }
}

fn geometry(factory: &ID2D1Factory1, icon: Icon) -> Result<ID2D1PathGeometry1> {
    unsafe {
        let geo = factory.CreatePathGeometry()?;
        let sink = geo.Open()?;
        let mut p = Path { sink: &sink, open: false };
        match icon {
            Icon::Play => {
                p.m(8.0, 5.5);
                p.l(18.5, 12.0);
                p.l(8.0, 18.5);
                p.end(true);
            }
            Icon::Pause => {
                p.m(9.0, 6.0);
                p.l(9.0, 18.0);
                p.m(15.0, 6.0);
                p.l(15.0, 18.0);
            }
            Icon::Next => {
                p.m(6.0, 6.5);
                p.l(14.5, 12.0);
                p.l(6.0, 17.5);
                p.end(true);
                p.m(18.0, 6.5);
                p.l(18.0, 17.5);
            }
            Icon::Prev => {
                p.m(18.0, 6.5);
                p.l(9.5, 12.0);
                p.l(18.0, 17.5);
                p.end(true);
                p.m(6.0, 6.5);
                p.l(6.0, 17.5);
            }
            Icon::Headphones => {
                p.m(4.5, 17.0);
                p.l(4.5, 13.0);
                p.arc(19.5, 13.0, 7.5, true);
                p.l(19.5, 17.0);
                p.m(4.5, 14.5);
                p.l(7.0, 14.5);
                p.l(7.0, 19.5);
                p.l(4.5, 19.5);
                p.end(true);
                p.m(19.5, 14.5);
                p.l(17.0, 14.5);
                p.l(17.0, 19.5);
                p.l(19.5, 19.5);
                p.end(true);
            }
            Icon::Note => {
                p.m(10.0, 17.0);
                p.l(10.0, 6.0);
                p.l(18.0, 4.5);
                p.l(18.0, 15.5);
                p.circle(8.0, 17.0, 2.2);
                p.circle(16.0, 15.5, 2.2);
            }
            Icon::Back => {
                p.m(14.5, 6.0);
                p.l(8.5, 12.0);
                p.l(14.5, 18.0);
            }
            Icon::Pin => {
                // Push pin: head, body, needle.
                p.m(9.0, 4.5);
                p.l(15.0, 4.5);
                p.m(10.0, 4.5);
                p.l(10.0, 10.0);
                p.l(7.0, 14.0);
                p.l(17.0, 14.0);
                p.l(14.0, 10.0);
                p.l(14.0, 4.5);
                p.m(12.0, 14.0);
                p.l(12.0, 19.5);
            }
            Icon::Close => {
                p.m(7.0, 7.0);
                p.l(17.0, 17.0);
                p.m(17.0, 7.0);
                p.l(7.0, 17.0);
            }
            Icon::Inbox => {
                p.m(4.0, 13.0);
                p.l(7.5, 5.5);
                p.l(16.5, 5.5);
                p.l(20.0, 13.0);
                p.l(20.0, 18.5);
                p.l(4.0, 18.5);
                p.end(true);
                p.m(4.0, 13.0);
                p.l(9.0, 13.0);
                p.l(10.0, 15.0);
                p.l(14.0, 15.0);
                p.l(15.0, 13.0);
                p.l(20.0, 13.0);
            }
            Icon::Camera => {
                p.m(3.5, 7.0);
                p.l(15.0, 7.0);
                p.l(15.0, 17.0);
                p.l(3.5, 17.0);
                p.end(true);
                p.m(15.0, 10.5);
                p.l(20.5, 7.5);
                p.l(20.5, 16.5);
                p.l(15.0, 13.5);
            }
            Icon::Mic => {
                p.m(9.0, 8.0);
                p.l(9.0, 11.5);
                p.arc(15.0, 11.5, 3.0, false);
                p.l(15.0, 8.0);
                p.arc(9.0, 8.0, 3.0, false);
                p.end(true);
                p.m(6.0, 11.5);
                p.arc(18.0, 11.5, 6.0, false);
                p.m(12.0, 17.5);
                p.l(12.0, 20.5);
            }
            Icon::Moon => {
                p.m(18.5, 14.5);
                p.arc(9.5, 5.5, 7.5, true);
                p.arc(18.5, 14.5, 5.5, false);
                p.end(true);
            }
            Icon::Speaker | Icon::Mute => {
                p.m(4.5, 9.5);
                p.l(8.0, 9.5);
                p.l(12.5, 5.5);
                p.l(12.5, 18.5);
                p.l(8.0, 14.5);
                p.l(4.5, 14.5);
                p.end(true);
                if icon == Icon::Speaker {
                    p.m(16.0, 9.0);
                    p.arc(16.0, 15.0, 4.0, true);
                    p.m(18.5, 6.0);
                    p.arc(18.5, 18.0, 7.5, true);
                } else {
                    p.m(16.0, 9.5);
                    p.l(21.0, 14.5);
                    p.m(21.0, 9.5);
                    p.l(16.0, 14.5);
                }
            }
            Icon::Sun => {
                p.circle(12.0, 12.0, 3.8);
                for k in 0..8 {
                    let a = k as f32 * std::f32::consts::FRAC_PI_4;
                    let (s, c) = a.sin_cos();
                    p.m(12.0 + c * 6.8, 12.0 + s * 6.8);
                    p.l(12.0 + c * 8.8, 12.0 + s * 8.8);
                }
            }
            Icon::CapsLock => {
                // An outlined up arrow over a bar.
                p.m(12.0, 4.0);
                p.l(19.0, 11.5);
                p.l(15.0, 11.5);
                p.l(15.0, 16.0);
                p.l(9.0, 16.0);
                p.l(9.0, 11.5);
                p.l(5.0, 11.5);
                p.end(true);
                p.m(9.0, 19.5);
                p.l(15.0, 19.5);
            }
            Icon::Offline => {
                // Wi-Fi arcs, struck through.
                p.m(3.5, 9.5);
                p.arc(20.5, 9.5, 12.0, true);
                p.m(6.5, 12.8);
                p.arc(17.5, 12.8, 7.8, true);
                p.m(9.5, 16.0);
                p.arc(14.5, 16.0, 3.6, true);
                p.circle(12.0, 19.0, 0.6);
                p.m(4.0, 4.0);
                p.l(20.0, 20.0);
            }
            Icon::Wifi => {
                p.m(3.5, 9.5);
                p.arc(20.5, 9.5, 12.0, true);
                p.m(6.5, 12.8);
                p.arc(17.5, 12.8, 7.8, true);
                p.m(9.5, 16.0);
                p.arc(14.5, 16.0, 3.6, true);
                p.circle(12.0, 19.0, 0.6);
            }
            Icon::Bluetooth => {
                p.m(7.0, 8.0);
                p.l(16.5, 16.0);
                p.l(12.0, 20.0);
                p.l(12.0, 4.0);
                p.l(16.5, 8.0);
                p.l(7.0, 16.0);
            }
            Icon::Contrast => {
                p.circle(12.0, 12.0, 8.0);
                p.m(12.0, 4.0);
                p.l(12.0, 20.0);
                p.m(12.0, 8.0);
                p.l(15.5, 6.0);
                p.m(12.0, 12.0);
                p.l(19.0, 9.5);
                p.m(12.0, 16.0);
                p.l(18.0, 14.5);
            }
            Icon::Snip => {
                p.circle(7.0, 17.0, 2.6);
                p.circle(17.0, 17.0, 2.6);
                p.m(8.8, 15.0);
                p.l(17.0, 4.5);
                p.m(15.2, 15.0);
                p.l(7.0, 4.5);
            }
            Icon::Lock => {
                p.m(6.0, 11.0);
                p.l(18.0, 11.0);
                p.l(18.0, 20.0);
                p.l(6.0, 20.0);
                p.end(true);
                p.m(8.5, 11.0);
                p.l(8.5, 8.0);
                p.arc(15.5, 8.0, 3.5, true);
                p.l(15.5, 11.0);
            }
            Icon::Gear => {
                p.circle(12.0, 12.0, 3.0);
                // Eight teeth around a ring.
                for k in 0..8 {
                    let a = k as f32 * std::f32::consts::FRAC_PI_4;
                    let (s, c) = a.sin_cos();
                    p.m(12.0 + c * 6.2, 12.0 + s * 6.2);
                    p.l(12.0 + c * 8.6, 12.0 + s * 8.6);
                }
                p.circle(12.0, 12.0, 6.2);
            }
            Icon::Glass => {
                // Two overlapping panes.
                p.m(4.0, 4.5);
                p.l(15.0, 4.5);
                p.l(15.0, 15.5);
                p.l(4.0, 15.5);
                p.end(true);
                p.m(9.0, 9.0);
                p.l(20.0, 9.0);
                p.l(20.0, 20.0);
                p.l(9.0, 20.0);
                p.end(true);
            }
            Icon::Search => {
                p.circle(10.5, 10.5, 5.5);
                p.m(14.5, 14.5);
                p.l(19.5, 19.5);
            }
            Icon::Text => {
                for (y, w) in [(7.0, 14.0), (11.0, 14.0), (15.0, 14.0), (19.0, 8.0)] {
                    p.m(5.0, y - 1.0);
                    p.l(5.0 + w, y - 1.0);
                }
            }
            Icon::Clipboard => {
                p.m(9.0, 5.5);
                p.l(6.0, 5.5);
                p.l(6.0, 20.0);
                p.l(18.0, 20.0);
                p.l(18.0, 5.5);
                p.l(15.0, 5.5);
                p.m(9.0, 4.0);
                p.l(15.0, 4.0);
                p.l(15.0, 7.0);
                p.l(9.0, 7.0);
                p.end(true);
                p.m(9.0, 11.5);
                p.l(15.0, 11.5);
                p.m(9.0, 15.0);
                p.l(13.0, 15.0);
            }
            Icon::Sliders => {
                for (y, kx) in [(7.0, 9.0), (12.0, 15.0), (17.0, 10.0)] {
                    p.m(4.0, y);
                    p.l(kx - 2.0, y);
                    p.m(kx + 2.0, y);
                    p.l(20.0, y);
                    p.circle(kx, y, 2.0);
                }
            }
        }
        p.end(false);
        sink.Close()?;
        Ok(geo)
    }
}

pub fn round_stroke(factory: &ID2D1Factory1) -> Result<ID2D1StrokeStyle1> {
    let props = D2D1_STROKE_STYLE_PROPERTIES1 {
        startCap: D2D1_CAP_STYLE_ROUND,
        endCap: D2D1_CAP_STYLE_ROUND,
        dashCap: D2D1_CAP_STYLE_ROUND,
        lineJoin: D2D1_LINE_JOIN_ROUND,
        miterLimit: 1.0,
        dashStyle: D2D1_DASH_STYLE_SOLID,
        dashOffset: 0.0,
        transformType: D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
    };
    unsafe { factory.CreateStrokeStyle(&props, None) }
}

#[allow(clippy::too_many_arguments)]
/// Draws `icon` in a `size`×`size` box with its top-left at (`x`, `y`).
pub fn draw(
    dc: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    stroke: &ID2D1StrokeStyle1,
    brush: &ID2D1SolidColorBrush,
    icon: Icon,
    x: f32,
    y: f32,
    size: f32,
) -> Result<()> {
    let geo = geometry(factory, icon)?;
    let k = size / 24.0;
    unsafe {
        let mut saved = Matrix3x2::default();
        dc.GetTransform(&mut saved);
        let local = Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: x, M32: y };
        dc.SetTransform(&(local * saved));
        dc.DrawGeometry(&geo, brush, STROKE / k, stroke);
        dc.SetTransform(&saved);
    }
    Ok(())
}

/// Battery: outline, terminal nub, fill for the charge level, and a bolt
/// when charging. `x`, `y` is the top-left of a 24x12 body.
#[allow(clippy::too_many_arguments)]
pub fn battery(
    dc: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    brush: &ID2D1SolidColorBrush,
    x: f32,
    y: f32,
    pct: u8,
    charging: bool,
    fill: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
) -> Result<()> {
    use crate::render::color;
    let rr = |x: f32, y: f32, w: f32, h: f32, r: f32| D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h },
        radiusX: r,
        radiusY: r,
    };
    let (w, h) = (24.0, 12.0);
    unsafe {
        brush.SetColor(&color::with_alpha(color::TEXT, 0.45));
        dc.DrawRoundedRectangle(&rr(x + 0.75, y + 0.75, w - 1.5, h - 1.5, 3.5), brush, 1.5, None);
        dc.FillRoundedRectangle(&rr(x + w + 1.0, y + 3.5, 2.0, 5.0, 1.0), brush);
        let inner = (w - 5.0) * (pct.min(100) as f32 / 100.0);
        if inner > 0.5 {
            brush.SetColor(&fill);
            dc.FillRoundedRectangle(&rr(x + 2.5, y + 2.5, inner.max(2.0), h - 5.0, 1.5), brush);
        }
        if charging {
            let geo = factory.CreatePathGeometry()?;
            let s = geo.Open()?;
            let (cx, cy) = (x + w * 0.5, y + h * 0.5);
            s.BeginFigure(v(cx + 1.0, cy - 6.5), D2D1_FIGURE_BEGIN_FILLED);
            for (dx, dy) in [(-4.0, 1.0), (-0.5, 1.0), (-1.0, 6.5), (4.0, -1.0), (0.5, -1.0)] {
                s.AddLine(v(cx + dx, cy + dy));
            }
            s.EndFigure(D2D1_FIGURE_END_CLOSED);
            s.Close()?;
            brush.SetColor(&color::BODY);
            dc.DrawGeometry(&geo, brush, 2.0, None);
            brush.SetColor(&color::TEXT);
            dc.FillGeometry(&geo, brush, None);
        }
    }
    Ok(())
}

/// Solid transport glyphs (play, pause, previous, next) for the player's
/// main controls, with softly rounded corners.
pub fn fill(dc: &ID2D1DeviceContext, factory: &ID2D1Factory1, brush: &ID2D1SolidColorBrush, icon: Icon, x: f32, y: f32, size: f32) -> Result<()> {
    let k = size / 24.0;
    let tri = |s: &ID2D1GeometrySink, pts: [(f32, f32); 3]| unsafe {
        s.BeginFigure(v(x + pts[0].0 * k, y + pts[0].1 * k), D2D1_FIGURE_BEGIN_FILLED);
        s.AddLine(v(x + pts[1].0 * k, y + pts[1].1 * k));
        s.AddLine(v(x + pts[2].0 * k, y + pts[2].1 * k));
        s.EndFigure(D2D1_FIGURE_END_CLOSED);
    };
    unsafe {
        let geo = factory.CreatePathGeometry()?;
        let s = geo.Open()?;
        s.SetFillMode(D2D1_FILL_MODE_WINDING);
        match icon {
            Icon::Pause => {
                for x0 in [6.5f32, 14.0] {
                    s.BeginFigure(v(x + x0 * k, y + 5.0 * k), D2D1_FIGURE_BEGIN_FILLED);
                    s.AddLine(v(x + (x0 + 3.5) * k, y + 5.0 * k));
                    s.AddLine(v(x + (x0 + 3.5) * k, y + 19.0 * k));
                    s.AddLine(v(x + x0 * k, y + 19.0 * k));
                    s.EndFigure(D2D1_FIGURE_END_CLOSED);
                }
            }
            Icon::Next => {
                tri(&s, [(3.0, 6.5), (12.0, 12.0), (3.0, 17.5)]);
                tri(&s, [(12.0, 6.5), (21.0, 12.0), (12.0, 17.5)]);
            }
            Icon::Prev => {
                tri(&s, [(21.0, 6.5), (12.0, 12.0), (21.0, 17.5)]);
                tri(&s, [(12.0, 6.5), (3.0, 12.0), (12.0, 17.5)]);
            }
            _ => tri(&s, [(7.0, 4.5), (19.5, 12.0), (7.0, 19.5)]),
        }
        s.Close()?;
        dc.FillGeometry(&geo, brush, None);
        // A same-colour stroke with round joins softens the corners.
        let props = D2D1_STROKE_STYLE_PROPERTIES1 { lineJoin: D2D1_LINE_JOIN_ROUND, ..Default::default() };
        let round = factory.CreateStrokeStyle(&props, None)?;
        dc.DrawGeometry(&geo, brush, 2.2 * k, &round);
    }
    Ok(())
}
