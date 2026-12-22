//! Resting capsule view (180..304 x 34):
//! - Idle with compact rightmost Googly eyes (`12x12px`, cursor-tracking + blink)
//! - Music + optional Pinned AI usage ring/`% left` + External Connector / Privacy / Visualizer
//! - Dedicated lightweight right-edge audio-reactive visualizer layer (`26x22px`)
//! - Calendar meeting countdown, AI quota pin, Drop Tray badge.

use crate::render::icons::Icon;
use crate::render::text::{Style, Text};
use crate::render::{color, Renderer};
use crate::ui::{
    draw_icon, draw_ring, draw_text_center, draw_text_right_vcenter, draw_text_vcenter,
    fill_circle, fill_rrect_accent, Theme,
};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

#[derive(Clone, Debug)]
pub enum CapsuleState {
    Idle { cam: bool, mic: bool },
    Music {
        title: String,
        playing: bool,
        secondary_timer: Option<String>,
        /// Pinned AI quota `(pct_left_label, left_frac)` displayed alongside Music!
        ai_pin: Option<(String, f32)>,
        cam: bool,
        mic: bool,
    },
    Connector {
        title: String,
        value: String,
        progress: Option<f32>,
        ai_pin: Option<(String, f32)>,
        cam: bool,
        mic: bool,
    },
    Calendar { title: String, mins_until: i32, cam: bool, mic: bool },
    AiPin { name: String, label: String, frac: f32, cam: bool, mic: bool },
    Tray { count: usize, cam: bool, mic: bool },
}

impl CapsuleState {
    pub fn shows_visualizer(&self) -> bool {
        matches!(self, CapsuleState::Music { secondary_timer: None, .. })
    }

    pub fn kind_id(&self) -> u8 {
        match self {
            CapsuleState::Idle { .. } => 0,
            CapsuleState::Music { .. } => 1,
            CapsuleState::Connector { .. } => 2,
            CapsuleState::Calendar { .. } => 3,
            CapsuleState::AiPin { .. } => 4,
            CapsuleState::Tray { .. } => 5,
        }
    }
}

fn privacy_dots_w(cam: bool, mic: bool) -> f32 {
    match (cam, mic) {
        (true, true) => 26.0,
        (true, false) | (false, true) => 15.0,
        (false, false) => 0.0,
    }
}

fn draw_privacy_dots_right(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    right_edge: &mut f32,
    cy: f32,
    cam: bool,
    mic: bool,
) {
    if !cam && !mic {
        return;
    }
    if mic {
        fill_circle(dc, &r.brush, *right_edge - 4.0, cy, 3.6, color::WARN);
        *right_edge -= 11.0;
    }
    if cam {
        fill_circle(dc, &r.brush, *right_edge - 4.0, cy, 3.6, color::OK);
        *right_edge -= 11.0;
    }
    *right_edge -= 5.0;
}

pub fn capsule_width(state: &CapsuleState) -> f32 {
    match state {
        CapsuleState::Idle { .. } => 180.0,
        CapsuleState::Music { secondary_timer, ai_pin, cam, mic, .. } => {
            let mut w: f32 = match (secondary_timer.is_some(), ai_pin.is_some()) {
                (true, true) => 308.0,
                (false, true) => 292.0,
                (true, false) => 278.0,
                (false, false) => 242.0,
            };
            w += privacy_dots_w(*cam, *mic);
            w.min(328.0)
        }
        CapsuleState::Connector { ai_pin, cam, mic, .. } => {
            let mut w = if ai_pin.is_some() { 276.0 } else { 236.0 };
            w += privacy_dots_w(*cam, *mic);
            w.min(308.0)
        }
        CapsuleState::Calendar { cam, mic, .. } => 250.0 + privacy_dots_w(*cam, *mic),
        CapsuleState::AiPin { cam, mic, .. } => 236.0 + privacy_dots_w(*cam, *mic),
        CapsuleState::Tray { cam, mic, .. } => 236.0 + privacy_dots_w(*cam, *mic),
    }
}

/// Tiny rect (`26x22` logical px) in canvas-centered coords for the resting capsule visualizer.
pub fn visualizer_rect(w: f32) -> [f32; 4] {
    [w * 0.5 - 38.0, 6.0, 26.0, 22.0]
}

