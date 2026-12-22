//! Closed-form damped springs tuned for fluid, zero-jerk ease-in motion.

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub pos: f32,
    pub vel: f32,
    pub target: f32,
    omega: f32,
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
        (self.pos - self.target).abs() < 0.25 && self.vel.abs() < 1.2
    }
}

/// 3rd-order fluid spring: a critically damped input pre-filter feeds the
/// physical spring so every expansion/collapse launches with genuine zero-jerk
/// ease-in, glides effortlessly through the middle, cushions to rest, and
/// remains 100% velocity-continuous when interrupted mid-flight.
#[derive(Clone, Copy, Debug)]
pub struct FluidSpring {
    pub pos: f32,
    pub vel: f32,
    pub target: f32,
    lead: f32,
    lead_rate: f32,
    omega: f32,
    zeta: f32,
}

impl FluidSpring {
    pub fn new(v: f32, omega: f32, zeta: f32, lead_rate: f32) -> Self {
        FluidSpring {
            pos: v,
            vel: 0.0,
            target: v,
            lead: v,
            lead_rate,
            omega,
            zeta: zeta.clamp(0.1, 1.0),
        }
    }

    pub fn snap(&mut self, v: f32) {
        self.pos = v;
        self.lead = v;
        self.target = v;
        self.vel = 0.0;
    }

    pub fn step(&mut self, dt: f32) {
        if self.settled() {
            self.pos = self.target;
            self.lead = self.target;
            self.vel = 0.0;
            return;
        }
        // Substep at <= 4ms so the cascaded lead+spring is virtually frame-rate independent.
        let mut rem = dt.max(0.0);
        while rem > 0.0 {
            let h = rem.min(0.004);
            rem -= h;
            let k = 1.0 - (-self.lead_rate * h).exp();
            self.lead += (self.target - self.lead) * k;
            let mut inner = Spring {
                pos: self.pos,
                vel: self.vel,
                target: self.lead,
                omega: self.omega,
                zeta: self.zeta,
            };
            // Step even when `pos` is transiently near `lead` at launch.
            let w = inner.omega;
            let x0 = inner.pos - inner.target;
            let (x, v) = if inner.zeta >= 0.999 {
                let c2 = inner.vel + w * x0;
                let e = (-w * h).exp();
                ((x0 + c2 * h) * e, (c2 - w * (x0 + c2 * h)) * e)
            } else {
                let z = inner.zeta;
                let wd = w * (1.0 - z * z).sqrt();
                let a = x0;
                let b = (inner.vel + z * w * x0) / wd;
                let e = (-z * w * h).exp();
                let (s, c) = (wd * h).sin_cos();
                let x = e * (a * c + b * s);
                let v = e * ((b * wd - z * w * a) * c - (a * wd + z * w * b) * s);
                (x, v)
            };
            inner.pos = inner.target + x;
            inner.vel = v;
            self.pos = inner.pos;
            self.vel = inner.vel;
        }
        if self.settled() {
            self.pos = self.target;
            self.lead = self.target;
            self.vel = 0.0;
        }
    }

    pub fn settled(&self) -> bool {
        (self.pos - self.target).abs() < 0.25
            && (self.lead - self.target).abs() < 0.35
            && self.vel.abs() < 1.2
    }
}

/// Notch body dimensions + sliding navbar, sub-nav, and accent pill springs.
#[derive(Debug)]
pub struct NotchAnim {
    pub w: FluidSpring,
    pub h: FluidSpring,
    pub tab_x: Spring,
    pub tab_w: Spring,
    pub sub_x: Spring,
    pub sub_w: Spring,
    pub accent_x: Spring,
    pub accent_w: Spring,
    pub pill_meter: Spring,
}

impl NotchAnim {
    pub fn new(w: f32, h: f32) -> Self {
        // Gentle zero-jerk ease-in pre-filter (`lead_rate = 25`) feeding a
        // silky, lightly cushioned body spring (~480-560ms settle, zero bounce).
        NotchAnim {
            w: FluidSpring::new(w, 15.2, 0.87, 25.0),
            h: FluidSpring::new(h, 15.8, 0.85, 25.0),
            tab_x: Spring::springy(0.0, 20.0, 0.88),
            tab_w: Spring::springy(36.0, 20.0, 0.88),
            sub_x: Spring::springy(0.0, 20.0, 0.88),
            sub_w: Spring::springy(72.0, 20.0, 0.88),
            accent_x: Spring::springy(0.0, 22.0, 0.88),
            accent_w: Spring::springy(52.0, 22.0, 0.88),
            pill_meter: Spring::springy(0.0, 26.0, 0.92),
        }
    }

