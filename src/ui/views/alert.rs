//! Alert pills: short, prioritized messages that take over the resting notch
//! (charging, low battery, camera in use, Quick Share...).
//!
//! Two layouts:
//! - the classic pill (lead glyph, title, detail, a value or up to two buttons),
//! - the large card used by Quick Share (`Mood` other than `Plain`): an icon
//!   tile, a divider, title / detail / a third row (verification code,
//!   progress bar or note) and icon buttons. It keeps one size through offer,
//!   progress and result, so state changes never resize the notch.
//!
//! Animation is a pure function of time plus a few eased values that `tick`
//! advances. The entrance plays once per pill (`born`); a state change on
//! the same pill (`mood_since`) only animates what is new. The app ticks the
//! view only while something moves (`tick_ms`).

use crate::render::anim::Spring;
use crate::render::color;
use crate::render::icons::{self, Icon};
use crate::render::text::{self, Style};
use crate::ui::*;
use std::time::Instant;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertKey {
    Plugged,
    Unplugged,
    BatteryLow,
    BatteryFull,
    Camera,
    Mic,
    /// Quick Share: the offer, then progress, then the result, in one slot.
    Share,
    /// Custom connector alert pill.
    Connector,
    Volume,
    Brightness,
    CapsLock,
    /// The default sound output changed.
    Output,
    /// Went offline, or came back.
    Network,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertAction {
    Dismiss,
    BatterySaver,
    PrivacySettings,
    ShareAccept,
    ShareDecline,
    ShareCancel,
    /// Show the received file in Explorer.
    ShareShow,
    ShareCopy,
    ShareOpen,
    /// The round "more" button: a small menu.
    ShareMore,
}

#[derive(Clone)]
pub enum Lead {
    Battery { pct: u8, charging: bool, fill: D2D1_COLOR_F },
    Icon(Icon, D2D1_COLOR_F),
    /// A level pill (volume, brightness): glyph, bar, percentage. `frac` 0..=1;
    /// `dim` greys the bar (muted).
    Level { icon: Icon, frac: f32, dim: bool },
}

/// What a pill is doing. Anything but `Plain` uses the large card.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Mood {
    #[default]
    Plain,
    /// Waiting for an answer: the tile pings.
    Offer,
    /// Work in progress, 0..=1: progress bar.
    Receiving(f32),
    Done,
    Failed,
}

impl Mood {
    fn same_kind(self, o: Mood) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&o)
    }
}

#[derive(Clone)]
pub struct Alert {
    pub key: AlertKey,
    pub lead: Lead,
    pub title: String,
    pub title_color: D2D1_COLOR_F,
    pub detail: String,
    pub value: Option<(String, D2D1_COLOR_F)>,
    pub actions: Vec<(&'static str, AlertAction)>,
    /// Auto-dismiss after this many ms; `None` stays until acted on.
    pub dismiss_ms: Option<u32>,
    /// One line at capsule height: title left, value and glyph right.
    pub slim: bool,
    pub mood: Mood,
    /// Large card: a verification code, shown in its own chip (never trimmed).
    pub code: Option<String>,
    /// Large card: the third line when there's no code or progress.
    pub note: String,
}

pub struct AlertView {
    pub alert: Option<Alert>,
    hover: Option<usize>,
    press: Option<usize>,
    /// When this pill appeared: drives the entrance.
    born: Instant,
    /// When the pill last changed state (offer -> receiving -> done).
    mood_since: Instant,
    /// When the current set of buttons appeared; they arm a moment later.
    buttons_since: Instant,
    last_tick: Instant,
    /// Progress as drawn, in percent, on a critically damped spring: the bar
    /// and ring glide between the phone's updates and never jump or overshoot.
    bar: Spring,
    hover_t: [f32; 3],
    press_t: [f32; 3],
    /// The state this pill just left: its text and buttons leave while the
    /// new ones arrive.
    prev: Option<Alert>,
    /// A press ripple: button, point, start.
    ripple: Option<(usize, f32, f32, Instant)>,
}

// Classic pill.
const H: f32 = 64.0;
const SLIM_H: f32 = 34.0;
const BTN_H: f32 = 28.0;
// Large card (Quick Share), after the reference design: a lead (frosted
// tile while asking, a progress ring once receiving), a divider, three rows,
// and pill buttons. Wider while it asks (two buttons and the menu).
const CARD_W: f32 = 580.0;
const CARD_W_SLIM: f32 = 500.0;
const CARD_H: f32 = 78.0;
const CARD_CY: f32 = CARD_H * 0.5 + 1.0;
const PAD: f32 = 18.0;
const LEAD: f32 = 46.0;
const TILE_R: f32 = 13.0;
const DIVIDER_X: f32 = PAD + LEAD + 13.0;
const TEXT_X: f32 = DIVIDER_X + 13.0;
const CARD_BTN_H: f32 = 32.0;
/// Accept's coral, a touch redder than the accent, as in the design.
const CORAL: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.910, g: 0.353, b: 0.251, a: 1.0 };
/// Buttons ignore clicks this long after they appear, so a double click on
/// Accept can't land on the Cancel that replaces it in the same spot.
const ARM_S: f32 = 0.4;

fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn rr(x: f32, y: f32, w: f32, h: f32, r: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: r, radiusY: r }
}

// ---- easing ------------------------------------------------------------------

fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

fn ease_out_cubic(x: f32) -> f32 {
    1.0 - (1.0 - clamp01(x)).powi(3)
}

/// Overshoots then settles: the "pop" of the tile and the checkmark.
fn ease_out_back(x: f32) -> f32 {
    let x = clamp01(x);
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    1.0 + c3 * (x - 1.0).powi(3) + c1 * (x - 1.0).powi(2)
}

/// Progress of an animation that starts at `delay` and lasts `dur` seconds.
fn seg(t: f32, delay: f32, dur: f32) -> f32 {
    clamp01((t - delay) / dur)
}

fn mix(a: D2D1_COLOR_F, b: D2D1_COLOR_F, t: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: a.a + (b.a - a.a) * t }
}

fn alpha(c: D2D1_COLOR_F, a: f32) -> D2D1_COLOR_F {
    color::with_alpha(c, clamp01(a))
}

/// Eases `cur` toward `target`, frame-rate independent.
fn chase(cur: f32, target: f32, dt: f32, rate: f32) -> f32 {
    let next = cur + (target - cur) * (1.0 - (-dt * rate).exp());
    if (next - target).abs() < 0.002 {
        target
    } else {
        next
    }
}

