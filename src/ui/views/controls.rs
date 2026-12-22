//! Quick Controls matching `port/draft.html` (lines 1398-1463, 2865-2902):
//! - Compact: 2 side-by-side 38px pill sliders, 1x6 row of 62px tiles, 3 clean text action buttons
//! - Bulk: 2-column (1.02fr / 0.98fr) with stacked 44px sliders + 38px actions on left, full-height 3x2 tiles on right
//! - Active tiles use full molten liquid gold (`fill_rrect_accent_bevel`) + dark `#120F07` ink.

use crate::render::icons::Icon;
use crate::render::text::{Style, Text};
use crate::render::{color, Renderer};
use crate::ui::{
    draw_icon, draw_text_center, draw_text_right_vcenter, draw_text_vcenter, expanded_padding,
    expanded_size, fill_rrect, fill_rrect_accent_bevel, hit, nav_height, Theme,
};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

pub struct ControlState {
    pub volume: f32,
    pub muted: bool,
    pub brightness: f32,
    pub wifi: bool,
    pub bluetooth: bool,
    pub dark_mode: bool,
    pub glass: bool,
    pub bulk: bool,
    pub eyes: bool,
}

pub enum CtrlCmd {
    SetVolume(f32),
    SetBrightness(f32),
    ToggleWifi,
    ToggleBluetooth,
    ToggleDark,
    ToggleGlass,
    ToggleBulk,
    ToggleEyes,
    Snip,
    Lock,
    Sleep,
}

#[derive(Clone, Copy)]
struct Layout {
    vol: (f32, f32, f32, f32, f32),    // x, y, w, h, r
    bright: (f32, f32, f32, f32, f32), // x, y, w, h, r
    tiles: (f32, f32, f32, f32, usize, f32, f32), // x, y, w, h, cols, gap, r
    actions: (f32, f32, f32, f32, f32), // x, y, w, h, r
}

