//! `islet.exe --snapshot <dir>`: renders every page / capsule / pill offscreen
//! with the real draw code into PNGs so layout can be checked against
//! `port/draft.html` without a live desktop. Mock data only.

use crate::core::config::{AccentMode, Config, RenderBackend};
use crate::features::ai_limits::ProviderQuota;
use crate::features::calendar::{CalEvent, Ymd};
use crate::features::connectors::{Handoff, WidgetAction, WidgetSpec};
use crate::features::lyrics::{LyricLine, LyricsTrack};
use crate::features::media::{Art, Snapshot as MediaSnap};
use crate::features::notifications::NotifStatus;
use crate::features::tempstore::{Payload, Store};
use crate::render::hero::expanded_art_anchor;
use crate::render::icons::Icon;
use crate::render::text::Text;
use crate::render::{color, matrix, shape, Renderer};
use crate::ui::views::{ai, calendar, capsule, connector, controls, music, pill, privacy, settings, tray};
use crate::ui::{draw_art_rrect, expanded_size, navbar, stroke_rrect, NavTab, Theme};
use crate::window::{CANVAS_H, CANVAS_W};
use std::path::Path;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
};
use windows_numerics::Vector2;

const SCALE: f32 = 1.5;

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &d in data {
        a = (a + d as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&body).to_be_bytes());
}

/// Minimal PNG encoder (stored deflate) for BGRA input.
pub fn write_png(path: &Path, w: u32, h: u32, bgra: &[u8]) {
    let mut raw = Vec::with_capacity((w * h * 3 + h) as usize);
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            raw.extend_from_slice(&[bgra[i + 2], bgra[i + 1], bgra[i]]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let mut pos = 0;
    while pos < raw.len() {
        let n = (raw.len() - pos).min(65535);
        let last = pos + n == raw.len();
        z.push(last as u8);
        z.extend_from_slice(&(n as u16).to_le_bytes());
        z.extend_from_slice(&(!(n as u16)).to_le_bytes());
        z.extend_from_slice(&raw[pos..pos + n]);
        pos += n;
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &z);
    chunk(&mut png, b"IEND", &[]);
    let _ = std::fs::write(path, png);
}

/// Synthesizes warm amber-dusk cover artwork for the mock `"Amber Drift"` track.
fn mock_cover_art() -> Art {
    const S: u32 = 128;
    let mut px = vec![0u8; (S * S * 4) as usize];
    for y in 0..S {
        let fy = y as f32 / (S - 1) as f32;
        for x in 0..S {
            let fx = x as f32 / (S - 1) as f32;
            // Deep twilight sky transitioning into warm amber horizon & dark reflective sea.
            let (mut r, mut g, mut b) = if fy < 0.62 {
                let t = fy / 0.62;
                let t2 = t * t;
                (
                    18.0 + 190.0 * t2,
                    22.0 + 104.0 * t2,
                    42.0 + 36.0 * t - 26.0 * t2,
                )
            } else {
                let t = (fy - 0.62) / 0.38;
                (
                    138.0 * (1.0 - t * 0.78) + 14.0,
                    72.0 * (1.0 - t * 0.80) + 14.0,
                    38.0 * (1.0 - t * 0.50) + 22.0,
                )
            };
            // Warm glowing amber sun disc sitting just above the horizon.
            let dx = fx - 0.56;
            let dy = fy - 0.50;
            let dist = (dx * dx + dy * dy).sqrt();
            let halo = (-dist * 4.2).exp();
            r += 96.0 * halo;
            g += 62.0 * halo;
            b += 18.0 * halo;
            if dist < 0.175 {
                let core = (1.0 - dist / 0.175).powf(0.45);
                r = r * (1.0 - core) + 252.0 * core;
                g = g * (1.0 - core) + 210.0 * core;
                b = b * (1.0 - core) + 112.0 * core;
            }
            // Soft shimmer reflection across lower water band.
            if fy > 0.62 {
                let refl = (-(fx - 0.56).abs() * 5.5).exp() * (1.0 - (fy - 0.62) / 0.38);
                let ripple = 0.65 + 0.35 * (fy * 95.0).sin();
                r += 72.0 * refl * ripple;
                g += 46.0 * refl * ripple;
                b += 16.0 * refl * ripple;
            }
            let i = ((y * S + x) * 4) as usize;
            px[i] = b.clamp(0.0, 255.0) as u8;
            px[i + 1] = g.clamp(0.0, 255.0) as u8;
            px[i + 2] = r.clamp(0.0, 255.0) as u8;
            px[i + 3] = 255;
        }
    }
    Art { w: S, h: S, px }
}

/// Paints a subtle atmospheric slate-dusk desktop backdrop so the obsidian notch ears stand out cleanly.
fn draw_wallpaper(dc: &ID2D1DeviceContext, w: f32, h: f32) {
    use windows::Win32::Graphics::Direct2D::{
        D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        D2D1_COLOR_SPACE_SRGB, D2D1_EXTEND_MODE_CLAMP,
    };
    unsafe {
        let stops = [
            D2D1_GRADIENT_STOP { position: 0.0, color: color::rgb(0x47515e, 1.0) },
            D2D1_GRADIENT_STOP { position: 0.55, color: color::rgb(0x3a424e, 1.0) },
            D2D1_GRADIENT_STOP { position: 1.0, color: color::rgb(0x2c323c, 1.0) },
        ];
        if let Ok(col) = dc.CreateGradientStopCollection(
            &stops,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        ) {
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2 { X: 0.0, Y: 0.0 },
                endPoint: Vector2 { X: w * 0.25, Y: h },
            };
            if let Ok(b) = dc.CreateLinearGradientBrush(&props, None, &col) {
                dc.FillRectangle(&D2D_RECT_F { left: 0.0, top: 0.0, right: w, bottom: h }, &b);
            }
        }
        // Subtle warm twilight wash on lower-left + cool blue-slate mist on upper-right.
        let warm = [
            D2D1_GRADIENT_STOP { position: 0.0, color: color::rgb(0xa37856, 0.24) },
            D2D1_GRADIENT_STOP { position: 1.0, color: color::rgb(0xa37856, 0.0) },
        ];
        if let Ok(col) = dc.CreateGradientStopCollection(
            &warm,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        ) {
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: Vector2 { X: w * 0.16, Y: h * 0.92 },
                gradientOriginOffset: Vector2 { X: 0.0, Y: 0.0 },
                radiusX: w * 0.42,
                radiusY: h * 0.78,
            };
            if let Ok(b) = dc.CreateRadialGradientBrush(&props, None, &col) {
                dc.FillRectangle(&D2D_RECT_F { left: 0.0, top: 0.0, right: w, bottom: h }, &b);
            }
        }
        let cool = [
            D2D1_GRADIENT_STOP { position: 0.0, color: color::rgb(0x7c97b8, 0.20) },
            D2D1_GRADIENT_STOP { position: 1.0, color: color::rgb(0x7c97b8, 0.0) },
        ];
        if let Ok(col) = dc.CreateGradientStopCollection(
            &cool,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        ) {
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: Vector2 { X: w * 0.84, Y: h * 0.20 },
                gradientOriginOffset: Vector2 { X: 0.0, Y: 0.0 },
                radiusX: w * 0.36,
                radiusY: h * 0.70,
            };
            if let Ok(b) = dc.CreateRadialGradientBrush(&props, None, &col) {
                dc.FillRectangle(&D2D_RECT_F { left: 0.0, top: 0.0, right: w, bottom: h }, &b);
            }
        }
    }
}

