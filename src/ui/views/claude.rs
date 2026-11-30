//! Claude usage: the 5-hour session and the weekly limit as ring cards, with
//! a pin that puts the session gauge in the resting notch.

use crate::features::claude_usage::{fmt_reset, fmt_tokens, Meter, Usage};
use crate::render::color;
use crate::render::icons::{self, Icon};
use crate::render::text::{self, Style};
use crate::ui::*;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::Vector2;

const W: f32 = 420.0;
const H: f32 = 172.0;
const PAD: f32 = 22.0;
const GAP: f32 = 10.0;
const HEAD_Y: f32 = 16.0;
const CARD_Y: f32 = 48.0;
const CARD_H: f32 = 92.0;
/// Above this share of the limit the gauge turns red.
pub const WARN: f32 = 0.9;
const PIN_W: f32 = 112.0;

pub enum ClaudeCmd {
    TogglePin,
}

pub struct ClaudeView {
    pub usage: Usage,
    pub pinned: bool,
    hover_pin: bool,
    press_pin: bool,
}

fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn rr(x: f32, y: f32, w: f32, h: f32, r: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: r, radiusY: r }
}

/// Ring gauge: a faint full circle and a clockwise arc from 12 o'clock.
pub fn ring(cx: &mut DrawCx, x: f32, y: f32, r: f32, width: f32, frac: f32, c: D2D1_COLOR_F) -> Result<()> {
    let b = &cx.r.brush;
    unsafe {
        b.SetColor(&color::with_alpha(color::TEXT, 0.12));
        cx.dc.DrawEllipse(&D2D1_ELLIPSE { point: v(x, y), radiusX: r, radiusY: r }, b, width, None);
        let f = frac.clamp(0.0, 1.0);
        if f > 0.003 {
            let a = f.min(0.9999) * std::f32::consts::TAU;
            let geo = cx.r.factory.CreatePathGeometry()?;
            let s = geo.Open()?;
            s.BeginFigure(v(x, y - r), D2D1_FIGURE_BEGIN_HOLLOW);
            s.AddArc(&D2D1_ARC_SEGMENT {
                point: v(x + r * a.sin(), y - r * a.cos()),
                size: D2D_SIZE_F { width: r, height: r },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if f > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            s.EndFigure(D2D1_FIGURE_END_OPEN);
            s.Close()?;
            b.SetColor(&c);
            cx.dc.DrawGeometry(&geo, b, width, &cx.r.stroke);
        }
    }
    Ok(())
}

pub fn meter_color(m: &Meter) -> D2D1_COLOR_F {
    if m.frac.is_some_and(|f| f >= WARN) {
        color::ALERT
    } else {
        color::ACCENT
    }
}

impl ClaudeView {
    pub fn new(pinned: bool) -> Self {
        ClaudeView { usage: Usage::default(), pinned, hover_pin: false, press_pin: false }
    }

    fn pin_rect() -> (f32, f32, f32, f32) {
        (W - PAD - PIN_W, HEAD_Y - 4.0, PIN_W, 26.0)
    }

    fn card(&self, cx: &mut DrawCx, x: f32, w: f32, label: &str, m: &Meter) -> Result<()> {
        let b = &cx.r.brush;
        unsafe {
            b.SetColor(&color::SURFACE);
            cx.dc.FillRoundedRectangle(&rr(x, CARD_Y, w, CARD_H, 18.0), b);
            b.SetColor(&color::HAIRLINE);
            cx.dc.DrawRoundedRectangle(&rr(x + 0.5, CARD_Y + 0.5, w - 1.0, CARD_H - 1.0, 17.5), b, 1.0, None);
        }
        let c = meter_color(m);
        let (rx, ry, r) = (x + 42.0, CARD_Y + CARD_H * 0.5, 27.0);
        ring(cx, rx, ry, r, 6.0, m.frac.unwrap_or(0.0), c)?;
        // The percentage sits inside the ring.
        let pct = match m.frac {
            Some(f) => format!("{}%", (f * 100.0).round() as u32),
            None => "\u{2014}".to_string(),
        };
        let pl = cx.text.layout(&pct, Style::MonoMid, 80.0)?;
        let pw = text::width(&pl);
        unsafe {
            b.SetColor(&if m.frac.is_some_and(|f| f >= WARN) { color::ALERT } else { color::TEXT });
            cx.dc.DrawTextLayout(v(rx - pw * 0.5, ry - 11.5), &pl, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        let tx = x + 80.0;
        let tw = w - 86.0;
        let l = cx.text.layout_trimmed(label, Style::Title, tw)?;
        let reset = m.resets_at.map(fmt_reset).unwrap_or_else(|| "No reset time".into());
        let rl = cx.text.layout_trimmed(&reset, Style::Caption, tw)?;
        let tokens = if m.tokens > 0 { format!("{} tokens", fmt_tokens(m.tokens)) } else { String::new() };
        let tl = cx.text.layout_trimmed(&tokens, Style::Caption, tw)?;
        unsafe {
            b.SetColor(&color::TEXT);
            cx.dc.DrawTextLayout(v(tx, ry - 26.0), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            b.SetColor(&color::TEXT_2);
            cx.dc.DrawTextLayout(v(tx, ry - 4.0), &rl, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            b.SetColor(&color::with_alpha(color::TEXT, 0.4));
            cx.dc.DrawTextLayout(v(tx, ry + 14.0), &tl, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }
}

impl View for ClaudeView {
    fn size(&self) -> (f32, f32) {
        PAGE
    }

    fn layers(&self) -> Vec<LayerDef> {
        vec![LayerDef::new(0.0, 0.0, W, H, false)]
    }

    fn draw(&mut self, cx: &mut DrawCx, _i: usize) -> Result<()> {
        let b = &cx.r.brush;
        let title = cx.text.layout("Claude usage", Style::Title, 200.0)?;
        unsafe {
            b.SetColor(&color::TEXT);
            cx.dc.DrawTextLayout(v(PAD, HEAD_Y), &title, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        // Pin to the resting notch.
        let (px, py, pw, ph) = Self::pin_rect();
        let label = if self.pinned { "Pinned" } else { "Pin to notch" };
        let ll = cx.text.layout(label, Style::Body, pw)?;
        let lw = text::width(&ll);
        unsafe {
            b.SetColor(&if self.pinned {
                color::with_alpha(color::ACCENT, if self.hover_pin { 0.28 } else { 0.18 })
            } else if self.hover_pin {
                color::with_alpha(color::TEXT, 0.12)
            } else {
                color::SURFACE
            });
            cx.dc.FillRoundedRectangle(&rr(px, py, pw, ph, ph * 0.5), b);
            b.SetColor(&if self.pinned { color::ACCENT } else { color::TEXT_2 });
        }
        let start = px + (pw - lw - 20.0) * 0.5;
        icons::draw(cx.dc, &cx.r.factory, &cx.r.stroke, b, Icon::Pin, start, py + 5.0, 16.0)?;
        unsafe {
            b.SetColor(&if self.pinned { color::ACCENT } else { color::TEXT });
            cx.dc.DrawTextLayout(v(start + 20.0, py + 5.0), &ll, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }

        let w = (W - 2.0 * PAD - GAP) * 0.5;
        let u = self.usage;
        self.card(cx, PAD, w, "Session", &u.session)?;
        self.card(cx, PAD + w + GAP, w, "Weekly", &u.week)?;
        let foot = if u.live {
            "Live from your Claude plan"
        } else if !u.found_logs {
            "No Claude Code activity found yet."
        } else if u.session.frac.is_none() {
            "Turn on [claude] live_limits in config for plan percentages."
        } else {
            "From Claude Code logs"
        };
        let l = cx.text.layout(foot, Style::Caption, W)?;
        unsafe {
            b.SetColor(&color::with_alpha(color::TEXT, 0.4));
            cx.dc.DrawTextLayout(v((W - text::width(&l)) * 0.5, CARD_Y + CARD_H + 9.0), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }

    fn mouse(&mut self, ev: Mouse, x: f32, y: f32) -> Resp {
        let (px, py, pw, ph) = Self::pin_rect();
        let on = x >= px && x < px + pw && y >= py && y < py + ph;
        let mut r = Resp { hand: on, ..Default::default() };
        match ev {
            Mouse::Move | Mouse::Leave => {
                let on = on && ev == Mouse::Move;
                if on != self.hover_pin {
                    self.hover_pin = on;
                    r.redraw = ALL;
                }
            }
            Mouse::Down => {
                self.press_pin = on;
                r.handled = on;
            }
            Mouse::Up => {
                r.handled = self.press_pin;
                if std::mem::take(&mut self.press_pin) && on {
                    self.pinned = !self.pinned;
                    r.redraw = ALL;
                    r.action = Some(Action::Claude(ClaudeCmd::TogglePin));
                }
            }
            _ => {}
        }
        r
    }

    fn tick_ms(&self) -> Option<u32> {
        // "resets in 2h 14m" counts down by the minute.
        Some(60_000)
    }

    fn tick(&mut self) -> Mask {
        ALL
    }
}
