//! Compact emblem-only system pills (`216..256 x 44`) and actionable
//! Notification / Quick Share pills (`428 x 104`).
//!
//! - Volume / Brightness (`Meter`) updates value smoothly with ZERO blur morph.
//! - Lock keys (`Caps Lock` / `Num Lock` / `Win Lock`) split the static label
//!   (`draw_lock_label`) from the emblem + ON/OFF badge (`draw_lock_dynamic`) so
//!   toggling while already visible morph-blurs ONLY the emblem and ON/OFF badge!

use crate::features::media::Art;
use crate::render::icons::Icon;
use crate::render::text::{Style, Text};
use crate::render::{color, Renderer};
use crate::ui::{
    draw_art_rrect, draw_icon, draw_text, draw_text_center, draw_text_vcenter, fill_rrect,
    fill_rrect_accent, fill_rrect_accent_bevel, hit, stroke_rrect, Theme,
};
use std::sync::Arc;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

#[derive(Clone, Debug)]
pub enum PillContent {
    Meter { icon: Icon, value: f32, percent: u8 },
    Lock { label: String, on: bool },
    Status { icon: Icon, label: String },
    Notification { id: String, app: String, title: String, body: String, icon: Option<Arc<Art>> },
    Share {
        title: String,
        detail: String,
        pin: Option<String>,
        progress: Option<f32>,
        primary_label: Option<String>,
        secondary_label: Option<String>,
    },
}

fn meter_family(icon: Icon) -> u8 {
    match icon {
        Icon::Speaker | Icon::Muted => 1,
        Icon::Brightness => 2,
        Icon::Keyboard => 3,
        _ => 4,
    }
}

impl PillContent {
    pub fn size(&self) -> (f32, f32) {
        match self {
            PillContent::Meter { .. } => (256.0, 44.0),
            PillContent::Lock { .. } => (216.0, 44.0),
            PillContent::Status { .. } => (236.0, 44.0),
            PillContent::Notification { .. } | PillContent::Share { .. } => (428.0, 104.0),
        }
    }

    pub fn is_actionable(&self) -> bool {
        matches!(self, PillContent::Notification { .. } | PillContent::Share { primary_label: Some(_), .. })
    }

    /// True when updating an already-visible volume or brightness meter in place (NO blur morph!).
    pub fn same_meter_kind(&self, other: &Self) -> bool {
        match (self, other) {
            (PillContent::Meter { icon: a, .. }, PillContent::Meter { icon: b, .. }) => {
                meter_family(*a) == meter_family(*b)
            }
            _ => false,
        }
    }

    /// True when toggling ON/OFF on the same already-visible lock key pill
    /// (ONLY emblem + ON/OFF badge morph-blur!).
    pub fn same_lock_label(&self, other: &Self) -> bool {
        match (self, other) {
            (PillContent::Lock { label: a, .. }, PillContent::Lock { label: b, .. }) => a == b,
            _ => false,
        }
    }
}

pub enum PillCmd {
    Primary,
    Secondary,
    Dismiss,
}

/// Draws ONLY the static text label of a Lock pill (never blurred when toggling ON/OFF).
pub fn draw_lock_label(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    label: &str,
) {
    let (w, h) = (216.0, 44.0);
    let x0 = -w * 0.5;
    draw_text_vcenter(dc, text, &r.brush, label, Style::BodyMed, x0 + 42.0, 0.0, w - 102.0, h, color::TEXT_1);
}

/// Draws ONLY the left lock emblem + right ON/OFF badge of a Lock pill
/// (this layer alone morph-blurs when toggling while already visible).
pub fn draw_lock_dynamic(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    on: bool,
) {
    let (w, h) = (216.0, 44.0);
    let x0 = -w * 0.5;
    let cy = h * 0.5;
    draw_icon(dc, r, Icon::Lock, x0 + 24.0, cy, 16.0, if on { theme.accent_color() } else { color::TEXT_3 });
    let badge = if on { "ON" } else { "OFF" };
    fill_rrect(
        dc,
        &r.brush,
        w * 0.5 - 50.0,
        cy - 11.0,
        36.0,
        22.0,
        11.0,
        if on { theme.active_pill_fill() } else { color::SURFACE_2 },
    );
    draw_text_center(
        dc,
        text,
        &r.brush,
        badge,
        Style::Mono,
        w * 0.5 - 50.0,
        cy - 11.0,
        36.0,
        22.0,
        if on { theme.active_icon_color() } else { color::TEXT_3 },
    );
}