/// Draws ONLY the 4 audio-reactive bars inside `visualizer_rect(w)`.
pub fn draw_visualizer(
    dc: &ID2D1DeviceContext,
    theme: &Theme,
    w: f32,
    bars: [f32; 4],
) {
    let right_edge = w * 0.5 - 14.0;
    let cy = 17.0;
    for (i, &lvl) in bars.iter().enumerate() {
        let bh = (3.2 + lvl.clamp(0.0, 1.0) * 12.8).clamp(3.0, 16.0);
        let bx = right_edge - (4 - i) as f32 * 4.6;
        let _ = fill_rrect_accent(dc, theme, bx, cy - bh * 0.5, 2.6, bh, 1.3);
    }
}

/// Draws the resting capsule content inside a `w x 34` region centered at canvas origin `(0, 0)`.
/// Hero album art ALWAYS sits at `[x0 + 13.0 .. x0 + 33.0]` (`20x20, y=7..27, r=10`),
/// and text strictly begins at `x0 + 41.0` (`8px` clear separation).
#[allow(clippy::too_many_arguments)]
pub fn draw(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    state: &CapsuleState,
    w: f32,
    googly_eyes: bool,
    idle_clock_text: Option<&str>,
    eye_offset: (f32, f32),
    blink: f32,
    inline_viz: Option<[f32; 4]>,
) {
    let x0 = -w * 0.5;
    let h = 34.0;
    let cy = h * 0.5;

    match state {
        CapsuleState::Idle { cam, mic } => {
            // Active Camera/Mic privacy dots on the left of the idle notch (clear of clock / Googly eyes!)
            if *cam || *mic {
                let mut lx = x0 + 18.0;
                if *cam {
                    fill_circle(dc, &r.brush, lx, cy, 3.6, color::OK);
                    lx += 11.5;
                }
                if *mic {
                    fill_circle(dc, &r.brush, lx, cy, 3.6, color::WARN);
                }
            }
            if let Some(clock) = idle_clock_text {
                if *cam || *mic {
                    draw_text_right_vcenter(dc, text, &r.brush, clock, Style::Mono, x0 + 46.0, 0.0, w - 60.0, h, color::TEXT_1);
                } else {
                    draw_text_center(dc, text, &r.brush, clock, Style::Mono, x0 + 14.0, 0.0, w - 28.0, h, color::TEXT_1);
                }
            } else if googly_eyes {
                let ex = w * 0.5 - 30.0;
                for dx in [0.0, 18.0] {
                    let rx = ex + dx;
                    let ry = cy;
                    let eye_h = (6.0 * (1.0 - blink.clamp(0.0, 0.92))).max(0.8);
                    unsafe {
                        r.brush.SetColor(&color::TEXT_1);
                        dc.FillEllipse(
                            &windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                                point: windows_numerics::Vector2 { X: rx, Y: ry },
                                radiusX: 6.0,
                                radiusY: eye_h,
                            },
                            &r.brush,
                        );
                    }
                    if blink < 0.7 {
                        fill_circle(
                            dc,
                            &r.brush,
                            rx + eye_offset.0.clamp(-2.8, 2.8),
                            ry + eye_offset.1.clamp(-2.4, 2.4),
                            2.75,
                            color::BODY,
                        );
                    }
                }
            }
        }
        CapsuleState::Music { title, playing, secondary_timer, ai_pin, cam, mic } => {
            let mut right_edge = w * 0.5 - 14.0;
            if let Some(timer) = secondary_timer {
                let tw = 40.0;
                draw_text_right_vcenter(dc, text, &r.brush, timer, Style::Mono, right_edge - tw, 0.0, tw, h, theme.accent_color());
                draw_icon(dc, r, Icon::Timer, right_edge - tw - 8.0, cy, 12.0, theme.accent_color());
                right_edge -= tw + 20.0;
            } else {
                if let Some(bars) = inline_viz {
                    draw_visualizer(dc, theme, w, bars);
                }
                right_edge -= 28.0;
            }

            // Active camera/mic dots sit cleanly beside visualizer/timer (never hidden!)
            draw_privacy_dots_right(dc, r, &mut right_edge, cy, *cam, *mic);

            // Pinned AI quota badge (mini ring + `% left`) displayed right alongside playing music!
            if let Some((pct_lbl, frac)) = ai_pin {
                let lbl_w = 24.0;
                let ring_r = 5.6;
                let lx = right_edge - lbl_w;
                let rcx = lx - ring_r - 3.5;
                draw_ring(dc, r, theme, rcx, cy, ring_r, 2.0, *frac);
                draw_text_right_vcenter(dc, text, &r.brush, pct_lbl, Style::Mono, lx, 0.0, lbl_w, h, color::TEXT_1);
                right_edge = rcx - ring_r - 10.0;
            }

            let tx = x0 + 41.0;
            let tw = (right_edge - tx).max(20.0);
            let tc = if *playing { color::TEXT_1 } else { color::TEXT_2 };
            draw_text_vcenter(dc, text, &r.brush, title, Style::Caption, tx, 0.0, tw, h, tc);
        }
        CapsuleState::Connector { title, value, progress, ai_pin, cam, mic } => {
            let mut right_edge = w * 0.5 - 14.0;
            let vw = 44.0;
            draw_text_right_vcenter(dc, text, &r.brush, value, Style::Mono, right_edge - vw, 0.0, vw, h, theme.accent_color());
            right_edge -= vw + 8.0;
            draw_privacy_dots_right(dc, r, &mut right_edge, cy, *cam, *mic);
            if let Some((pct_lbl, frac)) = ai_pin {
                let lbl_w = 24.0;
                let ring_r = 5.6;
                let lx = right_edge - lbl_w;
                let rcx = lx - ring_r - 3.5;
                draw_ring(dc, r, theme, rcx, cy, ring_r, 2.0, *frac);
                draw_text_right_vcenter(dc, text, &r.brush, pct_lbl, Style::Mono, lx, 0.0, lbl_w, h, color::TEXT_1);
                right_edge = rcx - ring_r - 8.0;
            }
            if let Some(p) = progress {
                draw_ring(dc, r, theme, x0 + 22.0, cy, 7.6, 2.3, *p);
            } else {
                draw_icon(dc, r, Icon::Timer, x0 + 22.0, cy, 14.0, theme.accent_color());
            }
            let lbl = if title.is_empty() { "Timer" } else { title.as_str() };
            draw_text_vcenter(dc, text, &r.brush, lbl, Style::Caption, x0 + 38.0, 0.0, (right_edge - (x0 + 38.0)).max(24.0), h, color::TEXT_2);
        }
        CapsuleState::Calendar { title, mins_until, cam, mic } => {
            let mut right_edge = w * 0.5 - 14.0;
            draw_privacy_dots_right(dc, r, &mut right_edge, cy, *cam, *mic);
            draw_icon(dc, r, Icon::Calendar, x0 + 22.0, cy, 14.0, theme.accent_color());
            let badge = if *mins_until <= 0 {
                "Now".to_string()
            } else {
                format!("{mins_until}m")
            };
            draw_text_right_vcenter(dc, text, &r.brush, &badge, Style::Mono, right_edge - 32.0, 0.0, 32.0, h, theme.accent_color());
            draw_text_vcenter(dc, text, &r.brush, title, Style::Caption, x0 + 36.0, 0.0, (right_edge - 38.0 - (x0 + 36.0)).max(24.0), h, color::TEXT_1);
        }
        CapsuleState::AiPin { name, label, frac, cam, mic } => {
            let mut right_edge = w * 0.5 - 14.0;
            draw_privacy_dots_right(dc, r, &mut right_edge, cy, *cam, *mic);
            draw_ring(dc, r, theme, x0 + 22.0, cy, 8.0, 2.4, *frac);
            draw_text_right_vcenter(dc, text, &r.brush, label, Style::Mono, right_edge - 38.0, 0.0, 38.0, h, color::TEXT_1);
            draw_text_vcenter(dc, text, &r.brush, name, Style::Caption, x0 + 38.0, 0.0, (right_edge - 44.0 - (x0 + 38.0)).max(24.0), h, color::TEXT_2);
        }
        CapsuleState::Tray { count, cam, mic } => {
            let mut right_edge = w * 0.5 - 14.0;
            draw_privacy_dots_right(dc, r, &mut right_edge, cy, *cam, *mic);
            draw_icon(dc, r, Icon::Tray, x0 + 22.0, cy, 14.0, theme.accent_color());
            let lbl = format!("{count} in tray");
            draw_text_vcenter(dc, text, &r.brush, &lbl, Style::Caption, x0 + 38.0, 0.0, (right_edge - 6.0 - (x0 + 38.0)).max(24.0), h, color::TEXT_1);
        }
    }
}
