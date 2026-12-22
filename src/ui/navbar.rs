//! Borderless icon-only main navbar matching `port/draft.html` (lines 590-663)
//! plus spring-animated variable-width segmented sub-nav bars (AI, Settings, Accent).

use super::{
    draw_icon, draw_text_center, expanded_padding, expanded_size, fill_circle, fill_rrect, hit,
    stroke_rrect, NavTab, Theme, MAIN_TABS,
};
use crate::render::icons::Icon;
use crate::render::text::{Style, Text};
use crate::render::{color, Renderer};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

pub const TAB_GAP: f32 = 4.0;

pub fn tab_slot_size(bulk: bool) -> (f32, f32) {
    if bulk { (38.0, 28.0) } else { (36.0, 26.0) }
}

pub fn main_tab_x(bulk: bool, idx: usize) -> f32 {
    let (pad_x, _, _) = expanded_padding(bulk);
    let (tw, _) = tab_slot_size(bulk);
    pad_x + 3.0 + (idx as f32) * (tw + TAB_GAP)
}

#[allow(clippy::too_many_arguments)]
pub fn draw_main_navbar(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    active: NavTab,
    pill_x: f32,
    pill_w: f32,
    connector_label: Option<&str>,
    show_privacy: bool,
    cam_on: bool,
    mic_on: bool,
) {
    let (ew, _) = expanded_size(theme.bulk);
    let (pad_x, pad_t, _) = expanded_padding(theme.bulk);
    let (tw, th) = tab_slot_size(theme.bulk);
    let bar_h = th + 6.0;

    // Borderless transparent rail — ONLY the sliding gold active pill is filled!
    if MAIN_TABS.contains(&active) {
        fill_rrect(
            dc,
            &r.brush,
            pill_x,
            pad_t + 3.0,
            pill_w,
            th,
            th * 0.5,
            theme.active_pill_fill(),
        );
    }

    for (i, tab) in MAIN_TABS.iter().enumerate() {
        let tx = pad_x + 3.0 + (i as f32) * (tw + TAB_GAP);
        let col = if *tab == active { theme.active_icon_color() } else { color::TEXT_2 };
        draw_icon(dc, r, tab.icon(), tx + tw * 0.5, pad_t + 3.0 + th * 0.5, 15.0, col);
    }

    // Right side: Settings button + Camera/Mic privacy dots + optional Connector chip
    let mut rx = ew - pad_x;
    let btn_h = 30.0;
    let btn_y = pad_t + (bar_h - btn_h) * 0.5;
    rx -= btn_h;
    let gear_active = matches!(active, NavTab::SettingsChooser | NavTab::Settings);
    if gear_active {
        fill_rrect(dc, &r.brush, rx, btn_y, btn_h, btn_h, btn_h * 0.5, theme.active_pill_fill());
    }
    let gear_fg = if gear_active { theme.active_icon_color() } else { color::TEXT_2 };
    draw_icon(dc, r, Icon::Settings, rx + btn_h * 0.5, btn_y + btn_h * 0.5, 15.0, gear_fg);
    rx -= 6.0;

    if show_privacy {
        let pw = 34.0;
        rx -= pw;
        if active == NavTab::Privacy {
            fill_rrect(dc, &r.brush, rx, btn_y, pw, btn_h, btn_h * 0.5, theme.active_pill_fill());
        } else if cam_on || mic_on {
            fill_rrect(dc, &r.brush, rx, btn_y, pw, btn_h, btn_h * 0.5, color::SURFACE_1);
        }
        let cy = btn_y + btn_h * 0.5;
        let cam_col = if cam_on { color::OK } else { color::with_alpha(color::OK, 0.30) };
        let mic_col = if mic_on { color::WARN } else { color::with_alpha(color::WARN, 0.30) };
        let cam_r = if cam_on { 3.6 } else { 3.1 };
        let mic_r = if mic_on { 3.6 } else { 3.1 };
        fill_circle(dc, &r.brush, rx + 11.5, cy, cam_r, cam_col);
        fill_circle(dc, &r.brush, rx + 22.5, cy, mic_r, mic_col);
        rx -= 6.0;
    }

    if let Some(lbl) = connector_label {
        let cw = 72.0;
        rx -= cw;
        if active == NavTab::Connector {
            fill_rrect(dc, &r.brush, rx, btn_y, cw, btn_h, btn_h * 0.5, theme.active_pill_fill());
        }
        let fg = if active == NavTab::Connector { theme.active_icon_color() } else { color::TEXT_2 };
        draw_icon(dc, r, Icon::Timer, rx + 14.0, btn_y + btn_h * 0.5, 13.0, theme.accent_color());
        draw_text_center(dc, text, &r.brush, lbl, Style::Mono, rx + 22.0, btn_y, cw - 26.0, btn_h, fg);
    }
}