/// Runs `f` with everything inside scaled by `k` around (`cx`,`cy`) and
/// shifted by (`dx`,`dy`).
fn xform<R>(dc: &ID2D1DeviceContext, cx: f32, cy: f32, k: f32, dx: f32, dy: f32, f: impl FnOnce() -> R) -> R {
    unsafe {
        let mut saved = Matrix3x2::default();
        dc.GetTransform(&mut saved);
        let local = Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: cx - k * cx + dx, M32: cy - k * cy + dy };
        dc.SetTransform(&(local * saved));
        let r = f();
        dc.SetTransform(&saved);
        r
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Glyph {
    Cross,
    Check,
    Dots,
}

fn glyph_for(a: AlertAction) -> Option<Glyph> {
    match a {
        AlertAction::ShareDecline | AlertAction::ShareCancel | AlertAction::Dismiss => Some(Glyph::Cross),
        AlertAction::ShareAccept => Some(Glyph::Check),
        AlertAction::ShareMore => Some(Glyph::Dots),
        _ => None,
    }
}

fn primary(a: AlertAction) -> bool {
    matches!(a, AlertAction::ShareAccept | AlertAction::ShareShow | AlertAction::ShareOpen)
}

/// Draws `g` centred on (`x`,`y`), `s` px across.
fn draw_glyph(dc: &ID2D1DeviceContext, b: &ID2D1SolidColorBrush, st: &ID2D1StrokeStyle1, g: Glyph, x: f32, y: f32, s: f32, width: f32) {
    let h = s * 0.5;
    unsafe {
        match g {
            Glyph::Cross => {
                dc.DrawLine(v(x - h, y - h), v(x + h, y + h), b, width, st);
                dc.DrawLine(v(x + h, y - h), v(x - h, y + h), b, width, st);
            }
            Glyph::Check => {
                dc.DrawLine(v(x - h, y + 0.05 * s), v(x - 0.15 * s, y + h * 0.75), b, width, st);
                dc.DrawLine(v(x - 0.15 * s, y + h * 0.75), v(x + h, y - h * 0.7), b, width, st);
            }
            Glyph::Dots => {
                for k in [-1.0f32, 0.0, 1.0] {
                    dc.FillEllipse(&D2D1_ELLIPSE { point: v(x, y + k * s * 0.42), radiusX: width, radiusY: width }, b);
                }
            }
        }
    }
}

/// Clockwise arc from 12 o'clock sweeping `frac` of a turn.
fn arc(cx: &mut DrawCx, x: f32, y: f32, r: f32, frac: f32, width: f32, c: D2D1_COLOR_F) -> Result<()> {
    let f = frac.clamp(0.0, 1.0);
    if f < 0.003 {
        return Ok(());
    }
    unsafe {
        cx.r.brush.SetColor(&c);
        if f > 0.9995 {
            cx.dc.DrawEllipse(&D2D1_ELLIPSE { point: v(x, y), radiusX: r, radiusY: r }, &cx.r.brush, width, None);
            return Ok(());
        }
        let a = f * std::f32::consts::TAU;
        let geo = cx.r.factory.CreatePathGeometry()?;
        let sink = geo.Open()?;
        sink.BeginFigure(v(x, y - r), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: v(x + r * a.sin(), y - r * a.cos()),
            size: D2D_SIZE_F { width: r, height: r },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: if f > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
        });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        cx.dc.DrawGeometry(&geo, &cx.r.brush, width, &cx.r.stroke);
    }
    Ok(())
}

/// A file glyph `h` px tall with its top-left at (`x`,`y`): page, folded
/// corner, and a zipper for archives.
fn draw_file(dc: &ID2D1DeviceContext, b: &ID2D1SolidColorBrush, st: &ID2D1StrokeStyle1, x: f32, y: f32, h: f32, zip: bool) {
    let w = h * 0.74;
    let f = h * 0.3;
    let lw = (h * 0.085).max(1.3);
    unsafe {
        let r = h * 0.12;
        // Page outline with the folded top-right corner.
        dc.DrawLine(v(x + r, y), v(x + w - f, y), b, lw, st);
        dc.DrawLine(v(x + w - f, y), v(x + w, y + f), b, lw, st);
        dc.DrawLine(v(x + w, y + f), v(x + w, y + h - r), b, lw, st);
        dc.DrawLine(v(x + w - r, y + h), v(x + r, y + h), b, lw, st);
        dc.DrawLine(v(x, y + h - r), v(x, y + r), b, lw, st);
        dc.DrawLine(v(x, y + r), v(x + r, y), b, lw, st);
        dc.DrawLine(v(x + w, y + h - r), v(x + w - r, y + h), b, lw, st);
        dc.DrawLine(v(x + r, y + h), v(x, y + h - r), b, lw, st);
        dc.DrawLine(v(x + w - f, y), v(x + w - f, y + f), b, lw * 0.8, st);
        dc.DrawLine(v(x + w - f, y + f), v(x + w, y + f), b, lw * 0.8, st);
        if zip {
            // Zipper teeth down the middle, then the pull.
            let zx = x + w * 0.42;
            let mut ty = y + h * 0.08;
            while ty < y + h * 0.5 {
                dc.DrawLine(v(zx - 1.4, ty), v(zx + 1.4, ty), b, 1.0, st);
                ty += h * 0.075;
            }
            dc.DrawRoundedRectangle(&rr(zx - 1.8, y + h * 0.55, 3.6, h * 0.17, 1.6), b, 1.2, None);
        }
    }
}

fn is_archive(name: &str) -> bool {
    let n = name.split(" Â· ").next().unwrap_or("").to_ascii_lowercase();
    [".zip", ".rar", ".7z", ".tar", ".gz", ".apk", ".xz"].iter().any(|e| n.ends_with(e))
}

impl AlertView {
    pub fn new() -> Self {
        let now = Instant::now();
        AlertView {
            alert: None,
            hover: None,
            press: None,
            born: now,
            mood_since: now,
            buttons_since: now,
            last_tick: now,
            bar: Spring::new(0.0, 9.0),
            hover_t: [0.0; 3],
            press_t: [0.0; 3],
            prev: None,
            ripple: None,
        }
    }

    /// New content for the same pill, keeping hover, press and animation state.
    pub fn update(&mut self, a: Alert) {
        self.alert = Some(a);
    }

    /// A pill to show. The entrance plays only if it's a different pill;
    /// for the same one only the parts that changed animate.
    pub fn set(&mut self, a: Option<Alert>) {
        let now = Instant::now();
        let (old_key, old_mood, old_actions) = match &self.alert {
            Some(o) => (Some(o.key), o.mood, o.actions.iter().map(|x| x.1).collect::<Vec<_>>()),
            None => (None, Mood::Plain, Vec::new()),
        };
        if let Some(n) = &a {
            let same = old_key == Some(n.key);
            if !same {
                self.born = now;
            }
            let acts: Vec<_> = n.actions.iter().map(|x| x.1).collect();
            let changed = !old_mood.same_kind(n.mood) || acts != old_actions;
            // Keep the outgoing state around so it can leave gracefully.
            self.prev = if same && changed { self.alert.clone() } else if !same { None } else { self.prev.take() };
            if !same || !old_mood.same_kind(n.mood) {
                self.mood_since = now;
                self.bar.snap(0.0);
            }
            if !same || acts != old_actions {
                self.ripple = None;
                self.buttons_since = now;
                self.hover = None;
                self.press = None;
                self.hover_t = [0.0; 3];
                self.press_t = [0.0; 3];
            }
        }
        // Level pills: the bar glides to each new value.
        if let Some(Alert { lead: Lead::Level { frac, .. }, key, .. }) = &a {
            if old_key == Some(*key) {
                self.bar.target = frac * 100.0;
            } else {
                self.bar.snap(frac * 100.0);
            }
        }
        self.alert = a;
        self.last_tick = now;
    }

