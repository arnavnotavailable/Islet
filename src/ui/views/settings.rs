//! Settings Chooser & In-Notch Settings matching `port/draft.html`
//! (lines 1465-1532, 2904-2985):
//! - Chooser: 2 side-by-side full-height cards (`Islet settings` | `System settings`)
//! - Settings: circular Back button + centered spring-animated sub-nav (`Style | Hooks | Feel | Links`)
//! - 2-column grid of crisp `#131318` rows (`40px` Compact / `48px` Bulk) with animated 3-way Accent pill
//!   and independent toggles for every style option, hook, feel option, and link.

use crate::core::config::{AccentMode, Config, Trigger};
use crate::features::notifications::NotifStatus;
use crate::render::icons::Icon;
use crate::render::text::{Style, Text};
use crate::render::{color, Renderer};
use crate::ui::navbar::{draw_seg_nav, hit_seg_nav, seg_slot, seg_total_w};
use crate::ui::{
    draw_icon, draw_text, draw_text_center, draw_text_right_vcenter, draw_text_vcenter,
    draw_toggle, expanded_padding, expanded_size, fill_rrect, hit, nav_height, stroke_rrect, Theme,
};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

pub const SUB_LABELS: [&str; 4] = ["Style", "Hooks", "Feel", "Links"];
pub const SUB_WIDTHS: [f32; 4] = [56.0, 60.0, 52.0, 56.0];
const SUB_H: f32 = 28.0;
const SUB_PAD: f32 = 3.0;

pub const ACCENT_LABELS: [&str; 3] = ["Off", "Gold", "Liquid"];
pub const ACCENT_WIDTHS: [f32; 3] = [42.0, 48.0, 56.0];
const ACCENT_H: f32 = 24.0;
const ACCENT_PAD: f32 = 2.0;

pub enum ChooserCmd {
    OpenIslet,
    OpenWindows,
}

pub enum SettingsCmd {
    Back,
    SelectTab(usize),
    SetAccent(AccentMode),
    ToggleGlass,
    ToggleAlbumTint,
    ToggleEyes,
    ToggleIdleClock,
    ToggleBulk,
    ToggleHookVolume,
    ToggleHookBrightness,
    ToggleHookKbLight,
    ToggleHookLockKeys,
    ToggleHookNotifications,
    ToggleHideOsd,
    ToggleHoverOpen,
    ToggleAutoHide,
    ToggleHideFullscreen,
    ToggleReduceMotion,
    ToggleLyrics,
    ReloadCalendar,
    OpenConfig,
}

