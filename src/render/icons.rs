//! Unified 24x24 monoline icon set (`stroke = 1.5`, round caps & joins) matching `draft.html`.

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::Vector2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Music,
    Calendar,
    Sparkle,
    Tray,
    Controls,
    Settings,
    Play,
    Pause,
    Prev,
    Next,
    Speaker,
    Muted,
    Lyrics,
    Wifi,
    Bluetooth,
    Moon,
    Glass,
    Bulk,
    Eye,
    Snip,
    Lock,
    Sleep,
    Pin,
    Close,
    Check,
    Camera,
    Mic,
    Battery,
    Brightness,
    Keyboard,
    Phone,
    Bell,
    External,
    ChevronLeft,
    ChevronRight,
    Plus,
    Trash,
    Clipboard,
    Timer,
    Monitor,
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

/// Draws `icon` centered at `(cx, cy)` with box side `size` (logical px).
#[allow(clippy::too_many_arguments)]
pub fn draw(
    dc: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    stroke: &ID2D1StrokeStyle1,
    brush: &ID2D1Brush,
    icon: Icon,
    cx: f32,
    cy: f32,
    size: f32,
) {
    let s = size / 24.0;
    let ox = cx - size * 0.5;
    let oy = cy - size * 0.5;
    let p = |x: f32, y: f32| Vector2 { X: ox + x * s, Y: oy + y * s };
    let sw = (1.65 * s).max(1.1);

    let line = |x1: f32, y1: f32, x2: f32, y2: f32| unsafe {
        dc.DrawLine(p(x1, y1), p(x2, y2), brush, sw, stroke);
    };
    let circle = |x: f32, y: f32, r: f32| unsafe {
        dc.DrawEllipse(&D2D1_ELLIPSE { point: p(x, y), radiusX: r * s, radiusY: r * s }, brush, sw, stroke);
    };
    let fill_circle = |x: f32, y: f32, r: f32| unsafe {
        dc.FillEllipse(&D2D1_ELLIPSE { point: p(x, y), radiusX: r * s, radiusY: r * s }, brush);
    };
    let rrect = |x: f32, y: f32, w: f32, h: f32, r: f32| unsafe {
        dc.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: ox + x * s, top: oy + y * s, right: ox + (x + w) * s, bottom: oy + (y + h) * s },
                radiusX: r * s,
                radiusY: r * s,
            },
            brush,
            sw,
            stroke,
        );
    };
    let poly = |pts: &[(f32, f32)], closed: bool, filled: bool| {
        if pts.len() < 2 {
            return;
        }
        unsafe {
            let Ok(geo) = factory.CreatePathGeometry() else { return };
            let Ok(sink) = geo.Open() else { return };
            sink.BeginFigure(p(pts[0].0, pts[0].1), if filled { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW });
            for &(x, y) in &pts[1..] {
                sink.AddLine(p(x, y));
            }
            sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            if sink.Close().is_ok() {
                if filled {
                    dc.FillGeometry(&geo, brush, None);
                } else {
                    dc.DrawGeometry(&geo, brush, sw, stroke);
                }
            }
        }
    };

    match icon {
        Icon::Music => {
            line(9.0, 17.0, 9.0, 6.0);
            line(9.0, 6.0, 19.0, 4.0);
            line(19.0, 4.0, 19.0, 15.0);
            circle(6.5, 17.5, 2.5);
            circle(16.5, 15.5, 2.5);
        }
        Icon::Calendar => {
            rrect(3.5, 5.0, 17.0, 15.5, 3.0);
            line(3.5, 10.0, 20.5, 10.0);
            line(8.0, 3.0, 8.0, 6.5);
            line(16.0, 3.0, 16.0, 6.5);
            fill_circle(8.5, 14.5, 1.0);
            fill_circle(12.0, 14.5, 1.0);
            fill_circle(15.5, 14.5, 1.0);
        }
        Icon::Sparkle => {
            poly(
                &[
                    (12.0, 3.0),
                    (14.3, 9.7),
                    (21.0, 12.0),
                    (14.3, 14.3),
                    (12.0, 21.0),
                    (9.7, 14.3),
                    (3.0, 12.0),
                    (9.7, 9.7),
                ],
                true,
                false,
            );
        }
        Icon::Tray => {
            poly(&[(3.5, 13.0), (5.5, 5.5), (18.5, 5.5), (20.5, 13.0), (20.5, 19.0), (3.5, 19.0)], true, false);
            poly(&[(3.5, 13.0), (8.5, 13.0), (9.8, 15.5), (14.2, 15.5), (15.5, 13.0), (20.5, 13.0)], false, false);
        }
        Icon::Controls => {
            line(4.0, 7.0, 20.0, 7.0);
            line(4.0, 17.0, 20.0, 17.0);
            line(4.0, 12.0, 20.0, 12.0);
            fill_circle(9.0, 7.0, 2.2);
            fill_circle(15.0, 12.0, 2.2);
            fill_circle(10.0, 17.0, 2.2);
        }
        Icon::Settings => {
            circle(12.0, 12.0, 3.3);
            circle(12.0, 12.0, 7.2);
            for i in 0..8 {
                let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                line(12.0 + a.cos() * 7.2, 12.0 + a.sin() * 7.2, 12.0 + a.cos() * 9.8, 12.0 + a.sin() * 9.8);
            }
        }
        Icon::Play => {
            poly(&[(7.5, 5.0), (19.5, 12.0), (7.5, 19.0)], true, true);
        }
        Icon::Pause => unsafe {
            let rr1 = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: ox + 6.5 * s, top: oy + 5.0 * s, right: ox + 10.2 * s, bottom: oy + 19.0 * s },
                radiusX: 1.5 * s,
                radiusY: 1.5 * s,
            };
            let rr2 = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: ox + 13.8 * s, top: oy + 5.0 * s, right: ox + 17.5 * s, bottom: oy + 19.0 * s },
                radiusX: 1.5 * s,
                radiusY: 1.5 * s,
            };
            dc.FillRoundedRectangle(&rr1, brush);
            dc.FillRoundedRectangle(&rr2, brush);
        },
        Icon::Prev => {
            line(6.0, 6.0, 6.0, 18.0);
            poly(&[(18.5, 6.0), (8.5, 12.0), (18.5, 18.0)], true, true);
        }
        Icon::Next => {
            line(18.0, 6.0, 18.0, 18.0);
            poly(&[(5.5, 6.0), (15.5, 12.0), (5.5, 18.0)], true, true);
        }
        Icon::Speaker => {
            poly(&[(4.5, 9.0), (8.5, 9.0), (13.5, 5.0), (13.5, 19.0), (8.5, 15.0), (4.5, 15.0)], true, false);
            poly(&[(16.5, 9.0), (18.0, 12.0), (16.5, 15.0)], false, false);
            poly(&[(19.0, 6.5), (21.0, 12.0), (19.0, 17.5)], false, false);
        }
        Icon::Muted => {
            poly(&[(4.5, 9.0), (8.5, 9.0), (13.5, 5.0), (13.5, 19.0), (8.5, 15.0), (4.5, 15.0)], true, false);
            line(16.5, 9.5, 20.5, 14.5);
            line(20.5, 9.5, 16.5, 14.5);
        }
        Icon::Lyrics => {
            line(4.0, 6.0, 15.0, 6.0);
            line(4.0, 11.0, 19.0, 11.0);
            line(4.0, 16.0, 13.0, 16.0);
            circle(18.0, 17.0, 2.0);
            line(20.0, 17.0, 20.0, 13.0);
        }
        Icon::Wifi => {
            fill_circle(12.0, 18.5, 1.3);
            poly(&[(8.5, 15.0), (12.0, 13.2), (15.5, 15.0)], false, false);
            poly(&[(5.5, 11.8), (12.0, 8.6), (18.5, 11.8)], false, false);
            poly(&[(2.8, 8.6), (12.0, 4.5), (21.2, 8.6)], false, false);
        }
        Icon::Bluetooth => {
            poly(&[(7.0, 8.0), (17.0, 16.0), (12.0, 20.5), (12.0, 3.5), (17.0, 8.0), (7.0, 16.0)], false, false);
        }
        Icon::Moon => {
            poly(&[(16.5, 3.5), (11.0, 6.0), (8.0, 11.5), (9.5, 17.0), (14.5, 20.0), (19.5, 17.5), (15.0, 16.2), (12.8, 11.5), (14.2, 6.5)], true, false);
        }
        Icon::Glass => {
            rrect(4.0, 4.0, 16.0, 16.0, 4.0);
            line(8.0, 16.0, 16.0, 8.0);
            line(8.0, 10.5, 10.5, 8.0);
        }
        Icon::Bulk => {
            rrect(3.0, 5.0, 18.0, 14.0, 3.5);
            line(12.0, 5.0, 12.0, 19.0);
        }
        Icon::Eye => {
            poly(&[(2.5, 12.0), (7.0, 7.0), (12.0, 5.8), (17.0, 7.0), (21.5, 12.0), (17.0, 17.0), (12.0, 18.2), (7.0, 17.0)], true, false);
            circle(12.0, 12.0, 2.8);
        }
        Icon::Snip => {
            circle(7.0, 17.0, 2.5);
            circle(17.0, 17.0, 2.5);
            line(8.8, 15.2, 18.0, 5.5);
            line(15.2, 15.2, 6.0, 5.5);
        }
        Icon::Lock => {
            rrect(5.0, 10.5, 14.0, 10.0, 2.5);
            poly(&[(8.0, 10.5), (8.0, 7.5), (9.5, 4.8), (14.5, 4.8), (16.0, 7.5), (16.0, 10.5)], false, false);
            fill_circle(12.0, 15.5, 1.3);
        }
        Icon::Sleep => {
            poly(&[(5.0, 7.0), (11.5, 7.0), (5.0, 15.0), (11.5, 15.0)], false, false);
            poly(&[(14.0, 11.0), (19.0, 11.0), (14.0, 17.5), (19.0, 17.5)], false, false);
        }
        Icon::Pin => {
            poly(&[(9.0, 4.0), (15.0, 4.0), (14.0, 10.5), (17.5, 13.5), (6.5, 13.5), (10.0, 10.5)], true, false);
            line(12.0, 13.5, 12.0, 20.5);
        }
        Icon::Close => {
            line(6.5, 6.5, 17.5, 17.5);
            line(17.5, 6.5, 6.5, 17.5);
        }
        Icon::Check => {
            poly(&[(5.0, 12.5), (10.0, 17.5), (19.0, 7.0)], false, false);
        }
        Icon::Camera => {
            rrect(3.5, 7.0, 17.0, 12.5, 3.0);
            circle(12.0, 13.2, 3.3);
            line(8.5, 7.0, 10.0, 4.8);
            line(10.0, 4.8, 14.0, 4.8);
            line(14.0, 4.8, 15.5, 7.0);
        }
        Icon::Mic => {
            rrect(9.0, 3.5, 6.0, 10.5, 3.0);
            poly(&[(6.0, 11.5), (6.0, 14.0), (9.0, 17.0), (15.0, 17.0), (18.0, 14.0), (18.0, 11.5)], false, false);
            line(12.0, 17.0, 12.0, 20.5);
            line(8.5, 20.5, 15.5, 20.5);
        }
        Icon::Battery => {
            rrect(3.0, 7.0, 16.5, 10.0, 2.5);
            line(21.2, 10.0, 21.2, 14.0);
        }
        Icon::Brightness => {
            circle(12.0, 12.0, 4.0);
            for i in 0..8 {
                let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                line(12.0 + a.cos() * 6.8, 12.0 + a.sin() * 6.8, 12.0 + a.cos() * 9.5, 12.0 + a.sin() * 9.5);
            }
        }
        Icon::Keyboard => {
            rrect(3.0, 6.0, 18.0, 12.0, 2.5);
            line(6.5, 10.0, 8.0, 10.0);
            line(11.0, 10.0, 12.5, 10.0);
            line(15.5, 10.0, 17.0, 10.0);
            line(7.5, 14.5, 16.5, 14.5);
        }
        Icon::Phone => {
            rrect(7.0, 3.0, 10.0, 18.0, 2.5);
            fill_circle(12.0, 17.8, 0.9);
        }
        Icon::Bell => {
            poly(&[(6.0, 16.0), (6.0, 10.5), (8.0, 6.0), (12.0, 4.5), (16.0, 6.0), (18.0, 10.5), (18.0, 16.0), (20.0, 17.5), (4.0, 17.5)], true, false);
            line(10.0, 20.0, 14.0, 20.0);
        }
        Icon::External => {
            poly(&[(14.0, 4.5), (19.5, 4.5), (19.5, 10.0)], false, false);
            line(19.5, 4.5, 10.5, 13.5);
            poly(&[(11.0, 6.0), (5.5, 6.0), (5.5, 18.5), (18.0, 18.5), (18.0, 13.0)], false, false);
        }
        Icon::ChevronLeft => {
            poly(&[(15.0, 6.0), (9.0, 12.0), (15.0, 18.0)], false, false);
        }
        Icon::ChevronRight => {
            poly(&[(9.0, 6.0), (15.0, 12.0), (9.0, 18.0)], false, false);
        }
        Icon::Plus => {
            line(12.0, 5.5, 12.0, 18.5);
            line(5.5, 12.0, 18.5, 12.0);
        }
        Icon::Trash => {
            line(4.5, 7.0, 19.5, 7.0);
            rrect(6.5, 7.0, 11.0, 13.0, 2.0);
            line(9.5, 4.5, 14.5, 4.5);
            line(10.0, 11.0, 10.0, 16.5);
            line(14.0, 11.0, 14.0, 16.5);
        }
        Icon::Clipboard => {
            rrect(5.5, 5.5, 13.0, 15.0, 2.5);
            rrect(9.0, 3.5, 6.0, 3.5, 1.2);
        }
        Icon::Timer => {
            circle(12.0, 13.0, 7.2);
            line(12.0, 13.0, 12.0, 9.0);
            line(12.0, 13.0, 15.0, 14.5);
            line(9.5, 3.2, 14.5, 3.2);
        }
        Icon::Monitor => {
            rrect(3.0, 4.0, 18.0, 12.5, 2.5);
            line(8.5, 20.0, 15.5, 20.0);
            line(12.0, 16.5, 12.0, 20.0);
        }
    }
}
