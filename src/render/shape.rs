//! The notch silhouette: flush top edge, concave top ears (`EAR = 12px`),
//! and deeply rounded liquid bottom corners.

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::Vector2;

/// Radius of the concave top ears, logical pixels.
pub const EAR: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub radius: f32,
}

/// Liquid corner curve: smooth pill when resting (~16.6px) and tighter,
/// MacBook-proportioned lower corners when expanded (~30px compact / ~33px bulk).
pub fn metrics(w: f32, h: f32) -> Metrics {
    let radius = (14.5 + 0.062 * h).min(h * 0.5).min(w * 0.5).max(1.0);
    Metrics { radius }
}

fn pt(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

/// One concave top ear (`e`x`e` minus quarter-circle) with a 2px overlap lip
/// onto the body so fractional DPI scaling never shows a hairline seam.
pub fn ear(factory: &ID2D1Factory1, e: f32, right: bool) -> Result<ID2D1PathGeometry1> {
    let arc = |to: Vector2| D2D1_ARC_SEGMENT {
        point: to,
        size: D2D_SIZE_F { width: e, height: e },
        rotationAngle: 0.0,
        sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
        arcSize: D2D1_ARC_SIZE_SMALL,
    };
    unsafe {
        let geo = factory.CreatePathGeometry()?;
        let sink = geo.Open()?;
        sink.BeginFigure(pt(0.0, 0.0), D2D1_FIGURE_BEGIN_FILLED);
        if !right {
            sink.AddLine(pt(e + 2.0, 0.0));
            sink.AddLine(pt(e + 2.0, e));
            sink.AddLine(pt(e, e));
            sink.AddArc(&arc(pt(0.0, 0.0)));
        } else {
            sink.AddLine(pt(e + 2.0, 0.0));
            sink.AddArc(&arc(pt(2.0, e)));
            sink.AddLine(pt(0.0, e));
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        Ok(geo)
    }
}

/// Builds the entire notch silhouette as one closed Direct2D path geometry
/// in pixel coordinates centered at `cx`, flush with `y = 0` (extended `top` px above).
pub fn outline(
    factory: &ID2D1Factory1,
    cx: f32,
    w: f32,
    h: f32,
    ear: f32,
    r: f32,
    top: f32,
) -> Result<ID2D1PathGeometry1> {
    let (l, rt) = (cx - w * 0.5, cx + w * 0.5);
    let r = r.min(h * 0.5).min(w * 0.5).max(0.5);
    let e = ear.min(h * 0.45).max(0.5);
    let arc = |to: Vector2, rad: f32, cw: bool| D2D1_ARC_SEGMENT {
        point: to,
        size: D2D_SIZE_F { width: rad, height: rad },
        rotationAngle: 0.0,
        sweepDirection: if cw {
            D2D1_SWEEP_DIRECTION_CLOCKWISE
        } else {
            D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
        },
        arcSize: D2D1_ARC_SIZE_SMALL,
    };
    unsafe {
        let geo = factory.CreatePathGeometry()?;
        let s = geo.Open()?;
        s.BeginFigure(pt(l - e, -top), D2D1_FIGURE_BEGIN_FILLED);
        s.AddLine(pt(l - e, 0.0));
        // Left concave ear from screen edge onto left wall
        s.AddArc(&arc(pt(l, e), e, true));
        s.AddLine(pt(l, h - r));
        // Bottom-left rounded corner
        s.AddArc(&arc(pt(l + r, h), r, false));
        s.AddLine(pt(rt - r, h));
        // Bottom-right rounded corner
        s.AddArc(&arc(pt(rt, h - r), r, false));
        s.AddLine(pt(rt, e));
        // Right concave ear back up to screen edge
        s.AddArc(&arc(pt(rt + e, 0.0), e, true));
        s.AddLine(pt(rt + e, -top));
        s.EndFigure(D2D1_FIGURE_END_CLOSED);
        s.Close()?;
        Ok(geo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radius_matches_liquid_curve_and_clamps() {
        assert!((metrics(180.0, 34.0).radius - (14.5 + 0.062 * 34.0)).abs() < 0.05);
        assert!((metrics(480.0, 256.0).radius - (14.5 + 0.062 * 256.0)).abs() < 0.05);
        assert!((metrics(680.0, 292.0).radius - (14.5 + 0.062 * 292.0)).abs() < 0.05);
        for &(w, h) in &[(180.0, 34.0), (480.0, 256.0), (680.0, 292.0), (216.0, 44.0), (30.0, 80.0)] {
            let m = metrics(w, h);
            assert!(m.radius <= h * 0.5 + 0.01);
            assert!(m.radius <= w * 0.5 + 0.01);
            assert!(m.radius >= 1.0);
        }
    }
}