pub fn sub_nav_origin(bulk: bool) -> (f32, f32) {
    let (ew, _) = expanded_size(bulk);
    let (pad_x, pad_t, _) = expanded_padding(bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(bulk);
    let vw = ew - pad_x * 2.0;
    let total = seg_total_w(&SUB_WIDTHS, SUB_PAD);
    (vx + (vw - total) * 0.5, vy)
}

pub fn sub_nav_slot(bulk: bool, idx: usize) -> (f32, f32) {
    let (bx, _) = sub_nav_origin(bulk);
    seg_slot(bx, &SUB_WIDTHS, SUB_PAD, idx)
}

fn accent_card_w(bulk: bool) -> f32 {
    if bulk { 348.0 } else { 248.0 }
}

pub fn accent_seg_origin(bulk: bool) -> (f32, f32) {
    let (pad_x, pad_t, _) = expanded_padding(bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(bulk);
    let gy = vy + 38.0;
    let row_h = if bulk { 48.0 } else { 40.0 };
    let total = seg_total_w(&ACCENT_WIDTHS, ACCENT_PAD);
    (vx + accent_card_w(bulk) - 10.0 - total, gy + (row_h - ACCENT_H) * 0.5)
}

pub fn accent_seg_slot(bulk: bool, mode: AccentMode) -> (f32, f32) {
    let (bx, _) = accent_seg_origin(bulk);
    let idx = match mode {
        AccentMode::Off => 0,
        AccentMode::Gold => 1,
        AccentMode::Liquid => 2,
    };
    seg_slot(bx, &ACCENT_WIDTHS, ACCENT_PAD, idx)
}

/// Y coordinate separating the stationary sub-header (Layer 1) from the morphing body (Layer 2).
pub fn body_top(bulk: bool) -> f32 {
    let (_, pad_t, _) = expanded_padding(bulk);
    pad_t + nav_height(bulk) + 34.0
}

// ---------------------------------------------------------------------------
// Settings Chooser (`Islet settings` | `System settings`)
// ---------------------------------------------------------------------------

pub fn draw_chooser(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
) {
    let (ew, eh) = expanded_size(theme.bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(theme.bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(theme.bulk);
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;

    let gap = 12.0;
    let cw = (vw - gap) * 0.5;
    let cards = [
        (Icon::Settings, "Islet settings", "Obsidian, glass, popups, feel"),
        (Icon::Monitor, "System settings", "Open Windows Settings app"),
    ];
    for (i, (icon, title, sub)) in cards.iter().enumerate() {
        let cx = vx + i as f32 * (cw + gap);
        fill_rrect(dc, &r.brush, cx, vy, cw, vh, 18.0, color::SURFACE_1);
        stroke_rrect(dc, &r.brush, cx + 0.5, vy + 0.5, cw - 1.0, vh - 1.0, 17.5, color::HAIRLINE, 1.0);

        // 38x38 gold-tinted icon badge at top-left
        let ix = cx + 18.0;
        let iy = vy + 18.0;
        fill_rrect(dc, &r.brush, ix, iy, 38.0, 38.0, 12.0, theme.active_pill_fill());
        stroke_rrect(dc, &r.brush, ix + 0.5, iy + 0.5, 37.0, 37.0, 11.5, color::HAIRLINE_BRIGHT, 1.0);
        draw_icon(dc, r, *icon, ix + 19.0, iy + 19.0, 18.0, theme.active_icon_color());

        // Bottom-left title & subtitle
        let ty = vy + vh - 52.0;
        draw_text(dc, text, &r.brush, title, Style::Label, cx + 18.0, ty, cw - 36.0, color::TEXT_1);
        draw_text(dc, text, &r.brush, sub, Style::Caption, cx + 18.0, ty + 20.0, cw - 36.0, color::TEXT_2);
    }
}

pub fn hit_test_chooser(x: f32, y: f32, bulk: bool) -> Option<ChooserCmd> {
    let (ew, eh) = expanded_size(bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(bulk);
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;
    let gap = 12.0;
    let cw = (vw - gap) * 0.5;
    if hit(x, y, vx, vy, cw, vh) {
        return Some(ChooserCmd::OpenIslet);
    }
    if hit(x, y, vx + cw + gap, vy, cw, vh) {
        return Some(ChooserCmd::OpenWindows);
    }
    None
}

// ---------------------------------------------------------------------------
// In-Notch Settings (`Style` | `Hooks` | `Feel` | `Links`)
// ---------------------------------------------------------------------------

/// Draws ONLY the Back button + centered sub-nav (`Style | Hooks | Feel | Links`).
/// Lives on Layer 1 so switching Settings sub-tabs NEVER blurs the sub-nav!
#[allow(clippy::too_many_arguments)]
pub fn draw_sub_header(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    sub_tab: usize,
    sub_pill_x: f32,
    sub_pill_w: f32,
) {
    let (pad_x, pad_t, _) = expanded_padding(theme.bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(theme.bulk);

    fill_rrect(dc, &r.brush, vx, vy, 28.0, 28.0, 14.0, color::SURFACE_1);
    stroke_rrect(dc, &r.brush, vx + 0.5, vy + 0.5, 27.0, 27.0, 13.5, color::HAIRLINE, 1.0);
    draw_icon(dc, r, Icon::ChevronLeft, vx + 14.0, vy + 14.0, 13.0, color::TEXT_2);

    let (sbx, sby) = sub_nav_origin(theme.bulk);
    draw_seg_nav(
        dc,
        r,
        text,
        theme,
        sbx,
        sby,
        SUB_H,
        SUB_PAD,
        color::SURFACE_1,
        &SUB_LABELS,
        &SUB_WIDTHS,
        sub_tab,
        sub_pill_x,
        sub_pill_w,
    );
}

/// Draws ONLY the 2-column settings grid below `body_top(bulk)`.
/// Lives on Layer 2 so ONLY the body morph-blurs on sub-tab switch!
#[allow(clippy::too_many_arguments)]
pub fn draw_body(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    cfg: &Config,
    sub_tab: usize,
    accent_pill_x: f32,
    accent_pill_w: f32,
    notif_status: NotifStatus,
) {
    let (ew, _) = expanded_size(theme.bulk);
    let (pad_x, pad_t, _) = expanded_padding(theme.bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(theme.bulk);
    let vw = ew - pad_x * 2.0;

    let gy = vy + 38.0;
    let row_h = if theme.bulk { 48.0 } else { 40.0 };
    let gap = if theme.bulk { 8.0 } else { 7.0 };
    let rad = if theme.bulk { 14.0 } else { 13.0 };
    let cw = (vw - gap) * 0.5;

    match sub_tab {
        0 => {
            let acw = accent_card_w(theme.bulk);
            fill_rrect(dc, &r.brush, vx, gy, acw, row_h, rad, color::ROW_BG);
            draw_text_vcenter(dc, text, &r.brush, "Accent", Style::BodyMed, vx + 13.0, gy, 72.0, row_h, color::TEXT_1);
            let (ax, ay) = accent_seg_origin(theme.bulk);
            let a_idx = match cfg.accent_mode {
                AccentMode::Off => 0,
                AccentMode::Gold => 1,
                AccentMode::Liquid => 2,
            };
            draw_seg_nav(
                dc,
                r,
                text,
                theme,
                ax,
                ay,
                ACCENT_H,
                ACCENT_PAD,
                color::SURFACE_2,
                &ACCENT_LABELS,
                &ACCENT_WIDTHS,
                a_idx,
                accent_pill_x,
                accent_pill_w,
            );

            // Row 0 right: Idle time toggle (replaces googly eyes with live time while idle)
            let tx = vx + acw + gap;
            let tw = (vw - acw - gap).max(120.0);
            draw_toggle_row(dc, r, text, theme, tx, gy, tw, row_h, rad, "Idle time", cfg.idle_clock);

            let items = [
                ("Smoked glass", cfg.glass),
                ("Album tint", cfg.album_tint),
                ("Googly eyes", cfg.googly_eyes),
                ("Bulk mode", cfg.bulk_mode),
            ];
            for (i, (lbl, on)) in items.iter().enumerate() {
                let cx = vx + (i % 2) as f32 * (cw + gap);
                let cy = gy + (1 + i / 2) as f32 * (row_h + gap);
                draw_toggle_row(dc, r, text, theme, cx, cy, cw, row_h, rad, lbl, *on);
            }
        }
        1 => {
            let items = [
                ("Volume", cfg.hooks.volume),
                ("Screen brightness", cfg.hooks.brightness),
                ("Keyboard light", cfg.hooks.keyboard_light),
                ("Lock keys", cfg.hooks.lock_keys),
                ("Notifications", cfg.hooks.notifications),
                ("Hide system OSD", cfg.hooks.hide_system_osd),
            ];
            for (i, (lbl, on)) in items.iter().enumerate() {
                let cx = vx + (i % 2) as f32 * (cw + gap);
                let cy = gy + (i / 2) as f32 * (row_h + gap);
                draw_toggle_row(dc, r, text, theme, cx, cy, cw, row_h, rad, lbl, *on);
            }
        }
        2 => {
            let items = [
                ("Hover open", cfg.expand_trigger == Trigger::Hover),
                ("Auto-hide", cfg.auto_hide),
                ("Hide fullscreen", cfg.hide_fullscreen),
                ("Reduce motion", cfg.effective_reduce_motion()),
            ];
            for (i, (lbl, on)) in items.iter().enumerate() {
                let cx = vx + (i % 2) as f32 * (cw + gap);
                let cy = gy + (i / 2) as f32 * (row_h + gap);
                draw_toggle_row(dc, r, text, theme, cx, cy, cw, row_h, rad, lbl, *on);
            }
        }
        _ => {
            draw_toggle_row(dc, r, text, theme, vx, gy, cw, row_h, rad, "Lyrics", cfg.lyrics_enabled);
            draw_action_row(dc, r, text, vx + cw + gap, gy, cw, row_h, rad, "Calendar", "Sync");
            let note = match notif_status {
                NotifStatus::Active => "Active",
                NotifStatus::ActiveUia => "Active",
                NotifStatus::Disabled => "Off",
                NotifStatus::Unavailable => "Unavailable",
            };
            draw_note_row(dc, r, text, vx, gy + row_h + gap, cw, row_h, rad, "Notifs", note);
            draw_action_row(dc, r, text, vx + cw + gap, gy + row_h + gap, cw, row_h, rad, "Config", "Edit");
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    cfg: &Config,
    sub_tab: usize,
    sub_pill_x: f32,
    sub_pill_w: f32,
    accent_pill_x: f32,
    accent_pill_w: f32,
    notif_status: NotifStatus,
) {
    draw_sub_header(dc, r, text, theme, sub_tab, sub_pill_x, sub_pill_w);
    draw_body(dc, r, text, theme, cfg, sub_tab, accent_pill_x, accent_pill_w, notif_status);
}

#[allow(clippy::too_many_arguments)]
fn draw_toggle_row(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rad: f32,
    label: &str,
    on: bool,
) {
    fill_rrect(dc, &r.brush, x, y, w, h, rad, color::ROW_BG);
    draw_text_vcenter(dc, text, &r.brush, label, Style::BodyMed, x + 13.0, y, w - 62.0, h, color::TEXT_1);
    draw_toggle(dc, r, theme, x + w - 49.0, y + (h - 20.0) * 0.5, on);
}

#[allow(clippy::too_many_arguments)]
fn draw_action_row(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rad: f32,
    label: &str,
    btn: &str,
) {
    fill_rrect(dc, &r.brush, x, y, w, h, rad, color::ROW_BG);
    draw_text_vcenter(dc, text, &r.brush, label, Style::BodyMed, x + 13.0, y, w - 76.0, h, color::TEXT_1);
    let bh = 24.0;
    let bw = 48.0;
    let bx = x + w - bw - 10.0;
    let by = y + (h - bh) * 0.5;
    fill_rrect(dc, &r.brush, bx, by, bw, bh, bh * 0.5, color::SURFACE_2);
    stroke_rrect(dc, &r.brush, bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, (bh - 1.0) * 0.5, color::HAIRLINE, 1.0);
    draw_text_center(dc, text, &r.brush, btn, Style::Caption, bx, by, bw, bh, color::TEXT_1);
}

#[allow(clippy::too_many_arguments)]
fn draw_note_row(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rad: f32,
    label: &str,
    note: &str,
) {
    fill_rrect(dc, &r.brush, x, y, w, h, rad, color::ROW_BG);
    draw_text_vcenter(dc, text, &r.brush, label, Style::BodyMed, x + 13.0, y, w * 0.45, h, color::TEXT_1);
    draw_text_right_vcenter(dc, text, &r.brush, note, Style::Mono, x + w * 0.42, y, w * 0.58 - 13.0, h, color::TEXT_3);
}

pub fn hit_test(x: f32, y: f32, bulk: bool, sub_tab: usize) -> Option<SettingsCmd> {
    let (ew, _) = expanded_size(bulk);
    let (pad_x, pad_t, _) = expanded_padding(bulk);
    let vx = pad_x;
    let vy = pad_t + nav_height(bulk);
    let vw = ew - pad_x * 2.0;

    if hit(x, y, vx - 2.0, vy - 2.0, 32.0, 32.0) {
        return Some(SettingsCmd::Back);
    }
    let (sbx, sby) = sub_nav_origin(bulk);
    if let Some(i) = hit_seg_nav(x, y, sbx, sby, SUB_H, SUB_PAD, &SUB_WIDTHS) {
        return Some(SettingsCmd::SelectTab(i));
    }

    let gy = vy + 38.0;
    let row_h = if bulk { 48.0 } else { 40.0 };
    let gap = if bulk { 8.0 } else { 7.0 };
    let cw = (vw - gap) * 0.5;

    if x < vx || x > vx + vw || y < gy {
        return None;
    }

    match sub_tab {
        0 => {
            let acw = accent_card_w(bulk);
            if hit(x, y, vx, gy, acw, row_h) {
                let (ax, ay) = accent_seg_origin(bulk);
                if let Some(i) = hit_seg_nav(x, y, ax, ay, ACCENT_H, ACCENT_PAD, &ACCENT_WIDTHS) {
                    return Some(SettingsCmd::SetAccent(match i {
                        0 => AccentMode::Off,
                        1 => AccentMode::Gold,
                        _ => AccentMode::Liquid,
                    }));
                }
                return None;
            }
            let tx = vx + acw + gap;
            let tw = (vw - acw - gap).max(120.0);
            if hit(x, y, tx, gy, tw, row_h) {
                return Some(SettingsCmd::ToggleIdleClock);
            }
            let cmds = [
                SettingsCmd::ToggleGlass,
                SettingsCmd::ToggleAlbumTint,
                SettingsCmd::ToggleEyes,
                SettingsCmd::ToggleBulk,
            ];
            for (i, cmd) in cmds.into_iter().enumerate() {
                let cx = vx + (i % 2) as f32 * (cw + gap);
                let cy = gy + (1 + i / 2) as f32 * (row_h + gap);
                if hit(x, y, cx, cy, cw, row_h) {
                    return Some(cmd);
                }
            }
            None
        }
        1 => {
            let cmds = [
                SettingsCmd::ToggleHookVolume,
                SettingsCmd::ToggleHookBrightness,
                SettingsCmd::ToggleHookKbLight,
                SettingsCmd::ToggleHookLockKeys,
                SettingsCmd::ToggleHookNotifications,
                SettingsCmd::ToggleHideOsd,
            ];
            for (i, cmd) in cmds.into_iter().enumerate() {
                let cx = vx + (i % 2) as f32 * (cw + gap);
                let cy = gy + (i / 2) as f32 * (row_h + gap);
                if hit(x, y, cx, cy, cw, row_h) {
                    return Some(cmd);
                }
            }
            None
        }
        2 => {
            let cmds = [
                SettingsCmd::ToggleHoverOpen,
                SettingsCmd::ToggleAutoHide,
                SettingsCmd::ToggleHideFullscreen,
                SettingsCmd::ToggleReduceMotion,
            ];
            for (i, cmd) in cmds.into_iter().enumerate() {
                let cx = vx + (i % 2) as f32 * (cw + gap);
                let cy = gy + (i / 2) as f32 * (row_h + gap);
                if hit(x, y, cx, cy, cw, row_h) {
                    return Some(cmd);
                }
            }
            None
        }
        _ => {
            if hit(x, y, vx, gy, cw, row_h) {
                return Some(SettingsCmd::ToggleLyrics);
            }
            if hit(x, y, vx + cw + gap, gy, cw, row_h) {
                return Some(SettingsCmd::ReloadCalendar);
            }
            if hit(x, y, vx + cw + gap, gy + row_h + gap, cw, row_h) {
                return Some(SettingsCmd::OpenConfig);
            }
            None
        }
    }
}
