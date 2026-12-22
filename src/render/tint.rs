//! Album-color tint: opaque desaturated hue shift keeping text readable.

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

/// Max RGB channel for the opaque bezel tint (`PLAN.md`: `<= 0.16`).
const BODY_MAX: f32 = 0.16;

pub fn body(c: D2D1_COLOR_F) -> D2D1_COLOR_F {
    let max = c.r.max(c.g).max(c.b).max(1e-6);
    let k = BODY_MAX / max;
    // Slight desaturation toward obsidian (#070709) for a calm hardware finish.
    let base = D2D1_COLOR_F { r: 0x07 as f32 / 255.0, g: 0x07 as f32 / 255.0, b: 0x09 as f32 / 255.0, a: 1.0 };
    let hue = D2D1_COLOR_F { r: c.r * k, g: c.g * k, b: c.b * k, a: 1.0 };
    mix(base, hue, 0.72)
}

pub fn mix(a: D2D1_COLOR_F, b: D2D1_COLOR_F, t: f32) -> D2D1_COLOR_F {
    let t = t.clamp(0.0, 1.0);
    D2D1_COLOR_F {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_stays_dark_and_keeps_hue() {
        let b = body(D2D1_COLOR_F { r: 0.9, g: 0.45, b: 0.1, a: 1.0 });
        assert!(b.r <= BODY_MAX + 1e-4);
        assert!(b.r > b.g && b.g > b.b);
        assert_eq!(b.a, 1.0);
    }

    #[test]
    fn mix_clamps_endpoints() {
        let (a, b) = (
            D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
            D2D1_COLOR_F { r: 0.2, g: 0.1, b: 0.0, a: 1.0 },
        );
        assert_eq!(mix(a, b, -1.0), a);
        assert_eq!(mix(a, b, 2.0), b);
    }
}
