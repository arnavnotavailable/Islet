//! Switchable AI Limit Viewer (`Antigravity` / `Claude` / `Codex` / `All`):
//! - Split into `draw_sub_header` (Layer 1, never blurs on sub-tab switch!) and
//!   `draw_body` (Layer 2, only this blurs when switching Antigravity / Claude / Codex / All!)
//! - Ring shows `% left` (with crisp `"left"` caption), Session & Weekly bars show `% left`,
//!   and a dedicated `Tokens used` statistic line sits cleanly underneath.

use crate::core::config::AiPin;
use crate::features::ai_limits::{select_capsule_pin, ProviderQuota};
use crate::render::icons::Icon;
use crate::render::text::{Style, Text};
use crate::render::{color, Renderer};
use crate::ui::navbar::{draw_seg_nav, hit_seg_nav, seg_slot};
use crate::ui::{
    draw_icon, draw_ring, draw_text_center, draw_text_right_vcenter, draw_text_vcenter,
    expanded_padding, expanded_size, fill_rrect, fill_rrect_accent, hit, nav_height, stroke_rrect,
    Theme,
};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

pub const SUB_LABELS: [&str; 4] = ["Antigravity", "Claude", "Codex", "All"];
pub const SUB_WIDTHS: [f32; 4] = [84.0, 60.0, 58.0, 42.0];
const SUB_H: f32 = 28.0;
const SUB_PAD: f32 = 3.0;

pub enum AiCmd {
    SelectTab(usize),
    SetPin(AiPin),
}

pub fn sub_nav_origin(bulk: bool) -> (f32, f32) {
    let (pad_x, pad_t, _) = expanded_padding(bulk);
    (pad_x, pad_t + nav_height(bulk))
}

pub fn sub_nav_slot(bulk: bool, idx: usize) -> (f32, f32) {
    let (bx, _) = sub_nav_origin(bulk);
    seg_slot(bx, &SUB_WIDTHS, SUB_PAD, idx)
}

/// Y coordinate separating the stationary sub-header (Layer 1) from the morphing body (Layer 2).
pub fn body_top(bulk: bool) -> f32 {
    let (_, pad_t, _) = expanded_padding(bulk);
    pad_t + nav_height(bulk) + 34.0
}

fn is_provider_pinned(providers: &[ProviderQuota], id: &str, pin: AiPin) -> bool {
    match pin {
        AiPin::None => false,
        AiPin::Antigravity => id == "antigravity",
        AiPin::Claude => id == "claude",
        AiPin::Codex => id == "codex",
        AiPin::Auto => select_capsule_pin(providers, pin).is_some_and(|p| p.id == id),
    }
}