/// Draws a full pill surface (used for Meter, Status, Notification, Share, and snapshots).
/// For `Meter`, `meter_override` allows rendering a spring-smoothed bar fill.
pub fn draw_with_meter(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    pill: &PillContent,
    meter_override: Option<f32>,
) {
    let (w, h) = pill.size();
    let x0 = -w * 0.5;
    let cy = h * 0.5;

    match pill {
        PillContent::Meter { icon, value, percent } => {
            let v = meter_override.unwrap_or(*value).clamp(0.0, 1.0);
            draw_icon(dc, r, *icon, x0 + 24.0, cy, 18.0, theme.accent_color());
            let bx = x0 + 44.0;
            let bw = w - 98.0;
            fill_rrect(dc, &r.brush, bx, cy - 3.0, bw, 6.0, 3.0, color::SURFACE_2);
            if v > 0.008 {
                let _ = fill_rrect_accent(dc, theme, bx, cy - 3.0, (bw * v).max(6.0).min(bw), 6.0, 3.0);
            }
            let ps = format!("{percent}%");
            draw_text_center(dc, text, &r.brush, &ps, Style::Mono, w * 0.5 - 48.0, 0.0, 40.0, h, color::TEXT_1);
        }
        PillContent::Lock { label, on } => {
            draw_lock_label(dc, r, text, label);
            draw_lock_dynamic(dc, r, text, theme, *on);
        }
        PillContent::Status { icon, label } => {
            draw_icon(dc, r, *icon, x0 + 26.0, cy, 16.0, theme.accent_color());
            draw_text_vcenter(dc, text, &r.brush, label, Style::BodyMed, x0 + 44.0, 0.0, w - 60.0, h, color::TEXT_1);
        }
        PillContent::Notification { app, title, body, icon, .. } => {
            fill_rrect(dc, &r.brush, x0 + 18.0, 18.0, 40.0, 40.0, 12.0, color::SURFACE_2);
            let drew_icon = icon
                .as_ref()
                .is_some_and(|art| draw_art_rrect(dc, art, x0 + 22.0, 22.0, 32.0, 32.0, 8.0));
            if !drew_icon {
                draw_icon(dc, r, Icon::Bell, x0 + 38.0, 38.0, 18.0, theme.accent_color());
            }
            stroke_rrect(dc, &r.brush, x0 + 18.0, 18.0, 40.0, 40.0, 12.0, color::HAIRLINE, 1.0);
            draw_text(dc, text, &r.brush, app, Style::Caption, x0 + 68.0, 16.0, 180.0, color::TEXT_3);
            draw_text(dc, text, &r.brush, title, Style::Row, x0 + 68.0, 31.0, w - 96.0, color::TEXT_1);
            draw_text(dc, text, &r.brush, body, Style::Body, x0 + 68.0, 49.0, w - 96.0, color::TEXT_2);
            let by = 66.0;
            fill_rrect(dc, &r.brush, w * 0.5 - 156.0, by, 72.0, 26.0, 13.0, color::SURFACE_2);
            draw_text_center(dc, text, &r.brush, "Dismiss", Style::Caption, w * 0.5 - 156.0, by, 72.0, 26.0, color::TEXT_2);
            let _ = fill_rrect_accent_bevel(dc, &r.brush, theme, w * 0.5 - 76.0, by, 60.0, 26.0, 13.0);
            draw_text_center(dc, text, &r.brush, "Open", Style::Caption, w * 0.5 - 76.0, by, 60.0, 26.0, theme.accent_ink());
        }
        PillContent::Share { title, detail, pin, progress, primary_label, secondary_label } => {
            fill_rrect(dc, &r.brush, x0 + 18.0, 18.0, 42.0, 42.0, 12.0, color::SURFACE_2);
            draw_icon(dc, r, Icon::Phone, x0 + 39.0, 39.0, 18.0, theme.accent_color());
            draw_text(dc, text, &r.brush, title, Style::Row, x0 + 70.0, 18.0, w - 160.0, color::TEXT_1);
            draw_text(dc, text, &r.brush, detail, Style::Body, x0 + 70.0, 38.0, w - 160.0, color::TEXT_2);
            if let Some(p) = pin {
                fill_rrect(dc, &r.brush, w * 0.5 - 82.0, 18.0, 64.0, 26.0, 8.0, color::SURFACE_2);
                draw_text_center(dc, text, &r.brush, p, Style::MonoMid, w * 0.5 - 82.0, 18.0, 64.0, 26.0, theme.accent_color());
            }
            if let Some(frac) = progress {
                fill_rrect(dc, &r.brush, x0 + 70.0, 58.0, w - 92.0, 5.0, 2.5, color::SURFACE_2);
                let _ = fill_rrect_accent(dc, theme, x0 + 70.0, 58.0, ((w - 92.0) * frac.clamp(0.0, 1.0)).max(6.0), 5.0, 2.5);
            }
            let by = 68.0;
            if let Some(sec) = secondary_label {
                fill_rrect(dc, &r.brush, w * 0.5 - 164.0, by, 72.0, 26.0, 13.0, color::SURFACE_2);
                draw_text_center(dc, text, &r.brush, sec, Style::Caption, w * 0.5 - 164.0, by, 72.0, 26.0, color::TEXT_2);
            }
            if let Some(pri) = primary_label {
                let _ = fill_rrect_accent_bevel(dc, &r.brush, theme, w * 0.5 - 84.0, by, 68.0, 26.0, 13.0);
                draw_text_center(dc, text, &r.brush, pri, Style::Caption, w * 0.5 - 84.0, by, 68.0, 26.0, theme.accent_ink());
            }
        }
    }
}

pub fn draw(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    pill: &PillContent,
) {
    draw_with_meter(dc, r, text, theme, pill, None);
}

pub fn hit_test(x: f32, y: f32, pill: &PillContent) -> Option<PillCmd> {
    let (w, _) = pill.size();
    match pill {
        PillContent::Notification { .. } => {
            if hit(x, y, w * 0.5 - 156.0, 66.0, 72.0, 26.0) { return Some(PillCmd::Dismiss); }
            if hit(x, y, w * 0.5 - 76.0, 66.0, 60.0, 26.0) { return Some(PillCmd::Primary); }
            None
        }
        PillContent::Share { primary_label, secondary_label, .. } => {
            if secondary_label.is_some() && hit(x, y, w * 0.5 - 164.0, 68.0, 72.0, 26.0) {
                return Some(PillCmd::Secondary);
            }
            if primary_label.is_some() && hit(x, y, w * 0.5 - 84.0, 68.0, 68.0, 26.0) {
                return Some(PillCmd::Primary);
            }
            None
        }
        _ => None,
    }
}