    fn mood(&self) -> Mood {
        self.alert.as_ref().map(|a| a.mood).unwrap_or_default()
    }

    fn card(&self) -> bool {
        self.alert.as_ref().is_some_and(|a| !a.slim && a.mood != Mood::Plain)
    }

    fn width(&self) -> f32 {
        match &self.alert {
            Some(a) if a.slim => 300.0,
            Some(a) if a.mood != Mood::Plain && a.actions.len() > 1 => CARD_W,
            Some(a) if a.mood != Mood::Plain => CARD_W_SLIM,
            Some(a) if !a.actions.is_empty() => 440.0,
            _ => 340.0,
        }
    }

    fn height(&self) -> f32 {
        match &self.alert {
            Some(a) if a.slim => SLIM_H,
            Some(a) if a.mood != Mood::Plain => CARD_H,
            _ => H,
        }
    }

    /// Button rects `[x, y, w, h]`, right-aligned. Widths follow the label
    /// length (approximated: hit-testing has no text measurer).
    fn buttons(&self) -> Vec<[f32; 4]> {
        match &self.alert {
            Some(a) => Self::rects_for(a, self.card(), self.width()),
            None => Vec::new(),
        }
    }

    fn rects_for(a: &Alert, card: bool, width: f32) -> Vec<[f32; 4]> {
        let (h, gap, right) = if card { (CARD_BTN_H, 8.0, width - PAD) } else { (BTN_H, 6.0, width - 18.0) };
        let y = if card { CARD_CY - h * 0.5 } else { (H - BTN_H) * 0.5 + 2.0 };
        let mut x = right;
        let mut out = Vec::new();
        for (label, act) in a.actions.iter().rev() {
            let n = label.chars().count() as f32;
            let w = if card && label.is_empty() {
                h // icon only: a circle
            } else if card {
                (n * 6.9 + 34.0 + if glyph_for(*act).is_some() { 20.0 } else { 0.0 }).max(76.0)
            } else {
                n * 6.6 + 26.0
            };
            x -= w;
            out.push([x, y, w, h]);
            x -= gap;
        }
        out.reverse();
        out
    }

    /// Progress as drawn, 0..=1.
    fn frac(&self) -> f32 {
        (self.bar.pos / 100.0).clamp(0.0, 1.0)
    }

    fn age(&self) -> f32 {
        self.born.elapsed().as_secs_f32()
    }

    fn mood_age(&self) -> f32 {
        self.mood_since.elapsed().as_secs_f32()
    }

    fn buttons_age(&self) -> f32 {
        self.buttons_since.elapsed().as_secs_f32()
    }

    // ---- classic pill ----------------------------------------------------------