pub fn hit_main_navbar(
    x: f32,
    y: f32,
    bulk: bool,
    has_connector: bool,
    show_privacy: bool,
) -> Option<NavTab> {
    let (ew, _) = expanded_size(bulk);
    let (pad_x, pad_t, _) = expanded_padding(bulk);
    let (tw, th) = tab_slot_size(bulk);
    let bar_h = th + 6.0;

    if y < pad_t - 4.0 || y > pad_t + bar_h + 4.0 {
        return None;
    }

    for (i, tab) in MAIN_TABS.iter().enumerate() {
        let tx = pad_x + 3.0 + (i as f32) * (tw + TAB_GAP);
        if hit(x, y, tx, pad_t, tw, bar_h) {
            return Some(*tab);
        }
    }

    let mut rx = ew - pad_x;
    let btn_h = 30.0;
    rx -= btn_h;
    if hit(x, y, rx, pad_t, btn_h, bar_h) {
        return Some(NavTab::SettingsChooser);
    }
    rx -= 6.0;

    if show_privacy {
        let pw = 34.0;
        if hit(x, y, rx - pw, pad_t, pw, bar_h) {
            return Some(NavTab::Privacy);
        }
        rx -= pw + 6.0;
    }
    if has_connector {
        let cw = 72.0;
        if hit(x, y, rx - cw, pad_t, cw, bar_h) {
            return Some(NavTab::Connector);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Variable-width animated segmented sub-nav (AI, Settings, Accent mini-seg)
// ---------------------------------------------------------------------------

pub const SEG_GAP: f32 = 2.0;

pub fn seg_total_w(widths: &[f32], pad: f32) -> f32 {
    let sum: f32 = widths.iter().sum();
    let gaps = if widths.len() > 1 { SEG_GAP * (widths.len() - 1) as f32 } else { 0.0 };
    sum + gaps + pad * 2.0
}

pub fn seg_slot(bx: f32, widths: &[f32], pad: f32, idx: usize) -> (f32, f32) {
    let mut x = bx + pad;
    for &w in widths.iter().take(idx) {
        x += w + SEG_GAP;
    }
    let w = widths.get(idx).copied().unwrap_or(widths.first().copied().unwrap_or(48.0));
    (x, w)
}

#[allow(clippy::too_many_arguments)]
pub fn draw_seg_nav(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    bx: f32,
    by: f32,
    h: f32,
    pad: f32,
    bg: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    labels: &[&str],
    widths: &[f32],
    active: usize,
    pill_x: f32,
    pill_w: f32,
) {
    let total_w = seg_total_w(widths, pad);
    fill_rrect(dc, &r.brush, bx, by, total_w, h, h * 0.5, bg);
    stroke_rrect(dc, &r.brush, bx + 0.5, by + 0.5, total_w - 1.0, h - 1.0, (h - 1.0) * 0.5, color::HAIRLINE, 1.0);

    // Sliding animated pill indicator
    let ih = h - pad * 2.0;
    fill_rrect(dc, &r.brush, pill_x, by + pad, pill_w, ih, ih * 0.5, theme.active_pill_fill());
    stroke_rrect(
        dc,
        &r.brush,
        pill_x + 0.5,
        by + pad + 0.5,
        (pill_w - 1.0).max(1.0),
        (ih - 1.0).max(1.0),
        ((ih - 1.0) * 0.5).max(1.0),
        color::HAIRLINE_BRIGHT,
        1.0,
    );

    let mut ix = bx + pad;
    for (i, (&lbl, &w)) in labels.iter().zip(widths.iter()).enumerate() {
        let col = if i == active { theme.active_icon_color() } else { color::TEXT_2 };
        draw_text_center(dc, text, &r.brush, lbl, Style::Caption, ix, by, w, h, col);
        ix += w + SEG_GAP;
    }
}

pub fn hit_seg_nav(
    x: f32,
    y: f32,
    bx: f32,
    by: f32,
    h: f32,
    pad: f32,
    widths: &[f32],
) -> Option<usize> {
    if y < by - 2.0 || y > by + h + 2.0 {
        return None;
    }
    let mut ix = bx + pad;
    for (i, &w) in widths.iter().enumerate() {
        if hit(x, y, ix, by, w, h) {
            return Some(i);
        }
        ix += w + SEG_GAP;
    }
    None
}
