//! Headerless 2-zone blended Drop Tray (Tempstore).
//! Left drop pocket + right tactile item stack with TTL progress bars.

use crate::features::tempstore::{Payload, Store};
use crate::render::icons::Icon;
use crate::render::text::{Style, Text};
use crate::render::{color, Renderer};
use crate::ui::{
    draw_icon, draw_text, draw_text_center, expanded_padding, expanded_size, fill_rrect,
    fill_rrect_accent, hit, nav_height, stroke_rrect, Theme,
};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayDragTarget {
    Item(u64),
    All,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TrayUiState {
    pub drag_over: bool,
    pub dragging: Option<TrayDragTarget>,
    pub copied_id: Option<u64>,
}

pub enum TrayCmd {
    HoldClipboard,
    ClearAll,
    CopyItem(u64),
    TogglePin(u64),
    RemoveItem(u64),
}

pub fn draw(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    store: &Store,
    now_ms: u64,
    ui: TrayUiState,
) {
    let TrayUiState { drag_over, dragging, copied_id } = ui;
    let (ew, eh) = expanded_size(theme.bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(theme.bulk);
    let nh = nav_height(theme.bulk);
    let vx = pad_x;
    let vy = pad_t + nh;
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;

    let pocket_w = if theme.bulk { 146.0 } else { 112.0 };
    let pocket_active = drag_over || dragging == Some(TrayDragTarget::All);
    fill_rrect(
        dc,
        &r.brush,
        vx,
        vy,
        pocket_w,
        vh,
        18.0,
        if pocket_active { theme.active_pill_fill() } else { color::SURFACE_1 },
    );
    if pocket_active {
        stroke_rrect(dc, &r.brush, vx, vy, pocket_w, vh, 18.0, theme.accent_color(), 1.2);
    }

    draw_icon(
        dc,
        r,
        Icon::Tray,
        vx + pocket_w * 0.5,
        vy + vh * 0.30,
        22.0,
        if pocket_active { theme.accent_color() } else { color::TEXT_2 },
    );
    draw_text_center(
        dc,
        text,
        &r.brush,
        if drag_over {
            "Release"
        } else if store.is_empty() {
            "Drop files"
        } else {
            "Drag all"
        },
        Style::BodyMed,
        vx,
        vy + vh * 0.46,
        pocket_w,
        18.0,
        color::TEXT_1,
    );
    let count_lbl = if copied_id == Some(0) {
        "Copied all".to_string()
    } else {
        format!("{} held", store.len())
    };
    draw_text_center(
        dc,
        text,
        &r.brush,
        &count_lbl,
        Style::Caption,
        vx,
        vy + vh * 0.59,
        pocket_w,
        16.0,
        if copied_id == Some(0) { theme.accent_color() } else { color::TEXT_3 },
    );

    // Bottom icon actions inside pocket: Hold clipboard & Clear
    let by = vy + vh - 34.0;
    let cx = vx + pocket_w * 0.5;
    fill_rrect(dc, &r.brush, cx - 32.0, by, 28.0, 28.0, 14.0, color::SURFACE_2);
    draw_icon(dc, r, Icon::Clipboard, cx - 18.0, by + 14.0, 14.0, color::TEXT_1);
    fill_rrect(dc, &r.brush, cx + 4.0, by, 28.0, 28.0, 14.0, color::SURFACE_2);
    draw_icon(dc, r, Icon::Trash, cx + 18.0, by + 14.0, 14.0, color::TEXT_2);

    // Right tactile item stack
    let lx = vx + pocket_w + 14.0;
    let lw = vw - pocket_w - 14.0;
    let items = store.items();
    if items.is_empty() {
        draw_text_center(dc, text, &r.brush, "Drag files, images, or text here", Style::Body, lx, vy, lw, vh, color::TEXT_3);
        return;
    }

    let (rh, gap) = row_metrics(theme.bulk);
    for (i, item) in items.iter().rev().take(3).enumerate() {
        let ry = vy + i as f32 * (rh + gap);
        let row_drag = dragging == Some(TrayDragTarget::Item(item.id));
        fill_rrect(
            dc,
            &r.brush,
            lx,
            ry,
            lw,
            rh,
            15.0,
            if row_drag { theme.active_pill_fill() } else { color::SURFACE_1 },
        );
        if row_drag {
            stroke_rrect(dc, &r.brush, lx, ry, lw, rh, 15.0, theme.accent_color(), 1.1);
        }

        fill_rrect(dc, &r.brush, lx + 10.0, ry + (rh - 30.0) * 0.5, 30.0, 30.0, 10.0, color::SURFACE_2);
        let is_copied = copied_id == Some(item.id);
        let (icon, meta) = match &item.payload {
            Payload::Image { png } => (
                Icon::Eye,
                if is_copied {
                    "Copied · Ctrl+V".into()
                } else {
                    format!("Image · {} KB · drag", (png.len() / 1024).max(1))
                },
            ),
            Payload::Text(s) => (
                Icon::Lyrics,
                if is_copied {
                    "Copied · Ctrl+V".into()
                } else {
                    format!("Text · {} chars", s.chars().count())
                },
            ),
            Payload::File { dir, .. } => (
                Icon::Tray,
                if item.missing {
                    "Missing".into()
                } else if is_copied {
                    "Copied · Ctrl+V".into()
                } else if item.pinned {
                    if *dir { "Folder · pinned".into() } else { "File · pinned".into() }
                } else if *dir {
                    "Folder · drag out".into()
                } else {
                    "File · drag out".into()
                },
            ),
            Payload::Owned { .. } => (
                Icon::Tray,
                if item.missing {
                    "Missing".into()
                } else if is_copied {
                    "Copied · Ctrl+V".into()
                } else if item.pinned {
                    "Virtual · pinned".into()
                } else {
                    "File · drag out".into()
                },
            ),
        };
        draw_icon(
            dc,
            r,
            icon,
            lx + 25.0,
            ry + rh * 0.5,
            14.5,
            if item.pinned || row_drag { theme.accent_color() } else { color::TEXT_2 },
        );

        draw_text(
            dc,
            text,
            &r.brush,
            &item.name,
            Style::BodyMed,
            lx + 48.0,
            ry + (rh * 0.5 - 16.0).max(6.0),
            lw - 108.0,
            if item.missing { color::TEXT_3 } else { color::TEXT_1 },
        );
        draw_text(
            dc,
            text,
            &r.brush,
            &meta,
            Style::Mono,
            lx + 48.0,
            ry + (rh * 0.5 + 1.0),
            lw - 108.0,
            if is_copied { theme.accent_color() } else { color::TEXT_3 },
        );

        draw_icon(dc, r, Icon::Pin, lx + lw - 42.0, ry + rh * 0.5, 14.0, if item.pinned { theme.accent_color() } else { color::TEXT_3 });
        draw_icon(dc, r, Icon::Close, lx + lw - 18.0, ry + rh * 0.5, 13.0, color::TEXT_3);

        if let Some(frac) = store.remaining(item, now_ms) {
            let bw = (lw - 24.0) * frac.clamp(0.0, 1.0);
            if bw > 2.0 {
                let _ = fill_rrect_accent(dc, theme, lx + 12.0, ry + rh - 3.0, bw, 2.0, 1.0);
            }
        }
    }
}

fn row_metrics(bulk: bool) -> (f32, f32) {
    if bulk { (56.0, 8.0) } else { (48.0, 6.0) }
}

/// Hit-test for drag-out initiation on `WM_LBUTTONDOWN` (excludes Pin/Close/Hold/Clear buttons).
pub fn hit_drag(x: f32, y: f32, bulk: bool, store: &Store) -> Option<TrayDragTarget> {
    if store.is_empty() {
        return None;
    }
    let (ew, eh) = expanded_size(bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(bulk);
    let nh = nav_height(bulk);
    let vx = pad_x;
    let vy = pad_t + nh;
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;
    let pocket_w = if bulk { 146.0 } else { 112.0 };
    let by = vy + vh - 34.0;
    // Left pocket above Hold/Clear buttons drags all held items together.
    if hit(x, y, vx, vy, pocket_w, (by - vy - 4.0).max(0.0)) {
        return Some(TrayDragTarget::All);
    }

    let lx = vx + pocket_w + 14.0;
    let lw = vw - pocket_w - 14.0;
    let (rh, gap) = row_metrics(bulk);
    for (i, item) in store.items().iter().rev().take(3).enumerate() {
        let ry = vy + i as f32 * (rh + gap);
        if hit(x, y, lx, ry, lw - 54.0, rh) && !item.missing {
            return Some(TrayDragTarget::Item(item.id));
        }
    }
    None
}

pub fn hit_test(x: f32, y: f32, bulk: bool, store: &Store) -> Option<TrayCmd> {
    let (ew, eh) = expanded_size(bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(bulk);
    let nh = nav_height(bulk);
    let vx = pad_x;
    let vy = pad_t + nh;
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;
    let pocket_w = if bulk { 146.0 } else { 112.0 };
    let by = vy + vh - 34.0;
    let cx = vx + pocket_w * 0.5;
    if hit(x, y, cx - 34.0, by - 2.0, 32.0, 32.0) {
        return Some(TrayCmd::HoldClipboard);
    }
    if hit(x, y, cx + 2.0, by - 2.0, 32.0, 32.0) {
        return Some(TrayCmd::ClearAll);
    }

    let lx = vx + pocket_w + 14.0;
    let lw = vw - pocket_w - 14.0;
    let (rh, gap) = row_metrics(bulk);
    for (i, item) in store.items().iter().rev().take(3).enumerate() {
        let ry = vy + i as f32 * (rh + gap);
        if hit(x, y, lx, ry, lw, rh) {
            if hit(x, y, lx + lw - 54.0, ry, 24.0, rh) {
                return Some(TrayCmd::TogglePin(item.id));
            }
            if hit(x, y, lx + lw - 28.0, ry, 28.0, rh) {
                return Some(TrayCmd::RemoveItem(item.id));
            }
            return Some(TrayCmd::CopyItem(item.id));
        }
    }
    None
}
