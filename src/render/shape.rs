//! The notch silhouette: flush top edge, concave "ears" that flare into the
//! screen edge, and large rounded bottom corners.
//!
//! The body outline is a composition clip (see `render::Renderer::set_shape`);
//! this module owns the geometry rules and draws the two ear pieces.

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::Vector2;

/// Radius of the concave top ears, logical pixels.
pub const EAR: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// Radius of the bottom corners.
    pub radius: f32,
}

pub fn metrics(w: f32, h: f32) -> Metrics {
    // Grows with height but stays well short of a full pill once open.
    let radius = (8.0 + h * 0.1).min(h * 0.5).min(w * 0.5).max(1.0);
    Metrics { radius }
}

fn pt(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

/// One ear in surface pixels: an `e`×`e` square minus a quarter circle, plus
/// a 1 px solid column on the side that overlaps the body.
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
            // Circle centred at (0, e): the body sits to the right.
            sink.AddLine(pt(e + 1.0, 0.0));
            sink.AddLine(pt(e + 1.0, e));
            sink.AddLine(pt(e, e));
            sink.AddArc(&arc(pt(0.0, 0.0)));
        } else {
            // Circle centred at (e + 1, e): the body sits to the left.
            sink.AddLine(pt(e + 1.0, 0.0));
            sink.AddArc(&arc(pt(1.0, e)));
            sink.AddLine(pt(0.0, e));
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        Ok(geo)
    }
}

/// The whole notch as one closed path, in pixels: body `w`×`h` centred on
/// `cx`, flush with y = 0 (extended `top` px above it), concave ears of
/// radius `ear` and bottom corners of radius `r`. Used as the glass mask.
pub fn outline(factory: &ID2D1Factory1, cx: f32, w: f32, h: f32, ear: f32, r: f32, top: f32) -> Result<ID2D1PathGeometry1> {
    let (l, rt) = (cx - w * 0.5, cx + w * 0.5);
    let r = r.min(h * 0.5).min(w * 0.5).max(0.5);
    let arc = |to: Vector2, rad: f32, cw: bool| D2D1_ARC_SEGMENT {
        point: to,
        size: D2D_SIZE_F { width: rad, height: rad },
        rotationAngle: 0.0,
        sweepDirection: if cw { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
        arcSize: D2D1_ARC_SIZE_SMALL,
    };
    unsafe {
        let geo = factory.CreatePathGeometry()?;
        let s = geo.Open()?;
        s.BeginFigure(pt(l - ear, -top), D2D1_FIGURE_BEGIN_FILLED);
        s.AddLine(pt(l - ear, 0.0));
        // Left ear: concave, from the screen edge down onto the body side.
        s.AddArc(&arc(pt(l, ear), ear, true));
        s.AddLine(pt(l, h - r));
        s.AddArc(&arc(pt(l + r, h), r, false));
        s.AddLine(pt(rt - r, h));
        s.AddArc(&arc(pt(rt, h - r), r, false));
        s.AddLine(pt(rt, ear));
        s.AddArc(&arc(pt(rt + ear, 0.0), ear, true));
        s.AddLine(pt(rt + ear, -top));
        s.EndFigure(D2D1_FIGURE_END_CLOSED);
        s.Close()?;
        Ok(geo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radius_fits_inside_the_body() {
        for &(w, h) in &[(170.0, 32.0), (80.0, 16.0), (440.0, 170.0), (340.0, 64.0), (30.0, 60.0)] {
            let m = metrics(w, h);
            assert!(m.radius <= h * 0.5 + 0.01, "{w}x{h}: {m:?}");
            assert!(m.radius <= w * 0.5 + 0.01);
            assert!(m.radius > 0.0);
        }
    }

    #[test]
    fn radius_grows_with_height() {
        assert!(metrics(440.0, 170.0).radius > metrics(170.0, 32.0).radius);
    }
}
