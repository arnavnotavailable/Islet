//! Clean-slate Music & Synced Lyrics view matching `draft.html`
//! (Bulk OFF 480x256 toggleable lyrics; Bulk ON 680x292 side-by-side).

use crate::features::lyrics::{active_line, LyricsTrack};
use crate::features::media::Snapshot;
use crate::render::icons::Icon;
use crate::render::text::{self, Style, Text};
use crate::render::{color, Renderer};
use crate::ui::{
    draw_icon, draw_icon_accent, draw_text, draw_text_center, expanded_padding, expanded_size,
    fill_rrect, fill_rrect_accent, hit, nav_height, Theme,
};
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

pub enum MusicCmd {
    Prev,
    TogglePlay,
    Next,
    SeekRatio(f32),
    SeekMs(u64),
    ToggleLyrics,
    OpenDevices,
    NextSession,
}

fn fmt_sec(s: f64) -> String {
    let sec = s.max(0.0).floor() as u64;
    format!("{:02}:{:02}", sec / 60, sec % 60)
}

/// Tiny rect (`24x28` logical px) in expanded-view coords for the live audio visualizer.
pub fn visualizer_rect(bulk: bool) -> [f32; 4] {
    let (ew, eh) = expanded_size(bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(bulk);
    let nh = nav_height(bulk);
    let vx = pad_x;
    let vy = pad_t + nh;
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;
    let pw = if bulk { vw * 0.50 } else { vw };
    let art_s = if bulk { 86.0 } else { 72.0 };
    let stack_h = art_s + 14.0 + 20.0 + 14.0 + 44.0;
    let sy = vy + ((vh - stack_h) * 0.5).max(0.0);
    let bx0 = vx + pw - 20.0;
    let bcy = sy + art_s * 0.5;
    [bx0 - 2.0, bcy - 14.0, 24.0, 28.0]
}

/// Draws ONLY the 4 audio-reactive bars in expanded Music view.
pub fn draw_visualizer(dc: &ID2D1DeviceContext, theme: &Theme, bulk: bool, bars: [f32; 4]) {
    let r = visualizer_rect(bulk);
    let bx0 = r[0] + 2.0;
    let bcy = r[1] + r[3] * 0.5;
    for (i, &lvl) in bars.iter().enumerate() {
        let bh = (4.0 + lvl.clamp(0.0, 1.0) * 19.0).clamp(3.5, 23.0);
        let _ = fill_rrect_accent(dc, theme, bx0 + i as f32 * 5.0, bcy - bh * 0.5, 3.0, bh, 1.5);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    media: &Snapshot,
    lyrics: &LyricsTrack,
    pos_sec: f64,
    show_lyrics_compact: bool,
    inline_viz: Option<[f32; 4]>,
) {
    let (ew, eh) = expanded_size(theme.bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(theme.bulk);
    let nh = nav_height(theme.bulk);
    let vx = pad_x;
    let vy = pad_t + nh;
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;

    if theme.bulk {
        let lw = vw * 0.50;
        let rx = vx + lw + 20.0;
        let rw = vw - lw - 20.0;
        draw_player(dc, r, text, theme, media, pos_sec, inline_viz, vx, vy, lw, vh, true);
        draw_lyrics_panel(dc, r, text, theme, lyrics, pos_sec, rx, vy, rw, vh);
    } else if show_lyrics_compact {
        draw_lyrics_panel(dc, r, text, theme, lyrics, pos_sec, vx, vy, vw, vh - 36.0);
        // Subtle compact return-to-player button at bottom-right
        fill_rrect(dc, &r.brush, vx + vw - 96.0, vy + vh - 28.0, 96.0, 26.0, 13.0, color::SURFACE_2);
        draw_text_center(dc, text, &r.brush, "Player", Style::Caption, vx + vw - 96.0, vy + vh - 28.0, 96.0, 26.0, color::TEXT_1);
    } else {
        draw_player(dc, r, text, theme, media, pos_sec, inline_viz, vx, vy, vw, vh, false);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_player(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    media: &Snapshot,
    pos_sec: f64,
    inline_viz: Option<[f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    bulk: bool,
) {
    let art_s = if bulk { 86.0 } else { 72.0 };
    let stack_h = art_s + 14.0 + 20.0 + 14.0 + 44.0;
    let sy = y + ((h - stack_h) * 0.5).max(0.0);

    // Art slot is filled by the travelling Hero visual; draw faint placeholder only if no media
    if !media.active {
        fill_rrect(dc, &r.brush, x, sy, art_s, art_s, if bulk { 20.0 } else { 18.0 }, color::SURFACE_2);
        draw_icon(dc, r, Icon::Music, x + art_s * 0.5, sy + art_s * 0.5, 22.0, color::TEXT_3);
    }

    let mx = x + art_s + 14.0;
    let mw = (w - art_s - 14.0 - 24.0).max(40.0);
    let title = if media.active && !media.title.is_empty() { media.title.as_str() } else { "Nothing playing" };
    let artist = if media.active && !media.artist.is_empty() { media.artist.as_str() } else { "Start Spotify or any media app" };
    draw_text(
        dc,
        text,
        &r.brush,
        title,
        if bulk { Style::TitleBulk } else { Style::Title },
        mx,
        sy + (art_s - 40.0) * 0.5,
        mw,
        color::TEXT_1,
    );
    draw_text(
        dc,
        text,
        &r.brush,
        artist,
        Style::Body,
        mx,
        sy + (art_s - 40.0) * 0.5 + 22.0,
        mw,
        color::TEXT_2,
    );

    // Multi-session badge if > 1 player
    if media.session_count > 1 {
        let label = format!("{}/{}", media.session_index + 1, media.session_count);
        fill_rrect(dc, &r.brush, mx, sy + art_s - 20.0, 38.0, 18.0, 9.0, color::SURFACE_2);
        draw_text_center(dc, text, &r.brush, &label, Style::Mono, mx, sy + art_s - 20.0, 38.0, 18.0, color::TEXT_2);
    }

    // Audio-reactive visualizer bars (drawn on dedicated tiny layer live, or inline for snapshots)
    if let Some(bars) = inline_viz {
        draw_visualizer(dc, theme, bulk, bars);
    }

    // Seek bar
    let seek_y = sy + art_s + 14.0;
    let t_cur = fmt_sec(pos_sec);
    let t_tot = if media.duration > 0.0 { fmt_sec(media.duration) } else { "00:00".into() };
    draw_text(dc, text, &r.brush, &t_cur, Style::Mono, x, seek_y + 2.0, 40.0, color::TEXT_3);
    draw_text_center(dc, text, &r.brush, &t_tot, Style::Mono, x + w - 38.0, seek_y, 38.0, 20.0, color::TEXT_3);
    let bar_x = x + 44.0;
    let bar_w = (w - 88.0).max(30.0);
    let bar_y = seek_y + 7.5;
    fill_rrect(dc, &r.brush, bar_x, bar_y, bar_w, 5.0, 2.5, color::SURFACE_2);
    let frac = if media.duration > 0.0 { (pos_sec / media.duration).clamp(0.0, 1.0) as f32 } else { 0.0 };
    if frac > 0.01 {
        let _ = fill_rrect_accent(dc, theme, bar_x, bar_y, (bar_w * frac).max(6.0), 5.0, 2.5);
    }

    // iOS/macOS 5-slot transport row (Output, Prev, bare liquid-gold Play/Pause glyph, Next, Lyrics)
    let tr_y = seek_y + 20.0 + 14.0;
    let cy = tr_y + 22.0;
    let cx = x + w * 0.5;
    draw_icon(dc, r, Icon::Speaker, x + 16.0, cy, 16.0, color::TEXT_3);
    draw_icon(dc, r, Icon::Prev, cx - 54.0, cy, 18.0, color::TEXT_1);
    draw_icon_accent(
        dc,
        r,
        theme,
        if media.playing { Icon::Pause } else { Icon::Play },
        cx + if media.playing { 0.0 } else { 1.5 },
        cy,
        24.0,
    );
    draw_icon(dc, r, Icon::Next, cx + 54.0, cy, 18.0, color::TEXT_1);
    draw_icon(dc, r, Icon::Lyrics, x + w - 16.0, cy, 16.0, color::TEXT_3);
}

#[allow(clippy::too_many_arguments)]
fn draw_lyrics_panel(
    dc: &ID2D1DeviceContext,
    r: &Renderer,
    text: &mut Text,
    theme: &Theme,
    lyrics: &LyricsTrack,
    pos_sec: f64,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) {
    if lyrics.lines.is_empty() {
        draw_text_center(dc, text, &r.brush, "No lyrics found", Style::Body, x, y, w, h, color::TEXT_3);
        return;
    }
    let pos_ms = (pos_sec * 1000.0).max(0.0) as u64;
    let (active_idx, prog) = active_line(&lyrics.lines, pos_ms);
    let row_h = 30.0;
    let cy = y + h * 0.5;

    for offset in -2..=2 {
        let idx_i = active_idx as i32 + offset;
        if idx_i < 0 || idx_i >= lyrics.lines.len() as i32 {
            continue;
        }
        let line = &lyrics.lines[idx_i as usize].text;
        let ly = cy + (offset as f32) * row_h - row_h * 0.5;
        if ly < y - 6.0 || ly + row_h > y + h + 6.0 {
            continue;
        }
        if offset == 0 {
            // Base dimmed line + smooth karaoke progress fill clipped to `prog`
            draw_text(dc, text, &r.brush, line, Style::Label, x, ly + 6.0, w, color::with_alpha(color::TEXT_1, 0.36));
            if let Ok(layout) = text.layout_trimmed(line, Style::Label, w) {
                let lw = text::width(&layout);
                let fill_w = (lw * prog).clamp(0.0, w);
                if fill_w > 1.0 {
                    let clip = windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                        left: x,
                        top: ly,
                        right: x + fill_w,
                        bottom: ly + row_h,
                    };
                    unsafe {
                        dc.PushAxisAlignedClip(&clip, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
                        if let Ok(b) = crate::render::accent_brush(dc, theme.accent, x, ly, x + lw.max(1.0), ly, theme.gold_phase) {
                            dc.DrawTextLayout(
                                windows_numerics::Vector2 { X: x, Y: ly + 6.0 },
                                &layout,
                                &b,
                                windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            );
                        }
                        dc.PopAxisAlignedClip();
                    }
                }
            }
        } else {
            let alpha = if offset.abs() == 1 { 0.44 } else { 0.20 };
            draw_text(dc, text, &r.brush, line, Style::BodyMed, x, ly + 7.0, w, color::with_alpha(color::TEXT_2, alpha));
        }
    }
}

pub fn hit_test(
    x: f32,
    y: f32,
    bulk: bool,
    show_lyrics_compact: bool,
    lyrics: &LyricsTrack,
    pos_sec: f64,
    media: &Snapshot,
) -> Option<MusicCmd> {
    let (ew, eh) = expanded_size(bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(bulk);
    let nh = nav_height(bulk);
    let vx = pad_x;
    let vy = pad_t + nh;
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;

    if !bulk && show_lyrics_compact {
        if hit(x, y, vx + vw - 96.0, vy + vh - 28.0, 96.0, 26.0) {
            return Some(MusicCmd::ToggleLyrics);
        }
        return hit_lyrics(x, y, vx, vy, vw, vh - 36.0, lyrics, pos_sec);
    }

    let pw = if bulk { vw * 0.50 } else { vw };
    if bulk && x > vx + pw + 10.0 {
        let rx = vx + pw + 20.0;
        let rw = vw - pw - 20.0;
        return hit_lyrics(x, y, rx, vy, rw, vh, lyrics, pos_sec);
    }

    let art_s = if bulk { 86.0 } else { 72.0 };
    let stack_h = art_s + 14.0 + 20.0 + 14.0 + 44.0;
    let sy = vy + ((vh - stack_h) * 0.5).max(0.0);

    // Multi-session badge
    if media.session_count > 1 && hit(x, y, vx + art_s + 14.0, sy + art_s - 22.0, 42.0, 22.0) {
        return Some(MusicCmd::NextSession);
    }

    // Seek bar
    let seek_y = sy + art_s + 14.0;
    let bar_x = vx + 44.0;
    let bar_w = (pw - 88.0).max(30.0);
    if hit(x, y, bar_x - 4.0, seek_y - 4.0, bar_w + 8.0, 28.0) {
        return Some(MusicCmd::SeekRatio(((x - bar_x) / bar_w).clamp(0.0, 1.0)));
    }

    // Transport buttons
    let tr_y = seek_y + 20.0 + 14.0;
    let cy = tr_y + 22.0;
    let cx = vx + pw * 0.5;
    if hit(x, y, vx, cy - 20.0, 34.0, 40.0) {
        return Some(MusicCmd::OpenDevices);
    }
    if hit(x, y, cx - 76.0, cy - 22.0, 44.0, 44.0) {
        return Some(MusicCmd::Prev);
    }
    if hit(x, y, cx - 24.0, cy - 24.0, 48.0, 48.0) {
        return Some(MusicCmd::TogglePlay);
    }
    if hit(x, y, cx + 32.0, cy - 22.0, 44.0, 44.0) {
        return Some(MusicCmd::Next);
    }
    if hit(x, y, vx + pw - 34.0, cy - 20.0, 34.0, 40.0) {
        return Some(MusicCmd::ToggleLyrics);
    }
    None
}

pub fn hit_seek(x: f32, y: f32, bulk: bool, show_lyrics_compact: bool) -> Option<f32> {
    if !bulk && show_lyrics_compact {
        return None;
    }
    let (ew, eh) = expanded_size(bulk);
    let (pad_x, pad_t, pad_b) = expanded_padding(bulk);
    let nh = nav_height(bulk);
    let vx = pad_x;
    let vy = pad_t + nh;
    let vw = ew - pad_x * 2.0;
    let vh = eh - vy - pad_b;
    let pw = if bulk { vw * 0.50 } else { vw };
    let art_s = if bulk { 86.0 } else { 72.0 };
    let stack_h = art_s + 14.0 + 20.0 + 14.0 + 44.0;
    let sy = vy + ((vh - stack_h) * 0.5).max(0.0);
    let seek_y = sy + art_s + 14.0;
    let bar_x = vx + 44.0;
    let bar_w = (pw - 88.0).max(30.0);
    hit(x, y, bar_x - 4.0, seek_y - 4.0, bar_w + 8.0, 28.0)
        .then(|| ((x - bar_x) / bar_w).clamp(0.0, 1.0))
}

pub fn seek_ratio(x: f32, bulk: bool) -> f32 {
    let (ew, _) = expanded_size(bulk);
    let (pad_x, _, _) = expanded_padding(bulk);
    let vw = ew - pad_x * 2.0;
    let pw = if bulk { vw * 0.50 } else { vw };
    let bar_x = pad_x + 44.0;
    let bar_w = (pw - 88.0).max(30.0);
    ((x - bar_x) / bar_w).clamp(0.0, 1.0)
}

#[allow(clippy::too_many_arguments)]
fn hit_lyrics(x: f32, y: f32, rx: f32, ry: f32, rw: f32, rh: f32, lyrics: &LyricsTrack, pos_sec: f64) -> Option<MusicCmd> {
    if !hit(x, y, rx, ry, rw, rh) || lyrics.lines.is_empty() {
        return None;
    }
    let pos_ms = (pos_sec * 1000.0).max(0.0) as u64;
    let (active_idx, _) = active_line(&lyrics.lines, pos_ms);
    let cy = ry + rh * 0.5;
    let offset = ((y - cy) / 30.0).round() as i32;
    let target = active_idx as i32 + offset;
    if target >= 0 && (target as usize) < lyrics.lines.len() {
        return Some(MusicCmd::SeekMs(lyrics.lines[target as usize].time_ms));
    }
    None
}
