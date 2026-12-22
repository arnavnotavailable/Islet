//! Privacy "In use" view matching `port/draft.html` — two 60px Camera & Microphone
//! cards with circular icon badges, active app names (or "Not in use"), and status dots.

use crate::render::icons::Icon;
use crate::render::text::{Style, Text};
use crate::render::{color, Renderer};
use crate::ui::{
    draw_icon, draw_text, expanded_padding, expanded_size, fill_circle, fill_rrect, nav_height,
    stroke_rrect, Theme,
};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

#[allow(clippy::too_many_arguments)]
fn draw_device_card(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    vx: f32,
    ry: f32,
    vw: f32,
    icon: Icon,
    title: &str,
    apps: &[String],
    active_col: D2D1_COLOR_F,
    badge_bg_active: D2D1_COLOR_F,
    badge_border_active: D2D1_COLOR_F,
) {
    let active = !apps.is_empty();
    let card_h = 60.0;
    fill_rrect(dc, &r.brush, vx, ry, vw, card_h, 16.0, color::ROW_BG);

    // 32px circular icon badge on the left
    let bx = vx + 15.0;
    let by = ry + (card_h - 32.0) * 0.5;
    let bbg = if active { badge_bg_active } else { color::SURFACE_2 };
    let bbr = if active { badge_border_active } else { color::HAIRLINE };
    let ifg = if active { active_col } else { color::TEXT_3 };
    fill_rrect(dc, &r.brush, bx, by, 32.0, 32.0, 16.0, bbg);
    stroke_rrect(dc, &r.brush, bx + 0.5, by + 0.5, 31.0, 31.0, 15.5, bbr, 1.0);
    draw_icon(dc, r, icon, bx + 16.0, by + 16.0, 15.0, ifg);

    // Title + active apps (or "Not in use")
    let tx = bx + 44.0;
    let tw = (vw - 88.0).max(80.0);
    draw_text(dc, text, &r.brush, title, Style::BodyMed, tx, ry + 13.0, tw, color::TEXT_1);
    let sub = if active { apps.join(" · ") } else { "Not in use".into() };
    let sub_col = if active { color::TEXT_2 } else { color::TEXT_3 };
    draw_text(dc, text, &r.brush, &sub, Style::Caption, tx, ry + 32.0, tw, sub_col);

    // Status dot on right
    let dot_col = if active { active_col } else { color::with_alpha(active_col, 0.22) };
    let dot_r = if active { 3.6 } else { 3.1 };
    fill_circle(dc, &r.brush, vx + vw - 20.0, ry + card_h * 0.5, dot_r, dot_col);
}

pub fn draw(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    cam_apps: &[String],
    mic_apps: &[String],
) {
    let (ew, eh) = expanded_size(theme.bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(theme.bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(theme.bulk);
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;

    let total_h = 60.0 * 2.0 + 10.0;
    let top = vy + ((vh - total_h) * 0.5).max(4.0);

    draw_device_card(
        dc,
        r,
        text,
        vx,
        top,
        vw,
        Icon::Camera,
        "Camera",
        cam_apps,
        color::OK,
        color::with_alpha(color::OK, 0.14),
        color::with_alpha(color::OK, 0.34),
    );
    draw_device_card(
        dc,
        r,
        text,
        vx,
        top + 70.0,
        vw,
        Icon::Mic,
        "Microphone",
        mic_apps,
        color::WARN,
        color::SURFACE_2,
        color::HAIRLINE_BRIGHT,
    );
}