fn mock_media() -> MediaSnap {
    MediaSnap {
        active: true,
        title: "Amber Drift".into(),
        artist: "Low Tide Club".into(),
        playing: true,
        position: 74.0,
        duration: 214.0,
        rate: 1.0,
        stamp: 0,
        can_prev: true,
        can_next: true,
        can_toggle: true,
        can_seek: true,
        session_index: 0,
        session_count: 1,
        art: None,
    }
}

fn mock_lyrics() -> LyricsTrack {
    let l = |t, s: &str| LyricLine { time_ms: t, text: s.into() };
    LyricsTrack {
        key: "k".into(),
        synced: true,
        lines: vec![
            l(60_000, "Hold the golden line"),
            l(66_000, "Where the evening folds in two"),
            l(72_000, "We were drifting out of time"),
            l(78_000, "Every window turning amber"),
            l(84_000, "Every street a quiet tide"),
        ],
    }
}

fn mock_providers() -> Vec<ProviderQuota> {
    vec![
        ProviderQuota {
            id: "antigravity".into(),
            name: "Antigravity".into(),
            session_left_pct: Some(70.0),
            weekly_left_pct: Some(81.0),
            session_tokens: 7_600_000,
            weekly_tokens: 28_800_000,
            session_reset: "2h 14m".into(),
            weekly_reset: "7d".into(),
            status: "Local transcripts".into(),
            source: "mock".into(),
        },
        ProviderQuota {
            id: "claude".into(),
            name: "Claude".into(),
            session_left_pct: Some(32.0),
            weekly_left_pct: Some(65.0),
            session_tokens: 1_400_000,
            weekly_tokens: 7_000_000,
            session_reset: "2h 14m".into(),
            weekly_reset: "3d 6h".into(),
            status: "Live OAuth".into(),
            source: "mock".into(),
        },
        ProviderQuota {
            id: "codex".into(),
            name: "Codex".into(),
            session_left_pct: Some(77.0),
            weekly_left_pct: Some(88.0),
            session_tokens: 0,
            weekly_tokens: 0,
            session_reset: "1h 05m".into(),
            weekly_reset: "4d 2h".into(),
            status: "Connected".into(),
            source: "mock".into(),
        },
    ]
}