fn layout(bulk: bool) -> Layout {
    let (ew, eh) = expanded_size(bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(bulk);
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;

    if bulk {
        let gap = 18.0;
        let lw = (vw - gap) * 0.51;
        let rx = vx + lw + gap;
        let rw = vw - lw - gap;
        Layout {
            vol: (vx, vy, lw, 44.0, 16.0),
            bright: (vx, vy + 54.0, lw, 44.0, 16.0),
            tiles: (rx, vy, rw, vh, 3, 10.0, 18.0),
            actions: (vx, vy + vh - 38.0, lw, 38.0, 16.0),
        }
    } else {
        let stack_h = 38.0 + 12.0 + 62.0 + 12.0 + 34.0;
        let sy = vy + ((vh - stack_h) * 0.5).max(0.0);
        let sw = (vw - 8.0) * 0.5;
        Layout {
            vol: (vx, sy, sw, 38.0, 14.0),
            bright: (vx + sw + 8.0, sy, sw, 38.0, 14.0),
            tiles: (vx, sy + 50.0, vw, 62.0, 6, 8.0, 16.0),
            actions: (vx, sy + 124.0, vw, 34.0, 14.0),
        }
    }
}

pub fn draw(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    st: &ControlState,
) {
    let l = layout(theme.bulk);
    draw_slider(
        dc,
        r,
        text,
        theme,
        l.vol,
        if st.muted { Icon::Muted } else { Icon::Speaker },
        "Vol",
        if st.muted { 0.0 } else { st.volume },
    );
    draw_slider(dc, r, text, theme, l.bright, Icon::Brightness, "Bright", st.brightness);
    draw_tiles(dc, r, text, theme, l.tiles, st);
    draw_actions(dc, r, text, l.actions);
}

#[allow(clippy::too_many_arguments)]
fn draw_slider(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    rect: (f32, f32, f32, f32, f32),
    icon: Icon,
    label: &str,
    val: f32,
) {
    let (x, y, w, h, rad) = rect;
    let v = val.clamp(0.0, 1.0);
    fill_rrect(dc, &r.brush, x, y, w, h, rad, color::SURFACE_1);
    if v > 0.01 {
        let fw = (w * v).max(rad * 1.15);
        let _ = fill_rrect_accent_bevel(dc, &r.brush, theme, x, y, fw.min(w), h, rad);
    }
    let left_col = if v < 0.22 { color::TEXT_1 } else { color::ACCENT_INK };
    let pad = if h > 40.0 { 14.0 } else { 12.0 };
    draw_icon(dc, r, icon, x + pad + 7.5, y + h * 0.5, 15.0, left_col);
    draw_text_vcenter(dc, text, &r.brush, label, Style::BodyMed, x + pad + 21.0, y, w * 0.45, h, left_col);
    let pct = format!("{}%", (v * 100.0).round() as i32);
    let right_col = if v > 0.88 { color::ACCENT_INK } else { color::TEXT_1 };
    draw_text_right_vcenter(dc, text, &r.brush, &pct, Style::Mono, x + w - pad - 44.0, y, 44.0, h, right_col);
}

fn draw_tiles(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    area: (f32, f32, f32, f32, usize, f32, f32),
    st: &ControlState,
) {
    let (x, y, w, h, cols, gap, rad) = area;
    let tiles = [
        (Icon::Wifi, "Wi-Fi", st.wifi),
        (Icon::Bluetooth, "BT", st.bluetooth),
        (Icon::Moon, "Dark", st.dark_mode),
        (Icon::Glass, "Glass", st.glass),
        (Icon::Bulk, "Bulk", st.bulk),
        (Icon::Eye, "Eyes", st.eyes),
    ];
    let rows = (tiles.len() + cols - 1) / cols;
    let tw = (w - gap * (cols as f32 - 1.0)) / cols as f32;
    let th = (h - gap * (rows as f32 - 1.0)) / rows as f32;
    let icon_sz = if theme.bulk { 17.0 } else { 15.0 };

    for (i, (icon, lbl, on)) in tiles.iter().enumerate() {
        let tx = x + (i % cols) as f32 * (tw + gap);
        let ty = y + (i / cols) as f32 * (th + gap);
        if *on {
            let _ = fill_rrect_accent_bevel(dc, &r.brush, theme, tx, ty, tw, th, rad);
        } else {
            fill_rrect(dc, &r.brush, tx, ty, tw, th, rad, color::SURFACE_1);
        }
        let fg = if *on { color::ACCENT_INK } else { color::TEXT_2 };
        let content_h = icon_sz + 5.0 + 14.0;
        let top = ty + (th - content_h) * 0.5;
        draw_icon(dc, r, *icon, tx + tw * 0.5, top + icon_sz * 0.5, icon_sz, fg);
        draw_text_center(
            dc,
            text,
            &r.brush,
            lbl,
            if theme.bulk { Style::BodyMed } else { Style::Caption },
            tx,
            top + icon_sz + 4.0,
            tw,
            15.0,
            fg,
        );
    }
}

fn draw_actions(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    rect: (f32, f32, f32, f32, f32),
) {
    let (x, y, w, h, rad) = rect;
    let labels = ["Snip", "Lock", "Sleep"];
    let gap = 8.0;
    let bw = (w - gap * 2.0) / 3.0;
    for (i, lbl) in labels.iter().enumerate() {
        let bx = x + i as f32 * (bw + gap);
        fill_rrect(dc, &r.brush, bx, y, bw, h, rad, color::SURFACE_1);
        draw_text_center(dc, text, &r.brush, lbl, Style::BodyMed, bx, y, bw, h, color::TEXT_1);
    }
}

pub fn slider_ratio_vol(x: f32, bulk: bool) -> f32 {
    let l = layout(bulk);
    ((x - l.vol.0) / l.vol.2).clamp(0.0, 1.0)
}

pub fn slider_ratio_bright(x: f32, bulk: bool) -> f32 {
    let l = layout(bulk);
    ((x - l.bright.0) / l.bright.2).clamp(0.0, 1.0)
}

pub fn hit_slider(x: f32, y: f32, bulk: bool) -> Option<CtrlCmd> {
    let l = layout(bulk);
    if hit(x, y, l.vol.0, l.vol.1, l.vol.2, l.vol.3) {
        return Some(CtrlCmd::SetVolume(((x - l.vol.0) / l.vol.2).clamp(0.0, 1.0)));
    }
    if hit(x, y, l.bright.0, l.bright.1, l.bright.2, l.bright.3) {
        return Some(CtrlCmd::SetBrightness(((x - l.bright.0) / l.bright.2).clamp(0.0, 1.0)));
    }
    None
}

pub fn hit_test(x: f32, y: f32, bulk: bool) -> Option<CtrlCmd> {
    if let Some(s) = hit_slider(x, y, bulk) {
        return Some(s);
    }
    let l = layout(bulk);

    let (tx0, ty0, tw_all, th_all, cols, gap, _) = l.tiles;
    let cmds = [
        CtrlCmd::ToggleWifi,
        CtrlCmd::ToggleBluetooth,
        CtrlCmd::ToggleDark,
        CtrlCmd::ToggleGlass,
        CtrlCmd::ToggleBulk,
        CtrlCmd::ToggleEyes,
    ];
    let rows = (cmds.len() + cols - 1) / cols;
    let tw = (tw_all - gap * (cols as f32 - 1.0)) / cols as f32;
    let th = (th_all - gap * (rows as f32 - 1.0)) / rows as f32;
    for (i, cmd) in cmds.into_iter().enumerate() {
        let tx = tx0 + (i % cols) as f32 * (tw + gap);
        let ty = ty0 + (i / cols) as f32 * (th + gap);
        if hit(x, y, tx, ty, tw, th) {
            return Some(cmd);
        }
    }

    let (ax, ay, aw, ah, _) = l.actions;
    let agap = 8.0;
    let bw = (aw - agap * 2.0) / 3.0;
    if hit(x, y, ax, ay, bw, ah) { return Some(CtrlCmd::Snip); }
    if hit(x, y, ax + bw + agap, ay, bw, ah) { return Some(CtrlCmd::Lock); }
    if hit(x, y, ax + (bw + agap) * 2.0, ay, bw, ah) { return Some(CtrlCmd::Sleep); }
    None
}