    /// Slim pill: "Charging" on the left, "67%" and the battery on the right.
    fn draw_slim(&self, cx: &mut DrawCx, a: &Alert) -> Result<()> {
        if let Lead::Level { icon, dim, .. } = a.lead {
            return self.draw_level(cx, icon, dim);
        }
        let b = &cx.r.brush;
        let cy = SLIM_H * 0.5 + 1.0;
        let w = self.width();
        let t = self.age();
        let k = ease_out_cubic(seg(t, 0.0, 0.35));
        // Long names (an output device) trim instead of wrapping.
        let tl = cx.text.layout_trimmed(&a.title, Style::Body, w - 100.0)?;
        unsafe {
            b.SetColor(&alpha(a.title_color, k));
            cx.dc.DrawTextLayout(v(22.0 - (1.0 - k) * 10.0, cy - 8.5), &tl, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        let mut x = w - 22.0;
        let k2 = ease_out_cubic(seg(t, 0.08, 0.35));
        if let Lead::Battery { pct, charging, fill } = &a.lead {
            x -= 27.0;
            let dc = cx.dc;
            let (f, bx, by) = (cx.r.factory.clone(), x, cy - 6.0);
            xform(dc, bx + 12.0, cy, 0.7 + 0.3 * ease_out_back(seg(t, 0.05, 0.5)), 0.0, 0.0, || icons::battery(dc, &f, b, bx, by, *pct, *charging, alpha(*fill, k2)))?;
            x -= 8.0;
        }
        if let Lead::Icon(i, c) = &a.lead {
            x -= 18.0;
            let dc = cx.dc;
            let (f, st, ix) = (cx.r.factory.clone(), cx.r.stroke.clone(), x);
            unsafe { b.SetColor(&alpha(*c, k2)) };
            xform(dc, ix + 9.0, cy, 0.7 + 0.3 * ease_out_back(seg(t, 0.05, 0.5)), 0.0, 0.0, || icons::draw(dc, &f, &st, b, *i, ix, cy - 9.0, 18.0))?;
            x -= 8.0;
        }
        if let Some((val, c)) = &a.value {
            let l = cx.text.layout(val, Style::Mono, 80.0)?;
            let lw = text::width(&l);
            unsafe {
                b.SetColor(&alpha(*c, k2));
                cx.dc.DrawTextLayout(v(x - lw + (1.0 - k2) * 10.0, cy - 7.5), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Ok(())
    }

    /// Level pill: glyph, a bar that glides to the value, and the percentage.
    fn draw_level(&self, cx: &mut DrawCx, icon: Icon, dim: bool) -> Result<()> {
        let dc = cx.dc;
        let b = &cx.r.brush;
        let cy = SLIM_H * 0.5 + 1.0;
        let w = self.width();
        let t = self.age();
        let k = ease_out_cubic(seg(t, 0.0, 0.3));
        let fg = if dim { color::TEXT_2 } else { color::TEXT };
        unsafe { b.SetColor(&alpha(fg, k)) };
        let (f, st) = (cx.r.factory.clone(), cx.r.stroke.clone());
        xform(dc, 29.0, cy, 0.7 + 0.3 * ease_out_back(seg(t, 0.0, 0.5)), 0.0, 0.0, || icons::draw(dc, &f, &st, b, icon, 20.0, cy - 9.0, 18.0))?;
        let pct = (self.frac() * 100.0).round() as i32;
        let l = cx.text.layout(&format!("{pct}%"), Style::Mono, 60.0)?;
        // Room for "100%" so the bar doesn't change length with the digits.
        let (bx, bw, h) = (52.0, w - 52.0 - 64.0, 5.0);
        let grow = ease_out_cubic(seg(t, 0.05, 0.4));
        unsafe {
            b.SetColor(&alpha(color::TEXT, 0.18 * k));
            dc.FillRoundedRectangle(&rr(bx, cy - h * 0.5, bw, h, h * 0.5), b);
            let fw = bw * self.frac() * grow;
            if fw > 0.5 {
                b.SetColor(&alpha(fg, k));
                dc.FillRoundedRectangle(&rr(bx, cy - h * 0.5, fw.max(h), h, h * 0.5), b);
            }
            b.SetColor(&alpha(fg, k));
            dc.DrawTextLayout(v(w - 22.0 - text::width(&l), cy - 7.5), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }

    fn draw_classic(&self, cx: &mut DrawCx, a: &Alert) -> Result<()> {
        let dc = cx.dc;
        let t = self.age();
        let cy = H * 0.5 + 2.0;
        let w = self.width();
        match &a.lead {
            Lead::Icon(i, c) => {
                let k = ease_out_back(seg(t, 0.0, 0.5));
                let b = &cx.r.brush;
                unsafe { b.SetColor(&alpha(*c, ease_out_cubic(seg(t, 0.0, 0.2)))) };
                let (f, st) = (cx.r.factory.clone(), cx.r.stroke.clone());
                xform(dc, 32.0, cy, k, 0.0, 0.0, || icons::draw(dc, &f, &st, b, *i, 20.0, cy - 12.0, 24.0))?;
            }
            Lead::Battery { pct, charging, fill } => {
                let k = ease_out_back(seg(t, 0.0, 0.5));
                let (f, b) = (cx.r.factory.clone(), &cx.r.brush);
                xform(dc, 32.0, cy, k, 0.0, 0.0, || icons::battery(dc, &f, b, 20.0, cy - 6.0, *pct, *charging, *fill))?;
            }
            Lead::Level { icon, .. } => {
                let k = ease_out_back(seg(t, 0.0, 0.5));
                let b = &cx.r.brush;
                unsafe { b.SetColor(&alpha(color::TEXT, ease_out_cubic(seg(t, 0.0, 0.2)))) };
                let (f, st) = (cx.r.factory.clone(), cx.r.stroke.clone());
                xform(dc, 32.0, cy, k, 0.0, 0.0, || icons::draw(dc, &f, &st, b, *icon, 20.0, cy - 12.0, 24.0))?;
            }
        }
        let tx = 60.0;
        let text_w = self.buttons().first().map(|r| r[0] - tx - 12.0).unwrap_or(w - tx - 90.0);
        let kt = ease_out_cubic(seg(t, 0.06, 0.4));
        let title = cx.text.layout_trimmed(&a.title, Style::Title, text_w)?;
        let b = &cx.r.brush;
        unsafe {
            b.SetColor(&alpha(a.title_color, kt));
            dc.DrawTextLayout(v(tx, cy - 19.0 + (1.0 - kt) * 9.0), &title, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        if !a.detail.is_empty() {
            let kd = ease_out_cubic(seg(t, 0.13, 0.4));
            let d = cx.text.layout_trimmed(&a.detail, Style::Body, text_w)?;
            unsafe {
                b.SetColor(&alpha(color::TEXT_2, kd));
                dc.DrawTextLayout(v(tx, cy + 2.0 + (1.0 - kd) * 9.0), &d, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        if let Some((val, c)) = &a.value {
            let kv = ease_out_cubic(seg(t, 0.15, 0.4));
            let l = cx.text.layout(val, Style::MonoMid, 120.0)?;
            let lw = text::width(&l);
            unsafe {
                b.SetColor(&alpha(*c, kv));
                dc.DrawTextLayout(v(w - 22.0 - lw + (1.0 - kv) * 12.0, cy - 11.0), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        self.draw_buttons(cx, a, false, &self.buttons(), None)
    }

    // ---- buttons ---------------------------------------------------------------

    /// Buttons slide in one after the other, lift and glow on hover, squash on
    /// press with a ripple from the pointer. On the card: a coral primary that
    /// glints now and then, outlined secondaries, a round "more".
    /// `leaving`: drawing the previous state's buttons on their way out.
    fn draw_buttons(&self, cx: &mut DrawCx, a: &Alert, card: bool, rects: &[[f32; 4]], leaving: Option<f32>) -> Result<()> {
        let dc = cx.dc;
        let tb = self.buttons_age();
        let t = self.age();
        let st = cx.r.stroke.clone();
        let fac = cx.r.factory.clone();
        for (i, (r, (label, act))) in rects.iter().zip(a.actions.iter()).enumerate() {
            let [bx, by, bw, bh] = *r;
            let j = i.min(2);
            let (appear, hv, pr, slide) = match leaving {
                Some(e) => (1.0 - e, 0.0, 0.0, 0.0),
                None => {
                    let ap = ease_out_cubic(seg(tb, 0.1 + 0.06 * i as f32, 0.42));
                    (ap, self.hover_t[j], self.press_t[j], (1.0 - ap) * 18.0)
                }
            };
            if appear <= 0.001 {
                continue;
            }
            let k = 1.0 + 0.04 * hv - 0.07 * pr - leaving.map(|e| 0.12 * e).unwrap_or(0.0);
            let lift = -1.2 * hv + 0.8 * pr;
            let main = card && primary(*act);
            let glyph = if card { glyph_for(*act) } else { None };
            let icon_only = card && label.is_empty();
            let (lw, l) = if icon_only {
                (0.0, None)
            } else {
                let l = cx.text.layout(label, if card { Style::Label } else { Style::Body }, bw)?;
                (text::width(&l), Some(l))
            };
            let gw = if glyph.is_some() && !icon_only { 21.0 } else { 0.0 };
            let content_x = bx + (bw - lw - gw) * 0.5;
            let (bcx, bcy) = (bx + bw * 0.5, by + bh * 0.5);
            let ripple = match (self.ripple, leaving) {
                (Some((ri, rx, ry, at)), None) if ri == i => {
                    let age = at.elapsed().as_secs_f32();
                    (age < 0.6).then_some((rx, ry, age))
                }
                _ => None,
            };
            let b = &cx.r.brush;
            xform(dc, bcx, bcy, k, slide, lift, || -> Result<()> {
                unsafe {
                    let radius = bh * 0.5;
                    if main {
                        // Soft glow that blooms on hover, then the coral pill.
                        b.SetColor(&alpha(CORAL, (0.12 + 0.24 * hv) * appear));
                        dc.FillRoundedRectangle(&rr(bx - 3.0 - hv, by - 3.0 - hv, bw + 6.0 + 2.0 * hv, bh + 6.0 + 2.0 * hv, radius + 3.0 + hv), b);
                        b.SetColor(&alpha(mix(CORAL, color::TEXT, 0.12 * hv), appear));
                        dc.FillRoundedRectangle(&rr(bx, by, bw, bh, radius), b);
                        // A glint crosses it every few seconds while it waits.
                        if leaving.is_none() && a.mood == Mood::Offer {
                            let ph = ((t - 1.2).max(0.0) / 2.8).fract();
                            if t > 1.2 && ph < 0.32 {
                                let pos = -0.3 + 1.6 * (ph / 0.32);
                                let clear = alpha(color::TEXT, 0.0);
                                let shine = alpha(color::TEXT, 0.28 * appear);
                                let stops = [
                                    D2D1_GRADIENT_STOP { position: 0.0, color: clear },
                                    D2D1_GRADIENT_STOP { position: (pos - 0.16).clamp(0.0, 1.0), color: clear },
                                    D2D1_GRADIENT_STOP { position: pos.clamp(0.0, 1.0), color: shine },
                                    D2D1_GRADIENT_STOP { position: (pos + 0.16).clamp(0.0, 1.0), color: clear },
                                    D2D1_GRADIENT_STOP { position: 1.0, color: clear },
                                ];
                                let coll = dc.CreateGradientStopCollection(&stops, D2D1_COLOR_SPACE_SRGB, D2D1_COLOR_SPACE_SRGB, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_EXTEND_MODE_CLAMP, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT)?;
                                let g = dc.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v(bx, by), endPoint: v(bx + bw, by + bh) }, None, &coll)?;
                                dc.FillRoundedRectangle(&rr(bx, by, bw, bh, radius), &g);
                            }
                        }
                    } else if icon_only {
                        b.SetColor(&alpha(color::TEXT, (0.08 + 0.08 * hv) * appear));
                        dc.FillEllipse(&D2D1_ELLIPSE { point: v(bcx, bcy), radiusX: radius, radiusY: radius }, b);
                    } else if card {
                        b.SetColor(&alpha(color::TEXT, 0.07 * hv * appear));
                        dc.FillRoundedRectangle(&rr(bx, by, bw, bh, radius), b);
                        b.SetColor(&alpha(color::TEXT, (0.22 + 0.16 * hv) * appear));
                        dc.DrawRoundedRectangle(&rr(bx + 0.6, by + 0.6, bw - 1.2, bh - 1.2, radius - 0.6), b, 1.2, None);
                    } else {
                        b.SetColor(&alpha(mix(color::SURFACE, color::TEXT, 0.14 * hv), appear));
                        dc.FillRoundedRectangle(&rr(bx, by, bw, bh, radius), b);
                        b.SetColor(&alpha(color::HAIRLINE, appear));
                        dc.DrawRoundedRectangle(&rr(bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, radius - 0.5), b, 1.0, None);
                    }
                    // Press ripple, kept inside the button's own shape.
                    if let Some((rx, ry, age)) = ripple {
                        let grow = ease_out_cubic(age / 0.5);
                        let rad = 4.0 + grow * bw.max(bh);
                        let disc = fac.CreateEllipseGeometry(&D2D1_ELLIPSE { point: v(rx, ry), radiusX: rad, radiusY: rad })?;
                        let pill = fac.CreateRoundedRectangleGeometry(&rr(bx, by, bw, bh, radius))?;
                        let path = fac.CreatePathGeometry()?;
                        let sink = path.Open()?;
                        disc.CombineWithGeometry(&pill, D2D1_COMBINE_MODE_INTERSECT, None, 0.25, &sink)?;
                        sink.Close()?;
                        b.SetColor(&alpha(color::TEXT, 0.26 * (1.0 - age / 0.6)));
                        dc.FillGeometry(&path, b, None);
                    }
                    b.SetColor(&alpha(color::TEXT, appear));
                    match (glyph, icon_only) {
                        (Some(g), true) => draw_glyph(dc, b, &st, g, bcx, bcy, 13.0, 1.6),
                        (Some(g), false) => draw_glyph(dc, b, &st, g, content_x + 5.5, bcy, 10.0, 1.7),
                        _ => {}
                    }
                    if let Some(l) = &l {
                        let ty = if card { bcy - 8.5 } else { by + 6.5 };
                        dc.DrawTextLayout(v(content_x + gw, ty), l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    // ---- large card ----------------------------------------------------------

    /// The lead: a frosted rounded tile with a file while it asks, morphing
    /// into a circle with a progress ring once it receives; tinted with a
    /// drawn check or cross at the end.
    fn draw_lead(&self, cx: &mut DrawCx, a: &Alert, tint: D2D1_COLOR_F) -> Result<()> {
        let dc = cx.dc;
        let t = self.age();
        let tm = self.mood_age();
        let mood = a.mood;
        let (mx, my) = (PAD + LEAD * 0.5, CARD_CY);
        let appear = ease_out_cubic(seg(t, 0.0, 0.25));
        let pop = 0.6 + 0.4 * ease_out_back(seg(t, 0.0, 0.55));
        // Square while asking; rounds into a circle for everything after.
        let round = if mood == Mood::Offer { 0.0 } else { ease_out_cubic(seg(tm, 0.0, 0.45)) };
        let radius = TILE_R + (LEAD * 0.5 - TILE_R) * round;
        let shake = if mood == Mood::Failed && tm < 0.55 { (tm * 46.0).sin() * 4.0 * (1.0 - tm / 0.55).powi(2) } else { 0.0 };
        let breathe = if mood == Mood::Offer { 1.0 + 0.02 * (t * 3.0).sin() } else { 1.0 };
        let (x, y) = (mx - LEAD * 0.5, my - LEAD * 0.5);
        let b = &cx.r.brush;

        // Rings around it: a soft ping while it waits, a burst when it lands.
        let ring = |ph: f32, strength: f32| unsafe {
            let g = ease_out_cubic(ph) * 9.0;
            b.SetColor(&alpha(tint, (1.0 - ph).powf(1.5) * strength * appear));
            dc.DrawRoundedRectangle(&rr(x - g, y - g, LEAD + 2.0 * g, LEAD + 2.0 * g, radius + g), b, 1.4, None);
        };
        match mood {
            Mood::Offer => {
                for k in 0..2 {
                    ring((t * 0.55 + k as f32 * 0.5).fract(), 0.35);
                }
            }
            Mood::Done => {
                let ph = seg(tm, 0.05, 0.8);
                if ph > 0.0 && ph < 1.0 {
                    ring(ph, 0.7);
                }
            }
            _ => {}
        }

        let k = pop * breathe;
        let tint_amt = match mood {
            Mood::Done | Mood::Failed => 0.2 * ease_out_cubic(seg(tm, 0.0, 0.35)),
            Mood::Offer => 0.0,
            _ => 0.0,
        };
        let frost = 1.0 - round * 0.7;
        xform(dc, mx, my, k, shake, 0.0, || -> Result<()> {
            unsafe {
                // Frosted body: light at the top fading down, a hairline edge.
                let stops = [
                    D2D1_GRADIENT_STOP { position: 0.0, color: alpha(color::TEXT, 0.14 * frost * appear) },
                    D2D1_GRADIENT_STOP { position: 1.0, color: alpha(color::TEXT, 0.05 * frost * appear) },
                ];
                let coll = dc.CreateGradientStopCollection(&stops, D2D1_COLOR_SPACE_SRGB, D2D1_COLOR_SPACE_SRGB, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_EXTEND_MODE_CLAMP, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT)?;
                let g = dc.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v(x, y), endPoint: v(x, y + LEAD) }, None, &coll)?;
                dc.FillRoundedRectangle(&rr(x, y, LEAD, LEAD, radius), &g);
                if tint_amt > 0.0 {
                    b.SetColor(&alpha(tint, tint_amt * appear));
                    dc.FillRoundedRectangle(&rr(x, y, LEAD, LEAD, radius), b);
                }
                b.SetColor(&alpha(color::TEXT, 0.12 * (1.0 - round) * appear));
                dc.DrawRoundedRectangle(&rr(x + 0.5, y + 0.5, LEAD - 1.0, LEAD - 1.0, radius - 0.5), b, 1.0, None);
            }
            Ok(())
        })?;

        // Progress ring (receiving), a full ring in the result colour after.
        let rr_ = LEAD * 0.5 - 1.5;
        if round > 0.0 && !matches!(mood, Mood::Offer) {
            let b = &cx.r.brush;
            unsafe {
                b.SetColor(&alpha(color::TEXT, 0.16 * round));
                dc.DrawEllipse(&D2D1_ELLIPSE { point: v(mx + shake, my), radiusX: rr_, radiusY: rr_ }, b, 2.5, None);
            }
            match mood {
                Mood::Receiving(_) => {
                    let f = self.frac();
                    arc(cx, mx, my, rr_, f, 2.5, alpha(color::ACCENT, round))?;
                    // A glowing head rides the end of the arc.
                    if f > 0.01 && f < 0.999 {
                        let a = f * std::f32::consts::TAU;
                        let (hx, hy) = (mx + rr_ * a.sin(), my - rr_ * a.cos());
                        let pulse = 0.75 + 0.25 * (t * 6.0).sin();
                        let b = &cx.r.brush;
                        unsafe {
                            b.SetColor(&alpha(color::ACCENT, 0.32 * pulse * round));
                            dc.FillEllipse(&D2D1_ELLIPSE { point: v(hx, hy), radiusX: 5.0, radiusY: 5.0 }, b);
                            b.SetColor(&alpha(mix(color::ACCENT, color::TEXT, 0.4), round));
                            dc.FillEllipse(&D2D1_ELLIPSE { point: v(hx, hy), radiusX: 1.9, radiusY: 1.9 }, b);
                        }
                    }
                }
                Mood::Done => arc(cx, mx, my, rr_, ease_out_cubic(seg(tm, 0.0, 0.35)).max(self.frac()), 2.5, alpha(tint, round))?,
                _ => {}
            }
        }
        // Done: a ring of sparks flies out as it lands.
        if mood == Mood::Done {
            let ph = seg(tm, 0.1, 0.75);
            if ph > 0.0 && ph < 1.0 {
                let b = &cx.r.brush;
                let d0 = LEAD * 0.5 + 3.0;
                for i in 0..12 {
                    let ang = i as f32 * std::f32::consts::TAU / 12.0 + 0.26;
                    let d = d0 + ease_out_cubic(ph) * if i % 2 == 0 { 13.0 } else { 9.0 };
                    let (px, py) = (mx + d * ang.sin(), my - d * ang.cos());
                    let rad = (if i % 2 == 0 { 2.2 } else { 1.6 }) * (1.0 - ph);
                    let col = if i % 2 == 0 { tint } else { mix(tint, color::TEXT, 0.55) };
                    unsafe {
                        b.SetColor(&alpha(col, (1.0 - ph) * 0.9));
                        dc.FillEllipse(&D2D1_ELLIPSE { point: v(px, py), radiusX: rad, radiusY: rad }, b);
                    }
                }
            }
        }

        // The glyph inside.
        let (f, st) = (cx.r.factory.clone(), cx.r.stroke.clone());
        let b = &cx.r.brush;
        match mood {
            Mood::Done => {
                // Checkmark drawn stroke by stroke.
                let g = ease_out_cubic(seg(tm, 0.1, 0.4));
                let p0 = (mx - 7.0, my + 0.5);
                let p1 = (mx - 2.0, my + 5.5);
                let p2 = (mx + 7.5, my - 5.0);
                let (l1, l2) = (7.07f32, 13.6f32);
                let run = g * (l1 + l2);
                unsafe {
                    b.SetColor(&tint);
                    let f1 = (run / l1).min(1.0);
                    dc.DrawLine(v(p0.0, p0.1), v(p0.0 + (p1.0 - p0.0) * f1, p0.1 + (p1.1 - p0.1) * f1), b, 2.6, &st);
                    if run > l1 {
                        let f2 = ((run - l1) / l2).min(1.0);
                        dc.DrawLine(v(p1.0, p1.1), v(p1.0 + (p2.0 - p1.0) * f2, p1.1 + (p2.1 - p1.1) * f2), b, 2.6, &st);
                    }
                }
            }
            Mood::Failed => {
                let g = ease_out_back(seg(tm, 0.06, 0.4));
                unsafe { b.SetColor(&tint) };
                xform(dc, mx, my, g, shake, 0.0, || draw_glyph(dc, b, &st, Glyph::Cross, mx, my, 12.0, 2.4));
            }
            Mood::Offer => {
                unsafe { b.SetColor(&alpha(color::TEXT, appear)) };
                let h = 22.0;
                let zip = is_archive(&a.detail);
                xform(dc, mx, my, k, 0.0, 0.0, || draw_file(dc, b, &st, mx - h * 0.37, my - h * 0.5, h, zip));
            }
            _ => {
                // Receiving: the tray bobs as things drop into it.
                let bob = (t * 5.0).sin() * 1.1;
                unsafe { b.SetColor(&alpha(color::TEXT, appear)) };
                xform(dc, mx, my, k, 0.0, bob, || icons::draw(dc, &f, &st, b, Icon::Inbox, mx - 10.0, my - 10.0, 20.0))?;
            }
        }
        Ok(())
    }

    /// A slim bar: track plus a fill that glides to the real value with a
    /// highlight sweeping along it.
    fn draw_bar(&self, cx: &mut DrawCx, x: f32, y: f32, w: f32, k: f32) -> Result<()> {
        let t = self.age();
        let h = 5.0;
        let dc = cx.dc;
        let tint = color::ACCENT;
        let b = &cx.r.brush;
        unsafe {
            b.SetColor(&alpha(color::TEXT, 0.18 * k));
            dc.FillRoundedRectangle(&rr(x, y, w, h, h * 0.5), b);
        }
        let frac = self.frac().clamp(0.0, 1.0);
        let fw = if frac > 0.0 { (w * frac).max(h) } else { 0.0 };
        if fw >= 1.0 {
            let p = (t * 0.8).fract();
            let light = mix(tint, color::TEXT, 0.45);
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: alpha(tint, k) },
                D2D1_GRADIENT_STOP { position: (p - 0.25).clamp(0.0, 1.0), color: alpha(tint, k) },
                D2D1_GRADIENT_STOP { position: p, color: alpha(light, k) },
                D2D1_GRADIENT_STOP { position: (p + 0.25).clamp(0.0, 1.0), color: alpha(tint, k) },
                D2D1_GRADIENT_STOP { position: 1.0, color: alpha(tint, k) },
            ];
            unsafe {
                let coll = dc.CreateGradientStopCollection(&stops, D2D1_COLOR_SPACE_SRGB, D2D1_COLOR_SPACE_SRGB, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_EXTEND_MODE_CLAMP, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT)?;
                let g = dc.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v(x, y), endPoint: v(x + fw, y) }, None, &coll)?;
                dc.FillRoundedRectangle(&rr(x, y, fw, h, h * 0.5), &g);
            }
        }
        Ok(())
    }

    /// Title, detail and the third row (code chip, progress bar or note).
    /// `rows`: per-row (opacity, vertical offset).
    fn draw_rows(&self, cx: &mut DrawCx, a: &Alert, rows: [(f32, f32); 3], text_w: f32) -> Result<()> {
        let dc = cx.dc;
        let cy = CARD_CY;
        let tx = TEXT_X;
        let (ka, dy) = rows[0];
        if ka > 0.001 {
            let title = cx.text.layout_trimmed(&a.title, Style::Heading, text_w)?;
            let b = &cx.r.brush;
            unsafe {
                b.SetColor(&alpha(a.title_color, ka));
                dc.DrawTextLayout(v(tx, cy - 30.0 + dy), &title, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        let (kd, dy) = rows[1];
        if kd > 0.001 && !a.detail.is_empty() {
            // While receiving, the percentage rides on the detail line.
            let line = match a.mood {
                Mood::Receiving(_) => format!("{} · {}%", a.detail, (self.frac() * 100.0).round() as i32),
                _ => a.detail.clone(),
            };
            let d = cx.text.layout_trimmed(&line, Style::Detail, text_w)?;
            let b = &cx.r.brush;
            unsafe {
                b.SetColor(&alpha(color::TEXT_2, kd));
                dc.DrawTextLayout(v(tx, cy - 9.0 + dy), &d, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        let (k3, dy) = rows[2];
        if k3 <= 0.001 {
            return Ok(());
        }
        let row_y = cy + 19.0 + dy;
        if let Some(code) = &a.code {
            let label = cx.text.layout(&format!("Code {code}"), Style::Label, 200.0)?;
            let lw = text::width(&label);
            let hint = cx.text.layout_trimmed("check your phone", Style::Caption, (text_w - lw - 26.0).max(0.0))?;
            let b = &cx.r.brush;
            // The chip opens from its left edge.
            let open = ease_out_cubic(seg(self.age(), 0.22, 0.35));
            unsafe {
                b.SetColor(&alpha(CORAL, 0.2 * k3));
                dc.FillRoundedRectangle(&rr(tx, row_y - 9.5, (lw + 16.0) * (0.4 + 0.6 * open), 19.0, 9.5), b);
                b.SetColor(&alpha(mix(CORAL, color::TEXT, 0.4), k3 * open));
                dc.DrawTextLayout(v(tx + 8.0, row_y - 8.5), &label, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                b.SetColor(&alpha(color::TEXT_2, k3));
                dc.DrawTextLayout(v(tx + lw + 26.0, row_y - 7.5), &hint, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        } else if let Mood::Receiving(_) = a.mood {
            self.draw_bar(cx, tx, row_y - 2.5, text_w, k3)?;
        } else if !a.note.is_empty() {
            let n = cx.text.layout_trimmed(&a.note, Style::Caption, text_w)?;
            let b = &cx.r.brush;
            unsafe {
                b.SetColor(&alpha(color::TEXT_2, k3));
                dc.DrawTextLayout(v(tx, row_y - 7.5), &n, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Ok(())
    }

    fn draw_card(&self, cx: &mut DrawCx, a: &Alert) -> Result<()> {
        let dc = cx.dc;
        let t = self.age();
        let tm = self.mood_age();
        let cy = CARD_CY;
        let tint = match &a.lead {
            Lead::Icon(_, c) => *c,
            Lead::Battery { fill, .. } => *fill,
            Lead::Level { .. } => color::TEXT,
        };
        self.draw_lead(cx, a, tint)?;

        // Divider grows from its middle.
        let dl = 22.0 * ease_out_cubic(seg(t, 0.1, 0.45));
        let b = &cx.r.brush;
        unsafe {
            b.SetColor(&alpha(color::TEXT, 0.14));
            dc.DrawLine(v(DIVIDER_X, cy - dl), v(DIVIDER_X, cy + dl), b, 1.0, None);
        }

        let w = self.width();
        let text_w_for = |rects: &[[f32; 4]]| rects.first().map(|r| r[0] - TEXT_X - 16.0).unwrap_or(w - TEXT_X - PAD);

        // The state it just left slides up and fades...
        let leaving = ease_out_cubic(seg(tm, 0.0, 0.24));
        if let (Some(p), true) = (&self.prev, leaving < 1.0) {
            let rects = Self::rects_for(p, true, w);
            let k = (1.0 - leaving, -8.0 * leaving);
            self.draw_rows(cx, p, [k; 3], text_w_for(&rects))?;
            self.draw_buttons(cx, p, true, &rects, Some(leaving))?;
        }

        // ...while the new one rises in. The entrance staggers the rows once
        // per pill; a state change brings them in right behind the old ones.
        let changing = self.prev.is_some() && t > 0.6;
        let row = |delay: f32| -> (f32, f32) {
            let e = ease_out_cubic(seg(t, delay, 0.42));
            let m = if changing { ease_out_cubic(seg(tm, 0.1 + delay * 0.6, 0.34)) } else { 1.0 };
            (e * m, (1.0 - e) * 9.0 + (1.0 - m) * 9.0)
        };
        let rects = self.buttons();
        self.draw_rows(cx, a, [row(0.08), row(0.14), row(0.2)], text_w_for(&rects))?;
        self.draw_buttons(cx, a, true, &rects, None)
    }

    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.buttons().iter().position(|r| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3])
    }

    /// Does anything on this pill still move?
    fn animating(&self) -> bool {
        let Some(a) = &self.alert else { return false };
        if self.age() < 0.9 || self.mood_age() < 0.9 || self.buttons_age() < 0.8 {
            return true;
        }
        if self.ripple.is_some_and(|r| r.3.elapsed().as_secs_f32() < 0.6) || !self.bar.settled() {
            return true;
        }
        let target = |sel: Option<usize>, i: usize| if sel == Some(i) { 1.0 } else { 0.0 };
        if (0..3).any(|i| (self.hover_t[i] - target(self.hover, i)).abs() > 0.002 || (self.press_t[i] - target(self.press, i)).abs() > 0.002) {
            return true;
        }
        match a.mood {
            Mood::Offer | Mood::Receiving(_) => true,
            Mood::Done | Mood::Failed => self.mood_age() < 1.4,
            Mood::Plain => false,
        }
    }
}

impl View for AlertView {
    fn size(&self) -> (f32, f32) {
        (self.width(), self.height())
    }

    fn layers(&self) -> Vec<LayerDef> {
        vec![LayerDef::new(0.0, 0.0, self.width(), self.height(), false)]
    }

    fn draw(&mut self, cx: &mut DrawCx, _i: usize) -> Result<()> {
        let Some(a) = self.alert.clone() else { return Ok(()) };
        if a.slim {
            self.draw_slim(cx, &a)
        } else if a.mood != Mood::Plain {
            self.draw_card(cx, &a)
        } else {
            self.draw_classic(cx, &a)
        }
    }

    fn tick_ms(&self) -> Option<u32> {
        self.animating().then_some(16)
    }

    fn tick(&mut self) -> Mask {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32().min(0.1);
        self.last_tick = now;
        for i in 0..3 {
            self.hover_t[i] = chase(self.hover_t[i], if self.hover == Some(i) { 1.0 } else { 0.0 }, dt, 18.0);
            self.press_t[i] = chase(self.press_t[i], if self.press == Some(i) { 1.0 } else { 0.0 }, dt, 30.0);
        }
        match self.mood() {
            Mood::Receiving(f) => self.bar.target = f.clamp(0.0, 1.0) * 100.0,
            // Finishing fills whatever was left.
            Mood::Done => self.bar.target = 100.0,
            _ => {}
        }
        self.bar.step(dt);
        // Always repaint: the frame that ends an animation must be drawn too.
        ALL
    }

    fn mouse(&mut self, ev: Mouse, x: f32, y: f32) -> Resp {
        let mut r = Resp::default();
        let over = self.hit(x, y);
        // Freshly shown buttons are not armed yet; a click on one is
        // swallowed rather than passed on to open the notch.
        let hit = if self.buttons_age() < ARM_S { None } else { over };
        match ev {
            Mouse::Move => {
                if hit != self.hover {
                    self.hover = hit;
                    r.redraw = ALL;
                }
                r.hand = hit.is_some();
            }
            Mouse::Down => {
                self.press = hit;
                if let Some(i) = hit {
                    self.ripple = Some((i, x, y, Instant::now()));
                }
                r.handled = over.is_some();
                r.redraw = ALL;
            }
            Mouse::Up => {
                let p = self.press.take();
                r.handled = p.is_some() || over.is_some();
                r.redraw = ALL;
                if let (Some(i), Some(a)) = (p.filter(|p| Some(*p) == hit), &self.alert) {
                    r.action = Some(Action::Alert(a.key, a.actions[i].1));
                }
            }
            Mouse::Leave => {
                self.press = None;
                if self.hover.take().is_some() {
                    r.redraw = ALL;
                }
            }
            Mouse::DoubleClick | Mouse::RightUp => {}
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert(mood: Mood, actions: Vec<(&'static str, AlertAction)>) -> Alert {
        Alert {
            key: AlertKey::Share,
            lead: Lead::Icon(Icon::Inbox, color::ACCENT),
            title: String::new(),
            title_color: color::TEXT,
            detail: String::new(),
            value: None,
            actions,
            dismiss_ms: None,
            slim: false,
            mood,
            code: None,
            note: String::new(),
        }
    }

    #[test]
    fn easing_endpoints() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert!((ease_out_back(1.0) - 1.0).abs() < 1e-5);
        assert_eq!(ease_out_back(0.0), 0.0);
    }

    #[test]
    fn back_easing_overshoots_then_settles() {
        let peak = (1..100).map(|i| ease_out_back(i as f32 / 100.0)).fold(0.0f32, f32::max);
        assert!(peak > 1.05 && peak < 1.2, "peak {peak}");
    }

    #[test]
    fn chase_converges_without_overshoot_at_any_frame_rate() {
        for dt in [0.004f32, 0.016, 0.1] {
            let mut x = 0.0;
            for _ in 0..2000 {
                x = chase(x, 1.0, dt, 9.0);
                assert!(x <= 1.0);
            }
            assert_eq!(x, 1.0);
        }
    }

    #[test]
    fn card_keeps_one_height_and_slims_after_the_question() {
        let mut v = AlertView::new();
        v.set(Some(alert(Mood::Offer, vec![("Decline", AlertAction::ShareDecline), ("Accept", AlertAction::ShareAccept)])));
        let (ow, oh) = v.size();
        let mut rest = Vec::new();
        for m in [Mood::Receiving(0.4), Mood::Done, Mood::Failed] {
            v.set(Some(alert(m, vec![("Cancel", AlertAction::ShareCancel)])));
            rest.push(v.size());
        }
        assert!(rest.iter().all(|s| s.1 == oh && s.0 < ow), "{rest:?} vs {ow}x{oh}");
        assert!(rest.windows(2).all(|w| w[0] == w[1]));
        // Everything fits the window canvas, ears included.
        assert!(ow + 2.0 * crate::render::shape::EAR < crate::window::CANVAS_W);
    }

    #[test]
    fn entrance_plays_once_per_pill_not_per_state() {
        let mut v = AlertView::new();
        v.set(Some(alert(Mood::Offer, vec![("Accept", AlertAction::ShareAccept)])));
        let born = v.born;
        std::thread::sleep(std::time::Duration::from_millis(5));
        v.set(Some(alert(Mood::Receiving(0.0), vec![("Cancel", AlertAction::ShareCancel)])));
        assert_eq!(v.born, born, "same pill: no second entrance");
        assert!(v.mood_since > born, "but the state change is animated");
        assert!(v.buttons_since > born, "and the new buttons arm afresh");
    }

    #[test]
    fn a_state_change_keeps_the_old_state_to_animate_it_out() {
        let mut v = AlertView::new();
        v.set(Some(alert(Mood::Offer, vec![("Accept", AlertAction::ShareAccept)])));
        assert!(v.prev.is_none());
        v.set(Some(alert(Mood::Receiving(0.0), vec![("Cancel", AlertAction::ShareCancel)])));
        assert_eq!(v.prev.as_ref().map(|p| p.mood), Some(Mood::Offer));
        // Progress ticks on the same state keep the snapshot as it was.
        v.set(Some(alert(Mood::Receiving(0.5), vec![("Cancel", AlertAction::ShareCancel)])));
        assert_eq!(v.prev.as_ref().map(|p| p.mood), Some(Mood::Offer));
        // A different pill starts clean.
        let mut other = alert(Mood::Plain, Vec::new());
        other.key = AlertKey::Camera;
        v.set(Some(other));
        assert!(v.prev.is_none());
    }

    #[test]
    fn progress_glides_on_a_spring_and_never_overshoots() {
        let mut v = AlertView::new();
        v.set(Some(alert(Mood::Receiving(0.8), vec![("Cancel", AlertAction::ShareCancel)])));
        let mut last = 0.0;
        for _ in 0..200 {
            v.last_tick -= std::time::Duration::from_millis(7);
            v.tick();
            assert!(v.frac() >= last - 1e-6 && v.frac() <= 0.8 + 1e-4, "{}", v.frac());
            last = v.frac();
        }
        assert!((v.frac() - 0.8).abs() < 0.01);
    }

    #[test]
    fn fresh_buttons_swallow_clicks_instead_of_firing() {
        let mut v = AlertView::new();
        v.set(Some(alert(Mood::Receiving(0.0), vec![("Cancel", AlertAction::ShareCancel)])));
        let r = v.buttons()[0];
        let (x, y) = (r[0] + 5.0, r[1] + 5.0);
        assert!(v.mouse(Mouse::Down, x, y).handled);
        let up = v.mouse(Mouse::Up, x, y);
        assert!(up.handled && up.action.is_none());
        v.buttons_since -= std::time::Duration::from_secs(1);
        v.mouse(Mouse::Down, x, y);
        assert!(v.mouse(Mouse::Up, x, y).action.is_some());
    }

    #[test]
    fn pill_stops_animating_once_settled() {
        let mut v = AlertView::new();
        v.set(Some(alert(Mood::Plain, Vec::new())));
        assert!(v.tick_ms().is_some(), "entrance runs");
        let back = std::time::Duration::from_secs(2);
        v.born -= back;
        v.mood_since -= back;
        v.buttons_since -= back;
        assert!(v.tick_ms().is_none(), "a plain pill is still once settled");
        v.alert.as_mut().unwrap().mood = Mood::Offer;
        assert!(v.tick_ms().is_some(), "an offer keeps pinging");
    }
}
