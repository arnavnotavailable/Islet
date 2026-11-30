//! Damped springs for the shape morph.
//!
//! Stepped with the closed-form solution, so they are exact at any frame rate
//! and stable for large `dt`. The notch uses a lightly underdamped spring
//! (a few percent of overshoot) for a liquid, springy feel; `zeta = 1` gives
//! the critically damped curve that never overshoots. When
//! retargeted mid-flight they carry their velocity, so rapid hover in/out
//! morphs continuously from wherever the shape currently is.

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub pos: f32,
    pub vel: f32,
    pub target: f32,
    /// Natural frequency (rad/s). ~22 settles visibly in ~300 ms.
    omega: f32,
    /// Damping ratio: 1 = critically damped, < 1 = springy.
    zeta: f32,
}

impl Spring {
    pub fn new(v: f32, omega: f32) -> Self {
        Spring { pos: v, vel: 0.0, target: v, omega, zeta: 1.0 }
    }

    pub fn springy(v: f32, omega: f32, zeta: f32) -> Self {
        Spring { pos: v, vel: 0.0, target: v, omega, zeta: zeta.clamp(0.1, 1.0) }
    }

    pub fn snap(&mut self, v: f32) {
        self.pos = v;
        self.target = v;
        self.vel = 0.0;
    }

    pub fn step(&mut self, dt: f32) {
        if self.settled() {
            self.pos = self.target;
            self.vel = 0.0;
            return;
        }
        let w = self.omega;
        let x0 = self.pos - self.target;
        let (x, v) = if self.zeta >= 0.999 {
            let c2 = self.vel + w * x0;
            let e = (-w * dt).exp();
            ((x0 + c2 * dt) * e, (c2 - w * (x0 + c2 * dt)) * e)
        } else {
            // Underdamped: x(t) = e^(-z w t) (A cos(wd t) + B sin(wd t)).
            let z = self.zeta;
            let wd = w * (1.0 - z * z).sqrt();
            let a = x0;
            let b = (self.vel + z * w * x0) / wd;
            let e = (-z * w * dt).exp();
            let (s, c) = (wd * dt).sin_cos();
            let x = e * (a * c + b * s);
            let v = e * ((b * wd - z * w * a) * c - (a * wd + z * w * b) * s);
            (x, v)
        };
        self.pos = self.target + x;
        self.vel = v;
        if self.settled() {
            self.pos = self.target;
            self.vel = 0.0;
        }
    }

    pub fn settled(&self) -> bool {
        (self.pos - self.target).abs() < 0.2 && self.vel.abs() < 2.0
    }
}

/// The notch body: width and height in logical (96-DPI) pixels.
#[derive(Debug)]
pub struct NotchAnim {
    pub w: Spring,
    pub h: Spring,
}

impl NotchAnim {
    pub fn new(w: f32, h: f32) -> Self {
        // Height settles a touch faster than width, which reads as "pouring" open.
        // Lightly underdamped: a small overshoot, a touch more in height than width.
        NotchAnim { w: Spring::springy(w, 12.0, 0.84), h: Spring::springy(h, 13.5, 0.78) }
    }

    pub fn set_target(&mut self, w: f32, h: f32, instant: bool) {
        if instant {
            self.w.snap(w);
            self.h.snap(h);
        } else {
            self.w.target = w;
            self.h.target = h;
        }
    }

    pub fn step(&mut self, dt: f32) {
        self.w.step(dt);
        self.h.step(dt);
    }

    pub fn settled(&self) -> bool {
        self.w.settled() && self.h.settled()
    }

    /// Combined speed of the morph in logical px/s.
    pub fn speed(&self) -> f32 {
        (self.w.vel * self.w.vel + self.h.vel * self.h.vel).sqrt()
    }

    pub fn size(&self) -> (f32, f32) {
        (self.w.pos, self.h.pos)
    }
    pub fn target(&self) -> (f32, f32) {
        (self.w.target, self.h.target)
    }
}

/// Smooth 0..1 ramp between `a` and `b`.
pub fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &mut Spring, secs: f32, dt: f32) -> f32 {
        let mut peak = s.pos;
        let mut t = 0.0;
        while t < secs {
            s.step(dt);
            peak = peak.max(s.pos);
            t += dt;
        }
        peak
    }

    #[test]
    fn settles_without_overshoot_from_rest() {
        let mut s = Spring::new(0.0, 21.0);
        s.target = 300.0;
        let peak = run(&mut s, 1.0, 1.0 / 60.0);
        assert!(s.settled());
        assert_eq!(s.pos, 300.0);
        assert!(peak <= 300.0 * 1.02, "overshoot {peak}");
    }

    #[test]
    fn mostly_there_by_360ms() {
        let mut s = Spring::new(0.0, 21.0);
        s.target = 100.0;
        run(&mut s, 0.36, 1.0 / 60.0);
        assert!(s.pos > 95.0, "{}", s.pos);
    }

    #[test]
    fn frame_rate_independent() {
        let mut a = Spring::new(0.0, 21.0);
        let mut b = Spring::new(0.0, 21.0);
        a.target = 100.0;
        b.target = 100.0;
        run(&mut a, 0.2, 1.0 / 30.0);
        run(&mut b, 0.2, 1.0 / 240.0);
        assert!((a.pos - b.pos).abs() < 1.5, "{} vs {}", a.pos, b.pos);
    }

    #[test]
    fn retarget_midflight_is_continuous() {
        let mut s = Spring::new(0.0, 21.0);
        s.target = 100.0;
        run(&mut s, 0.1, 1.0 / 60.0);
        let before = s.pos;
        s.target = 0.0;
        s.step(1.0 / 60.0);
        assert!((s.pos - before).abs() < 10.0);
        run(&mut s, 1.0, 1.0 / 60.0);
        assert_eq!(s.pos, 0.0);
    }

    #[test]
    fn springy_overshoots_gently_and_settles() {
        let mut s = Spring::springy(0.0, 22.0, 0.70);
        s.target = 100.0;
        let peak = run(&mut s, 1.5, 1.0 / 60.0);
        assert!(peak > 100.5 && peak < 106.0, "peak {peak}");
        assert!(s.settled());
    }

    #[test]
    fn huge_dt_is_stable() {
        let mut s = Spring::new(0.0, 21.0);
        s.target = 50.0;
        s.step(5.0);
        assert!(s.pos.is_finite() && (s.pos - 50.0).abs() < 0.5);
    }
}
