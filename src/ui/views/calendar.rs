//! Real interactive 6x7 monthly Calendar + selected-day agenda with `Join`.

use crate::features::calendar::{month_grid, month_name, CalEvent, Ymd};
use crate::render::icons::Icon;
use crate::render::text::{Style, Text};
use crate::render::{color, Renderer};
use crate::ui::{
    draw_icon, draw_text, draw_text_center, expanded_padding, expanded_size, fill_circle,
    fill_rrect, fill_rrect_accent, hit, nav_height, Theme,
};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

pub enum CalCmd {
    PrevMonth,
    NextMonth,
    SelectDay(Ymd),
    Join(String),
    QuickAdd,
}

const WEEKDAYS: [&str; 7] = ["S", "M", "T", "W", "T", "F", "S"];
const DOT_COLORS: [u32; 4] = [0xF8CE5E, 0x4CC38A, 0x6BA8FF, 0xE57A6A];

#[allow(clippy::too_many_arguments)]
pub fn draw(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    view_year: i32,
    view_month: u32,
    selected: Ymd,
    today: Ymd,
    events: &[CalEvent],
) {
    let (ew, eh) = expanded_size(theme.bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(theme.bulk);
    let nh = nav_height(theme.bulk);
    let vx = pad_x;
    let vy = pad_t + nh;
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;

    let cal_w = if theme.bulk { 276.0 } else { 208.0 };
    let gap = if theme.bulk { 22.0 } else { 14.0 };
    let ag_x = vx + cal_w + gap;
    let ag_w = vw - cal_w - gap;

    // Month header with clean spacing above weekday labels
    let header_y = vy - 1.0;
    let title = format!("{} {}", month_name(view_month), view_year);
    draw_text(dc, text, &r.brush, &title, Style::BodyMed, vx + 4.0, header_y + 2.0, cal_w - 52.0, color::TEXT_1);
    draw_icon(dc, r, Icon::ChevronLeft, vx + cal_w - 32.0, header_y + 10.0, 12.0, color::TEXT_2);
    draw_icon(dc, r, Icon::ChevronRight, vx + cal_w - 10.0, header_y + 10.0, 12.0, color::TEXT_2);

    // Weekday row
    let wd_y = vy + 24.0;
    let cell_w = cal_w / 7.0;
    for (i, wd) in WEEKDAYS.iter().enumerate() {
        draw_text_center(dc, text, &r.brush, wd, Style::Caption, vx + i as f32 * cell_w, wd_y, cell_w, 16.0, color::TEXT_3);
    }

    // 6x7 day grid
    let grid = month_grid(view_year, view_month);
    let grid_y = wd_y + 18.0;
    let cell_h = ((vh - (grid_y - vy)) / 6.0).floor().max(20.0);

    for (idx, cell) in grid.iter().enumerate() {
        let col = (idx % 7) as f32;
        let row = (idx / 7) as f32;
        let cx = vx + col * cell_w;
        let cy = grid_y + row * cell_h;
        let is_sel = cell.date == selected;
        let is_today = cell.date == today;
        let has_ev = events.iter().any(|e| e.date == cell.date);

        if is_sel {
            fill_rrect(dc, &r.brush, cx + 2.0, cy + 1.0, cell_w - 4.0, cell_h - 2.0, 8.0, theme.active_pill_fill());
        } else if is_today {
            fill_rrect(dc, &r.brush, cx + 2.0, cy + 1.0, cell_w - 4.0, cell_h - 2.0, 8.0, color::SURFACE_2);
        }
        let tc = if is_sel {
            theme.active_icon_color()
        } else if cell.in_month {
            color::TEXT_1
        } else {
            color::with_alpha(color::TEXT_3, 0.45)
        };
        let label = cell.date.day.to_string();
        draw_text_center(dc, text, &r.brush, &label, Style::Mono, cx, cy - 1.0, cell_w, cell_h, tc);
        if has_ev {
            fill_circle(dc, &r.brush, cx + cell_w * 0.5, cy + cell_h - 4.0, 1.8, theme.accent_color());
        }
    }

    // Selected-day agenda column
    let ag_title = if selected == today {
        "Today".to_string()
    } else {
        format!("{} {}", month_name(selected.month).get(..3).unwrap_or(""), selected.day)
    };
    draw_text(dc, text, &r.brush, &ag_title, Style::Row, ag_x, header_y + 1.0, ag_w - 58.0, color::TEXT_1);
    fill_rrect(dc, &r.brush, ag_x + ag_w - 54.0, header_y, 54.0, 22.0, 11.0, color::SURFACE_2);
    draw_text_center(dc, text, &r.brush, "+ Add", Style::Caption, ag_x + ag_w - 54.0, header_y, 54.0, 22.0, color::TEXT_1);

    let day_events: Vec<&CalEvent> = events.iter().filter(|e| e.date == selected).collect();
    if day_events.is_empty() {
        draw_text(dc, text, &r.brush, "No events scheduled", Style::Body, ag_x, vy + 36.0, ag_w, color::TEXT_3);
    } else {
        let mut ry = vy + 30.0;
        let max_rows = if theme.bulk { 4 } else { 3 };
        for ev in day_events.iter().take(max_rows) {
            let rh = 38.0;
            fill_rrect(dc, &r.brush, ag_x, ry, ag_w, rh, 12.0, color::SURFACE_1);
            let dot_hex = DOT_COLORS[(ev.color_idx as usize) % DOT_COLORS.len()];
            fill_circle(dc, &r.brush, ag_x + 12.0, ry + rh * 0.5, 3.2, color::rgb(dot_hex, 1.0));
            let text_w = ag_w - if ev.join_url.is_some() { 76.0 } else { 30.0 };
            draw_text(dc, text, &r.brush, &ev.title, Style::BodyMed, ag_x + 22.0, ry + 5.0, text_w, color::TEXT_1);
            draw_text(dc, text, &r.brush, &ev.time_label(), Style::Mono, ag_x + 22.0, ry + 20.0, text_w, color::TEXT_3);
            if ev.join_url.is_some() {
                let bx = ag_x + ag_w - 52.0;
                let _ = fill_rrect_accent(dc, theme, bx, ry + 8.0, 44.0, 22.0, 11.0);
                draw_text_center(dc, text, &r.brush, "Join", Style::Caption, bx, ry + 8.0, 44.0, 22.0, theme.accent_ink());
            }
            ry += rh + 7.0;
        }
    }
}

pub fn hit_test(
    x: f32,
    y: f32,
    bulk: bool,
    view_year: i32,
    view_month: u32,
    selected: Ymd,
    events: &[CalEvent],
) -> Option<CalCmd> {
    let (ew, eh) = expanded_size(bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(bulk);
    let nh = nav_height(bulk);
    let vx = pad_x;
    let vy = pad_t + nh;
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;
    let cal_w = if bulk { 276.0 } else { 208.0 };
    let gap = if bulk { 22.0 } else { 14.0 };
    let ag_x = vx + cal_w + gap;
    let ag_w = vw - cal_w - gap;

    let header_y = vy - 1.0;
    if hit(x, y, vx + cal_w - 44.0, header_y - 2.0, 24.0, 24.0) {
        return Some(CalCmd::PrevMonth);
    }
    if hit(x, y, vx + cal_w - 20.0, header_y - 2.0, 24.0, 24.0) {
        return Some(CalCmd::NextMonth);
    }
    if hit(x, y, ag_x + ag_w - 58.0, header_y - 2.0, 60.0, 26.0) {
        return Some(CalCmd::QuickAdd);
    }

    // Day grid click
    let grid_y = vy + 42.0;
    let cell_w = cal_w / 7.0;
    let cell_h = ((vh - (grid_y - vy)) / 6.0).floor().max(20.0);
    if hit(x, y, vx, grid_y, cal_w, cell_h * 6.0) {
        let col = ((x - vx) / cell_w).floor() as usize;
        let row = ((y - grid_y) / cell_h).floor() as usize;
        let idx = row * 7 + col;
        let grid = month_grid(view_year, view_month);
        if idx < 42 {
            return Some(CalCmd::SelectDay(grid[idx].date));
        }
    }

    // Join buttons
    let day_events: Vec<&CalEvent> = events.iter().filter(|e| e.date == selected).collect();
    let max_rows = if bulk { 4 } else { 3 };
    let mut ry = vy + 30.0;
    for ev in day_events.iter().take(max_rows) {
        if let Some(url) = &ev.join_url {
            if hit(x, y, ag_x + ag_w - 52.0, ry + 8.0, 44.0, 22.0) {
                return Some(CalCmd::Join(url.clone()));
            }
        }
        ry += 45.0;
    }
    None
}