    pub fn set_pill_meter(&mut self, v: f32, instant: bool) {
        let v = (v * 100.0).clamp(0.0, 100.0);
        if instant {
            self.pill_meter.snap(v);
        } else {
            self.pill_meter.target = v;
        }
    }

    pub fn pill_meter_val(&self) -> f32 {
        (self.pill_meter.pos / 100.0).clamp(0.0, 1.0)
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

    pub fn set_tab_target(&mut self, x: f32, w: f32, instant: bool) {
        if instant {
            self.tab_x.snap(x);
            self.tab_w.snap(w);
        } else {
            self.tab_x.target = x;
            self.tab_w.target = w;
        }
    }

    pub fn set_sub_target(&mut self, x: f32, w: f32, instant: bool) {
        if instant {
            self.sub_x.snap(x);
            self.sub_w.snap(w);
        } else {
            self.sub_x.target = x;
            self.sub_w.target = w;
        }
    }

    pub fn set_accent_target(&mut self, x: f32, w: f32, instant: bool) {
        if instant {
            self.accent_x.snap(x);
            self.accent_w.snap(w);
        } else {
            self.accent_x.target = x;
            self.accent_w.target = w;
        }
    }

    pub fn step(&mut self, dt: f32) {
        self.w.step(dt);
        self.h.step(dt);
        self.tab_x.step(dt);
        self.tab_w.step(dt);
        self.sub_x.step(dt);
        self.sub_w.step(dt);
        self.accent_x.step(dt);
        self.accent_w.step(dt);
        self.pill_meter.step(dt);
    }

    pub fn settled(&self) -> bool {
        self.w.settled()
            && self.h.settled()
            && self.tab_x.settled()
            && self.tab_w.settled()
            && self.sub_x.settled()
            && self.sub_w.settled()
            && self.accent_x.settled()
            && self.accent_w.settled()
            && self.pill_meter.settled()
    }

    pub fn sub_moving(&self) -> bool {
        !self.sub_x.settled()
            || !self.sub_w.settled()
            || !self.accent_x.settled()
            || !self.accent_w.settled()
    }

    pub fn body_in_flight(&self) -> bool {
        !self.w.settled() || !self.h.settled()
    }

    pub fn size(&self) -> (f32, f32) {
        (self.w.pos, self.h.pos)
    }

    pub fn target(&self) -> (f32, f32) {
        (self.w.target, self.h.target)
    }
}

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
    fn notch_settles_snappily_under_700ms() {
        let mut a = NotchAnim::new(272.0, 34.0);
        a.set_target(480.0, 256.0, false);
        let mut t = 0.0;
        while t < 0.72 {
            a.step(1.0 / 120.0);
            t += 1.0 / 120.0;
        }
        assert!(a.settled(), "w={} h={} vw={} vh={}", a.w.pos, a.h.pos, a.w.vel, a.h.vel);
    }

    #[test]
    fn fluid_spring_has_genuine_ease_in_and_midflight_continuity() {
        let mut s = FluidSpring::new(34.0, 15.0, 0.85, 23.0);
        s.target = 256.0;
        // First 16ms should launch gently (true ease-in, < 5% of total travel)
        s.step(1.0 / 60.0);
        let early = (s.pos - 34.0) / (256.0 - 34.0);
        assert!(early > 0.0 && early < 0.05, "expected gentle ease-in, got {early:.4}");
        let v_early = s.vel;
        // Peak velocity builds smoothly by ~90ms
        for _ in 0..4 {
            s.step(1.0 / 60.0);
        }
        assert!(s.vel > v_early * 2.0, "expected acceleration after ease-in: {v_early} -> {}", s.vel);
        // Interrupting mid-flight reverses smoothly without position jump
        let before = s.pos;
        s.target = 34.0;
        s.step(1.0 / 60.0);
        assert!((s.pos - before).abs() < 30.0);
    }

    #[test]
    fn frame_rate_independent() {
        let mut a = Spring::springy(34.0, 16.8, 0.86);
        let mut b = Spring::springy(34.0, 16.8, 0.86);
        a.target = 256.0;
        b.target = 256.0;
        for _ in 0..8 {
            a.step(1.0 / 30.0);
        }
        for _ in 0..64 {
            b.step(1.0 / 240.0);
        }
        assert!((a.pos - b.pos).abs() < 0.01, "{} vs {}", a.pos, b.pos);
    }

    #[test]
    fn huge_dt_is_stable() {
        let mut s = Spring::new(0.0, 16.0);
        s.target = 200.0;
        s.step(5.0);
        assert!(s.pos.is_finite() && (s.pos - 200.0).abs() < 0.5);
    }
}