/// Draws ONLY the sub-navigation bar (`Antigravity | Claude | Codex | All`) + Pin button.
/// Lives on Layer 1 so switching sub-tabs NEVER blurs the sub-nav!
#[allow(clippy::too_many_arguments)]
pub fn draw_sub_header(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    providers: &[ProviderQuota],
    sub_tab: usize,
    sub_pill_x: f32,
    sub_pill_w: f32,
    pin: AiPin,
) {
    let (ew, _) = expanded_size(theme.bulk);
    let (pad_x, pad_t, _) = expanded_padding(theme.bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(theme.bulk);
    let vw = ew - pad_x * 2.0;

    draw_seg_nav(
        dc,
        r,
        text,
        theme,
        vx,
        vy,
        SUB_H,
        SUB_PAD,
        color::SURFACE_1,
        &SUB_LABELS,
        &SUB_WIDTHS,
        sub_tab,
        sub_pill_x,
        sub_pill_w,
    );

    if sub_tab < 3 {
        let target_id = match sub_tab {
            0 => "antigravity",
            1 => "claude",
            _ => "codex",
        };
        let is_pinned = is_provider_pinned(providers, target_id, pin);
        let px = vx + vw - 28.0;
        fill_rrect(
            dc,
            &r.brush,
            px,
            vy,
            28.0,
            28.0,
            14.0,
            if is_pinned { theme.active_pill_fill() } else { color::SURFACE_1 },
        );
        if !is_pinned {
            stroke_rrect(dc, &r.brush, px + 0.5, vy + 0.5, 27.0, 27.0, 13.5, color::HAIRLINE, 1.0);
        }
        draw_icon(
            dc,
            r,
            Icon::Pin,
            px + 14.0,
            vy + 14.0,
            13.5,
            if is_pinned { theme.active_icon_color() } else { color::TEXT_2 },
        );
    }
}

/// Draws ONLY the provider metrics / overview cards below `body_top(bulk)`.
/// Lives on Layer 2 so ONLY the body morph-blurs on sub-tab switches!
#[allow(clippy::too_many_arguments)]
pub fn draw_body(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    providers: &[ProviderQuota],
    sub_tab: usize,
    meter_t: f32,
    pin: AiPin,
) {
    let (ew, eh) = expanded_size(theme.bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(theme.bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(theme.bulk);
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;
    let mt = meter_t.clamp(0.0, 1.0);

    let body_y = vy + 38.0;
    let body_h = vh - 38.0;

    if sub_tab == 3 {
        let cols = providers.len().clamp(1, 3);
        let gap = 10.0;
        let cw = (vw - gap * (cols as f32 - 1.0)) / cols as f32;
        for (i, p) in providers.iter().take(3).enumerate() {
            let cx = vx + i as f32 * (cw + gap);
            let is_pinned = is_provider_pinned(providers, &p.id, pin);
            let bg = if is_pinned { theme.active_pill_fill() } else { color::rgb(0x121217, 1.0) };
            fill_rrect(dc, &r.brush, cx, body_y, cw, body_h, 18.0, bg);

            let content_h = 50.0 + 7.0 + 16.0 + 4.0 + 14.0;
            let top = body_y + ((body_h - content_h) * 0.5).max(8.0);
            let rcy = top + 25.0;
            draw_ring(dc, r, theme, cx + cw * 0.5, rcy, 22.5, 4.5, p.session_bar_frac() * mt);
            let pct_s = p.ring_label(mt);
            draw_text_center(dc, text, &r.brush, &pct_s, Style::Mono, cx, top, cw, 50.0, color::TEXT_1);
            draw_text_center(dc, text, &r.brush, &p.name, Style::BodyMed, cx + 6.0, top + 57.0, cw - 12.0, 16.0, color::TEXT_1);
            draw_text_center(dc, text, &r.brush, &p.session_reset, Style::Mono, cx + 6.0, top + 75.0, cw - 12.0, 14.0, color::TEXT_3);
        }
        return;
    }

    let target_id = match sub_tab {
        0 => "antigravity",
        1 => "claude",
        _ => "codex",
    };
    let Some(p) = providers.iter().find(|q| q.id == target_id).or_else(|| providers.first()) else {
        return;
    };

    // Left hero gauge ring showing `% left`
    let ring_r = if theme.bulk { 37.0 } else { 32.0 };
    let stroke_w = if theme.bulk { 6.0 } else { 5.5 };
    let rcx = vx + 8.0 + ring_r + 3.0;
    let rcy = body_y + body_h * 0.5;
    let sf = p.session_bar_frac();
    draw_ring(dc, r, theme, rcx, rcy, ring_r, stroke_w, sf * mt);
    let pct_str = p.ring_label(mt);
    if p.has_data() {
        draw_text_center(
            dc,
            text,
            &r.brush,
            &pct_str,
            Style::MonoMid,
            rcx - ring_r,
            rcy - 16.0,
            ring_r * 2.0,
            20.0,
            color::TEXT_1,
        );
        draw_text_center(
            dc,
            text,
            &r.brush,
            "left",
            Style::Caption,
            rcx - ring_r,
            rcy + 4.0,
            ring_r * 2.0,
            14.0,
            color::TEXT_3,
        );
    } else {
        draw_text_center(
            dc,
            text,
            &r.brush,
            "—",
            Style::MonoMid,
            rcx - ring_r,
            rcy - ring_r,
            ring_r * 2.0,
            ring_r * 2.0,
            color::TEXT_2,
        );
    }

    // Right metric rows (`Session` & `Weekly` % left) + separate `Tokens used` statistic row
    let mx = rcx + ring_r + if theme.bulk { 28.0 } else { 22.0 };
    let mw = (vx + vw - mx - 8.0).max(100.0);
    let label_w = 54.0;
    let reset_w = 88.0;
    let bar_x = mx + label_w + 10.0;
    let bar_w = (mw - label_w - reset_w - 20.0).max(40.0);

    let s_right = p.session_right_label();
    let w_right = p.weekly_right_label();

    // Row 1: Session (% left)
    let sy = rcy - 28.0;
    draw_text_vcenter(dc, text, &r.brush, "Session", Style::Body, mx, sy, label_w, 18.0, color::TEXT_2);
    fill_rrect(dc, &r.brush, bar_x, sy + 6.0, bar_w, 6.0, 3.0, color::SURFACE_2);
    let sw = bar_w * sf * mt;
    if sw > 1.0 {
        let _ = fill_rrect_accent(dc, theme, bar_x, sy + 6.0, sw.max(6.0).min(bar_w), 6.0, 3.0);
    }
    draw_text_right_vcenter(dc, text, &r.brush, &s_right, Style::Mono, mx + mw - reset_w, sy, reset_w, 18.0, color::TEXT_1);

    // Row 2: Weekly (% left)
    let wy = rcy - 3.0;
    let wf = p.weekly_bar_frac();
    draw_text_vcenter(dc, text, &r.brush, "Weekly", Style::Body, mx, wy, label_w, 18.0, color::TEXT_2);
    fill_rrect(dc, &r.brush, bar_x, wy + 6.0, bar_w, 6.0, 3.0, color::SURFACE_2);
    let ww = bar_w * wf * mt;
    if ww > 1.0 {
        let _ = fill_rrect_accent(dc, theme, bar_x, wy + 6.0, ww.max(6.0).min(bar_w), 6.0, 3.0);
    }
    draw_text_right_vcenter(dc, text, &r.brush, &w_right, Style::Mono, mx + mw - reset_w, wy, reset_w, 18.0, color::TEXT_1);

    // Row 3: Separate `Tokens used` statistic
    let ty = rcy + 22.0;
    draw_text_vcenter(dc, text, &r.brush, "Tokens used", Style::Caption, mx, ty, 78.0, 16.0, color::TEXT_3);
    let tok_val = p.tokens_used_value();
    draw_text_right_vcenter(dc, text, &r.brush, &tok_val, Style::Mono, mx + 80.0, ty, (mw - 80.0).max(40.0), 16.0, color::TEXT_2);
}

/// Convenience wrapper drawing both sub-header and body (used by snapshots).
#[allow(clippy::too_many_arguments)]
pub fn draw(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    providers: &[ProviderQuota],
    sub_tab: usize,
    sub_pill_x: f32,
    sub_pill_w: f32,
    meter_t: f32,
    pin: AiPin,
) {
    draw_sub_header(dc, r, text, theme, providers, sub_tab, sub_pill_x, sub_pill_w, pin);
    draw_body(dc, r, text, theme, providers, sub_tab, meter_t, pin);
}

pub fn hit_test(
    x: f32,
    y: f32,
    bulk: bool,
    sub_tab: usize,
    pin: AiPin,
    providers: &[ProviderQuota],
) -> Option<AiCmd> {
    let (ew, eh) = expanded_size(bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(bulk);
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;

    if let Some(i) = hit_seg_nav(x, y, vx, vy, SUB_H, SUB_PAD, &SUB_WIDTHS) {
        return Some(AiCmd::SelectTab(i));
    }
    if sub_tab < 3 && hit(x, y, vx + vw - 30.0, vy - 2.0, 32.0, 32.0) {
        let (target_id, target_pin) = match sub_tab {
            0 => ("antigravity", AiPin::Antigravity),
            1 => ("claude", AiPin::Claude),
            _ => ("codex", AiPin::Codex),
        };
        // Unpinning ALWAYS clears to `AiPin::None` (never falls back to `Auto`!).
        let next = if is_provider_pinned(providers, target_id, pin) {
            AiPin::None
        } else {
            target_pin
        };
        return Some(AiCmd::SetPin(next));
    }
    if sub_tab == 3 {
        let body_y = vy + 38.0;
        let body_h = vh - 38.0;
        let gap = 10.0;
        let cw = (vw - gap * 2.0) / 3.0;
        for i in 0..3 {
            let cx = vx + i as f32 * (cw + gap);
            if hit(x, y, cx, body_y, cw, body_h) {
                return Some(AiCmd::SelectTab(i));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_button_unpins_to_none() {
        let provs = vec![ProviderQuota {
            id: "antigravity".into(),
            name: "Antigravity".into(),
            session_left_pct: Some(70.0),
            weekly_left_pct: Some(80.0),
            session_tokens: 100,
            weekly_tokens: 200,
            session_reset: "2h".into(),
            weekly_reset: "7d".into(),
            status: "ok".into(),
            source: "test".into(),
        }];
        let (ew, _) = expanded_size(false);
        let (pad_x, pad_t, _) = expanded_padding(false);
        let px = ew - pad_x - 14.0;
        let py = pad_t + nav_height(false) + 14.0;

        // Unpinned -> pin Antigravity
        assert!(matches!(hit_test(px, py, false, 0, AiPin::None, &provs), Some(AiCmd::SetPin(AiPin::Antigravity))));
        // Pinned Antigravity -> unpin to None (never Auto!)
        assert!(matches!(hit_test(px, py, false, 0, AiPin::Antigravity, &provs), Some(AiCmd::SetPin(AiPin::None))));
        // Auto-pinned Antigravity -> unpin to None!
        assert!(matches!(hit_test(px, py, false, 0, AiPin::Auto, &provs), Some(AiCmd::SetPin(AiPin::None))));
    }
}