pub fn run(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let hwnd = match crate::window::create(Some(crate::app::snapshot_wndproc)) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("window: {e:?}");
            return;
        }
    };
    let cfg = Config::default();
    let pw = (CANVAS_W * SCALE).ceil() as u32;
    let ph = (CANVAS_H * SCALE).ceil() as u32;
    let mut r = match Renderer::new(hwnd, (pw, ph), SCALE, RenderBackend::Warp) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("renderer: {e:?}");
            return;
        }
    };
    // Verify DirectComposition Gaussian blur effects attach & detach cleanly on container & shape visuals!
    r.set_group_blur(crate::render::G_OPEN, 16.0).expect("G_OPEN blur attach");
    r.set_group_blur(crate::render::G_COMPACT, 14.0).expect("G_COMPACT blur attach");
    r.set_shape_blur(7.0).expect("shape blur attach");
    r.commit().expect("blur commit");
    r.set_group_blur(crate::render::G_OPEN, 0.0).expect("G_OPEN blur detach");
    r.set_group_blur(crate::render::G_COMPACT, 0.0).expect("G_COMPACT blur detach");
    r.set_shape_blur(0.0).expect("shape blur detach");
    r.commit().expect("blur clear commit");
    let mut text = Text::new().expect("text");
    let m = mock_media();
    let cover_art = mock_cover_art();
    let lyr = mock_lyrics();
    let provs = mock_providers();
    let today = Ymd { year: 2026, month: 12, day: 21 };
    let evs = vec![
        CalEvent {
            date: today,
            start_min: Some(630),
            end_min: Some(660),
            title: "Design sync".into(),
            calendar: "Work".into(),
            color_idx: 0,
            join_url: Some("https://meet.google.com/abc".into()),
        },
        CalEvent {
            date: today,
            start_min: Some(840),
            end_min: Some(900),
            title: "Release review".into(),
            calendar: "Work".into(),
            color_idx: 1,
            join_url: None,
        },
        CalEvent {
            date: Ymd { year: 2026, month: 12, day: 24 },
            start_min: None,
            end_min: None,
            title: "Holiday".into(),
            calendar: "Home".into(),
            color_idx: 2,
            join_url: None,
        },
    ];
    let mut store = Store::new(Some(3_600_000), 1 << 20);
    let _ = store.add(None, Payload::Text("Meeting notes for the release".into()), "Meeting notes".into(), None, 0);
    let _ = store.add(None, Payload::File { path: "C:\\x\\report.pdf".into(), dir: false }, "report-final-v2.pdf".into(), None, 0);
    let widget = WidgetSpec {
        id: "timer".into(),
        template: "timer".into(),
        title: "Focus timer".into(),
        subtitle: "Pomodoro \u{b7} session 2 of 4".into(),
        value: "18:42".into(),
        progress: Some(0.62),
        actions: vec![
            WidgetAction { id: "open".into(), label: "Open".into(), primary: true, handoff: Handoff::CollapseAndFocus },
            WidgetAction { id: "pause".into(), label: "Pause".into(), primary: false, handoff: Handoff::None },
        ],
        ttl_ms: None,
    };
    let wall: D2D1_COLOR_F = color::rgb(0x59616b, 1.0);

    for bulk in [false, true] {
        let theme = Theme { accent: AccentMode::Liquid, gold_phase: 0.2, bulk, glass: false, reduce_motion: false };
        let tag = if bulk { "bulk" } else { "compact" };
        let (ew, eh) = expanded_size(bulk);
        let m_cfg = Config { bulk_mode: bulk, ..cfg.clone() };
        let tabs: Vec<(&str, NavTab, usize)> = vec![
            ("music", NavTab::Music, 0),
            ("calendar", NavTab::Calendar, 0),
            ("ai-antigravity", NavTab::Ai, 0),
            ("ai-all", NavTab::Ai, 3),
            ("tray", NavTab::Tray, 0),
            ("controls", NavTab::Controls, 0),
            ("settings-chooser", NavTab::SettingsChooser, 0),
            ("settings-style", NavTab::Settings, 0),
            ("settings-hooks", NavTab::Settings, 1),
            ("settings-feel", NavTab::Settings, 2),
            ("settings-links", NavTab::Settings, 3),
            ("connector", NavTab::Connector, 0),
            ("privacy", NavTab::Privacy, 0),
        ];
        for (name, tab, sub) in tabs {
            let idx = crate::ui::MAIN_TABS.iter().position(|&t| t == tab).unwrap_or(0);
            let pill_x = navbar::main_tab_x(bulk, idx);
            let (slot_w, _) = navbar::tab_slot_size(bulk);
            let (ai_sx, ai_sw) = ai::sub_nav_slot(bulk, sub);
            let (set_sx, set_sw) = settings::sub_nav_slot(bulk, sub);
            let (acc_x, acc_w) = settings::accent_seg_slot(bulk, m_cfg.accent_mode);
            let m_ctrl = controls::ControlState {
                volume: 0.64,
                muted: false,
                brightness: 0.77,
                wifi: true,
                bluetooth: false,
                dark_mode: true,
                glass: false,
                bulk,
                eyes: true,
            };
            let bytes = r.snapshot(pw, ph, SCALE, wall, |dc| {
                let rr = &r;
                draw_wallpaper(dc, CANVAS_W, CANVAS_H);
                let geo = shape::outline(&rr.factory, CANVAS_W * 0.5, ew, eh, shape::EAR, shape::metrics(ew, eh).radius, 10.0)?;
                unsafe {
                    rr.brush.SetColor(&color::BODY);
                    dc.FillGeometry(&geo, &rr.brush, None);
                }
                let ox = (CANVAS_W - ew) * 0.5;
                if tab == NavTab::Music {
                    let (ax, ay, asz, arad) = expanded_art_anchor(bulk);
                    draw_art_rrect(dc, &cover_art, CANVAS_W * 0.5 + ax, ay, asz, asz, arad);
                    stroke_rrect(dc, &rr.brush, CANVAS_W * 0.5 + ax, ay, asz, asz, arad, color::HAIRLINE_BRIGHT, 1.0);
                }
                unsafe { dc.SetTransform(&matrix(SCALE, SCALE, ox * SCALE, 0.0)) };
                navbar::draw_main_navbar(
                    dc,
                    rr,
                    &mut text,
                    &theme,
                    tab,
                    pill_x,
                    slot_w,
                    if tab == NavTab::Connector { Some("18:42") } else { None },
                    true,
                    tab == NavTab::Privacy,
                    tab == NavTab::Privacy,
                );
                match tab {
                    NavTab::Music => music::draw(dc, rr, &mut text, &theme, &m, &lyr, m.position, false, Some([0.45, 0.92, 0.70, 0.38])),
                    NavTab::Calendar => calendar::draw(dc, rr, &mut text, &theme, 2026, 12, today, today, &evs),
                    NavTab::Ai => ai::draw(dc, rr, &mut text, &theme, &provs, sub, ai_sx, ai_sw, 1.0, m_cfg.ai_pin),
                    NavTab::Tray => tray::draw(dc, rr, &mut text, &theme, &store, 600_000, tray::TrayUiState::default()),
                    NavTab::Controls => controls::draw(dc, rr, &mut text, &theme, &m_ctrl),
                    NavTab::SettingsChooser => settings::draw_chooser(dc, rr, &mut text, &theme),
                    NavTab::Settings => settings::draw(dc, rr, &mut text, &theme, &m_cfg, sub, set_sx, set_sw, acc_x, acc_w, NotifStatus::ActiveUia),
                    NavTab::Connector => connector::draw(dc, rr, &mut text, &theme, Some(&widget)),
                    NavTab::Privacy => privacy::draw(dc, rr, &mut text, &theme, &["Google Meet".to_string(), "Chrome".to_string()], &["Google Meet".to_string(), "Chrome".to_string()]),
                }
                Ok(())
            });
            if let Ok(b) = bytes {
                write_png(&dir.join(format!("{tag}-{name}.png")), pw, ph, &b);
            }
        }
    }

    // Resting capsules + pills
    let theme = Theme { accent: AccentMode::Liquid, gold_phase: 0.2, bulk: false, glass: false, reduce_motion: false };
    let caps: Vec<(&str, capsule::CapsuleState, Option<&str>)> = vec![
        ("cap-idle", capsule::CapsuleState::Idle { cam: false, mic: false }, None),
        ("cap-idle-clock", capsule::CapsuleState::Idle { cam: false, mic: false }, Some("12:58 AM")),
        ("cap-idle-privacy", capsule::CapsuleState::Idle { cam: true, mic: true }, None),
        ("cap-music", capsule::CapsuleState::Music { title: "Amber Drift".into(), playing: true, secondary_timer: None, ai_pin: None, cam: false, mic: false }, None),
        ("cap-music-privacy", capsule::CapsuleState::Music { title: "Amber Drift".into(), playing: true, secondary_timer: None, ai_pin: None, cam: true, mic: true }, None),
        ("cap-music-ai", capsule::CapsuleState::Music { title: "Amber Drift".into(), playing: true, secondary_timer: None, ai_pin: Some(("70%".into(), 0.70)), cam: false, mic: false }, None),
        ("cap-music-timer", capsule::CapsuleState::Music { title: "Amber Drift".into(), playing: true, secondary_timer: Some("18:42".into()), ai_pin: None, cam: false, mic: false }, None),
        ("cap-connector", capsule::CapsuleState::Connector { title: "Focus timer".into(), value: "02:30".into(), progress: Some(0.50), ai_pin: None, cam: false, mic: false }, None),
        ("cap-calendar", capsule::CapsuleState::Calendar { title: "Design sync".into(), mins_until: 12, cam: false, mic: false }, None),
        ("cap-ai", capsule::CapsuleState::AiPin { name: "Antigravity".into(), label: "70%".into(), frac: 0.70, cam: false, mic: false }, None),
    ];
    for (name, st, clk) in caps {
        let w = capsule::capsule_width(&st);
        let bytes = r.snapshot(pw, 120, SCALE, wall, |dc| {
            draw_wallpaper(dc, CANVAS_W, 120.0 / SCALE);
            let geo = shape::outline(&r.factory, CANVAS_W * 0.5, w, 34.0, shape::EAR, shape::metrics(w, 34.0).radius, 10.0)?;
            unsafe {
                r.brush.SetColor(&color::BODY);
                dc.FillGeometry(&geo, &r.brush, None);
            }
            if matches!(st, capsule::CapsuleState::Music { .. }) {
                draw_art_rrect(dc, &cover_art, CANVAS_W * 0.5 - w * 0.5 + 13.0, 7.0, 20.0, 20.0, 10.0);
            }
            unsafe { dc.SetTransform(&matrix(SCALE, SCALE, CANVAS_W * 0.5 * SCALE, 0.0)) };
            capsule::draw(dc, &r, &mut text, &theme, &st, w, true, clk, (1.0, 0.5), 0.0, Some([0.45, 0.92, 0.70, 0.38]));
            Ok(())
        });
        if let Ok(b) = bytes {
            write_png(&dir.join(format!("{name}.png")), pw, 120, &b);
        }
    }
    let notif_icon = crate::features::notifications::resolve_app_icon("Settings")
        .or_else(|| crate::features::notifications::resolve_app_icon("File Explorer"));
    let pills: Vec<(&str, pill::PillContent)> = vec![
        ("pill-volume", pill::PillContent::Meter { icon: Icon::Speaker, value: 0.64, percent: 64 }),
        ("pill-caps", pill::PillContent::Lock { label: "Caps Lock".into(), on: true }),
        ("pill-notif", pill::PillContent::Notification { id: "n".into(), app: "Settings".into(), title: "System update ready".into(), body: "Restart to finish installing updates".into(), icon: notif_icon }),
        ("pill-share", pill::PillContent::Share { title: "Quick Share".into(), detail: "2 files from Pixel 8".into(), pin: Some("4821".into()), progress: None, primary_label: Some("Accept".into()), secondary_label: Some("Decline".into()) }),
    ];
    for (name, p) in pills {
        let (w, h) = p.size();
        let bytes = r.snapshot(pw, 180, SCALE, wall, |dc| {
            draw_wallpaper(dc, CANVAS_W, 180.0 / SCALE);
            let geo = shape::outline(&r.factory, CANVAS_W * 0.5, w, h, shape::EAR, shape::metrics(w, h).radius, 10.0)?;
            unsafe {
                r.brush.SetColor(&color::BODY);
                dc.FillGeometry(&geo, &r.brush, None);
                dc.SetTransform(&matrix(SCALE, SCALE, CANVAS_W * 0.5 * SCALE, 0.0));
            }
            pill::draw(dc, &r, &mut text, &theme, &p);
            Ok(())
        });
        if let Ok(b) = bytes {
            write_png(&dir.join(format!("{name}.png")), pw, 180, &b);
        }
    }
    let _ = HWND::default();
    eprintln!("snapshots written to {}", dir.display());
}
