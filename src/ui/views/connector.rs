//! Native Connectors v2 & v1-bridged widget view (`timer` / `progress` / `status` / `quota`).
//! Blends directly onto the island floor (matching `port/draft.html`) and inherits Islet's
//! theme, Glass, Bulk Mode, and seamless liquid-gold accents automatically.

use crate::features::connectors::{Handoff, WidgetSpec};
use crate::render::icons::Icon;
use crate::render::text::{Style, Text};
use crate::render::{color, Renderer};
use crate::ui::{
    draw_icon, draw_ring, draw_text, draw_text_center, expanded_padding, expanded_size,
    fill_rrect, fill_rrect_accent_bevel, hit, nav_height, stroke_rrect, Theme,
};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

pub struct ConnActionHit {
    pub connector_id: String,
    pub action_id: String,
    pub handoff: Handoff,
}

fn button_width(label: &str) -> f32 {
    (label.chars().count() as f32 * 7.6 + 26.0).clamp(62.0, 118.0)
}

pub fn draw(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    widget: Option<&WidgetSpec>,
) {
    let (ew, eh) = expanded_size(theme.bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(theme.bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(theme.bulk);
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;

    let Some(w) = widget else {
        draw_icon(dc, r, Icon::Timer, vx + vw * 0.5, vy + vh * 0.36, 24.0, color::TEXT_3);
        draw_text_center(dc, text, &r.brush, "No connected app active", Style::Body, vx, vy + vh * 0.50, vw, 20.0, color::TEXT_2);
        draw_text_center(dc, text, &r.brush, r"\\.\pipe\islet-v1", Style::Mono, vx, vy + vh * 0.64, vw, 18.0, color::TEXT_3);
        return;
    };

    let ring_r = if theme.bulk { 44.0 } else { 38.0 };
    let rcx = vx + ring_r + if theme.bulk { 24.0 } else { 16.0 };
    let rcy = vy + vh * 0.5;
    let prog = w.progress.unwrap_or(1.0);
    draw_ring(dc, r, theme, rcx, rcy, ring_r, 5.5, prog);
    let val_str = if w.value.is_empty() { "—" } else { w.value.as_str() };
    let val_style = if val_str.len() <= 5 { Style::MonoMid } else { Style::Mono };
    draw_text_center(
        dc,
        text,
        &r.brush,
        val_str,
        val_style,
        rcx - ring_r + 6.0,
        rcy - 14.0,
        (ring_r - 6.0) * 2.0,
        28.0,
        color::TEXT_1,
    );

    let mx = rcx + ring_r + if theme.bulk { 28.0 } else { 22.0 };
    let mw = (vx + vw - mx - 12.0).max(80.0);
    let title = if w.title.is_empty() { "Timer" } else { w.title.as_str() };
    let has_actions = !w.actions.is_empty();
    let title_y = if has_actions { rcy - 44.0 } else { rcy - 20.0 };
    draw_text(
        dc,
        text,
        &r.brush,
        title,
        if theme.bulk { Style::TitleBulk } else { Style::Title },
        mx,
        title_y,
        mw,
        color::TEXT_1,
    );
    let sub = if w.subtitle.is_empty() { "External app" } else { w.subtitle.as_str() };
    draw_text(dc, text, &r.brush, sub, Style::Body, mx, title_y + 24.0, mw, color::TEXT_2);

    // Action buttons
    let mut bx = mx;
    let by = title_y + 52.0;
    let bh = 30.0;
    for act in w.actions.iter().take(4) {
        let bw = button_width(&act.label);
        if bx + bw > vx + vw - 4.0 {
            break;
        }
        if act.primary {
            let _ = fill_rrect_accent_bevel(dc, &r.brush, theme, bx, by, bw, bh, bh * 0.5);
            draw_text_center(dc, text, &r.brush, &act.label, Style::BodyMed, bx, by, bw, bh, theme.accent_ink());
        } else {
            fill_rrect(dc, &r.brush, bx, by, bw, bh, bh * 0.5, color::SURFACE_1);
            stroke_rrect(dc, &r.brush, bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, (bh - 1.0) * 0.5, color::HAIRLINE, 1.0);
            draw_text_center(dc, text, &r.brush, &act.label, Style::BodyMed, bx, by, bw, bh, color::TEXT_1);
        }
        bx += bw + 8.0;
    }
}

pub fn hit_test(x: f32, y: f32, bulk: bool, widget: Option<&WidgetSpec>) -> Option<ConnActionHit> {
    let w = widget?;
    let (ew, eh) = expanded_size(bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(bulk);
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;
    let ring_r = if bulk { 44.0 } else { 38.0 };
    let rcx = vx + ring_r + if bulk { 24.0 } else { 16.0 };
    let rcy = vy + vh * 0.5;
    let mut bx = rcx + ring_r + if bulk { 28.0 } else { 22.0 };
    let title_y = if !w.actions.is_empty() { rcy - 44.0 } else { rcy - 20.0 };
    let by = title_y + 52.0;
    let bh = 30.0;
    for act in w.actions.iter().take(4) {
        let bw = button_width(&act.label);
        if bx + bw > vx + vw - 4.0 {
            break;
        }
        if hit(x, y, bx, by, bw, bh) {
            return Some(ConnActionHit {
                connector_id: w.id.clone(),
                action_id: act.id.clone(),
                handoff: act.handoff.clone(),
            });
        }
        bx += bw + 8.0;
    }
    None
}
