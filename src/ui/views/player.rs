//! Music player: the full expanded view, its output-device list, and the
//! compact capsule (art on the left, bars on the right).

use crate::features::audio::Device;
use crate::features::media::{fmt_time, Art, Cmd, Snapshot};
use crate::render::icons::{self, Icon};
use crate::render::text::{self, Style};
use crate::render::{color, matrix};
use crate::ui::*;
use std::time::Instant;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_numerics::Vector2;

const W: f32 = 420.0;
const H: f32 = 172.0;
const PAD: f32 = 26.0;
/// Album art: x, y, side (logical px, view-local). Drawn by the renderer's
/// hero visual so it can travel between the capsule and the player.
pub const ART: (f32, f32, f32) = (PAD, 20.0, 66.0);
pub const ART_RADIUS: f32 = 14.0;
/// Logical size album art is decoded at.
pub const ART_SIZE: f32 = 66.0;
const TX: f32 = 108.0;
const TW: f32 = W - PAD - 20.0 - 14.0 - TX;
const TITLE_Y: f32 = 32.0;
pub const BARS: [f32; 4] = [W - PAD - 20.0, 36.0, 20.0, 18.0];
const SEEK_Y: f32 = 110.0;
/// Seek track: between the elapsed and remaining times.
/// Wider gutters when the times carry hours ("5:54:17"), so they never touch the track.
const GUTTER_L: [f32; 2] = [40.0, 58.0];
const GUTTER_R: [f32; 2] = [46.0, 66.0];
const CTRL_Y: f32 = 144.0;
const MARQUEE_GAP: f32 = 40.0;
const ROW_H: f32 = 30.0;
const LIST_TOP: f32 = 54.0;
const MAX_ROWS: usize = 4;

const L_MAIN: usize = 0;
const L_PROGRESS: usize = 1;
/// The played part of the track: a wave that flows while playing.
const L_WAVE: usize = 2;
/// The play/pause button alone, so only it morphs when playback toggles.
pub const L_PLAY: usize = 3;
const L_MARQUEE: usize = 4;
const L_FADE: usize = 5;
/// The time row: its text and track, plus the wave.
const PROG: Mask = (1 << L_PROGRESS) | (1 << L_WAVE);
const WAVE_LEN: f32 = 16.0;
const WAVE_AMP: f32 = 2.2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Btn {
    Prev,
    Toggle,
    Next,
    Output,
    Cycle,
    Seek,
    Back,
    Device(usize),
}

pub struct Player {
    pub snap: Snapshot,
    hover: Option<Btn>,
    pressed: Option<Btn>,
    drag: Option<f64>,
    devices: Option<Vec<Device>>,
    title_w: f32,
    volume: Option<(f32, Instant)>,
    /// Accent tinted from the album art.
    tint: D2D1_COLOR_F,
    /// The art is drawn by the hero visual, not this view.
    pub hero: bool,
    /// Glass mode: the body isn't black, so no fade-to-black edges.
    pub glass: bool,
    /// The notch body's colour (black, or the album tint): the marquee fades into it.
    pub body: D2D1_COLOR_F,
    last_second: i64,
}

fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn rr(x: f32, y: f32, w: f32, h: f32, r: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: r, radiusY: r }
}

fn in_rect(x: f32, y: f32, r: (f32, f32, f32, f32)) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

/// Album art as a rounded square, or a neutral placeholder with a note glyph.
pub fn draw_art(cx: &mut DrawCx, art: Option<&Art>, x: f32, y: f32, size: f32, radius: f32) -> Result<()> {
    let dc = cx.dc;
    let b = &cx.r.brush;
    unsafe {
        if let Some(a) = art {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let size_u = D2D_SIZE_U { width: a.w, height: a.h };
            let bmp = dc.CreateBitmap(size_u, Some(a.px.as_ptr() as *const _), a.w * 4, &props)?;
            let bp = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
            };
            let brush = dc.CreateBitmapBrush(&bmp, Some(&bp), None)?;
            brush.SetTransform(&matrix(size / a.w as f32, size / a.h as f32, x, y));
            dc.FillRoundedRectangle(&rr(x, y, size, size, radius), &brush);
        } else {
            b.SetColor(&color::SURFACE);
            dc.FillRoundedRectangle(&rr(x, y, size, size, radius), b);
            b.SetColor(&color::HAIRLINE);
            dc.DrawRoundedRectangle(&rr(x + 0.5, y + 0.5, size - 1.0, size - 1.0, radius), b, 1.0, None);
            b.SetColor(&color::TEXT_2);
            let g = size * 0.5;
            icons::draw(dc, &cx.r.factory, &cx.r.stroke, b, Icon::Note, x + (size - g) * 0.5, y + (size - g) * 0.5, g)?;
        }
    }
    Ok(())
}

/// A bright, saturated colour that represents the album art, for the bars
/// and the progress fill. Grey art falls back to the accent.
pub fn art_tint(a: &Art) -> D2D1_COLOR_F {
    let (mut r, mut g, mut b, mut wsum) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for p in a.px.chunks_exact(4).step_by(3) {
        let al = p[3] as f32 / 255.0;
        if al < 0.5 {
            continue;
        }
        let (pb, pg, pr) = (p[0] as f32 / 255.0 / al, p[1] as f32 / 255.0 / al, p[2] as f32 / 255.0 / al);
        let mx = pr.max(pg).max(pb);
        let mn = pr.min(pg).min(pb);
        let sat = if mx > 0.0 { (mx - mn) / mx } else { 0.0 };
        // Favour vivid, mid-to-bright pixels.
        let w = sat * sat * mx;
        r += pr * w;
        g += pg * w;
        b += pb * w;
        wsum += w;
    }
    if wsum < 0.5 {
        return color::ACCENT;
    }
    let (r, g, b) = (r / wsum, g / wsum, b / wsum);
    // Lift to a readable brightness on black, keeping the hue.
    let mx = r.max(g).max(b).max(0.01);
    let k = 0.86 / mx;
    let mix = |c: f32| (c * k * 0.85 + 0.86 * 0.15).min(1.0);
    D2D1_COLOR_F { r: mix(r), g: mix(g), b: mix(b), a: 1.0 }
}

impl Player {
    pub fn tint(&self) -> D2D1_COLOR_F {
        if self.snap.active {
            self.tint
        } else {
            color::ACCENT
        }
    }

    pub fn new() -> Self {
        Player {
            snap: Snapshot::default(),
            hover: None,
            pressed: None,
            drag: None,
            devices: None,
            title_w: 0.0,
            volume: None,
            tint: color::ACCENT,
            hero: true,
            glass: false,
            body: color::BODY,
            last_second: -1,
        }
    }

    /// Takes a new snapshot; returns layers to redraw and whether layout changed.
    pub fn set(&mut self, s: Snapshot) -> (Mask, bool) {
        let old = std::mem::replace(&mut self.snap, s);
        let same_art = match (&old.art, &self.snap.art) {
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same_art {
            self.tint = self.snap.art.as_deref().map(art_tint).unwrap_or(color::ACCENT);
        }
        let track = !old.same_track(&self.snap) || !same_art || old.session_count != self.snap.session_count;
        if !old.same_track(&self.snap) {
            self.title_w = 0.0; // re-measure
        }
        let mut mask = PROG;
        if track || old.playing != self.snap.playing || old.can_next != self.snap.can_next || old.can_prev != self.snap.can_prev {
            mask = ALL;
        }
        (mask, track)
    }

    pub fn set_playing_optimistic(&mut self) {
        self.snap.position = self.snap.position_now();
        self.snap.stamp = crate::features::media::now_filetime();
        self.snap.playing = !self.snap.playing;
    }

    pub fn show_devices(&mut self, d: Option<Vec<Device>>) {
        self.devices = d;
        self.hover = None;
    }

    pub fn showing_devices(&self) -> bool {
        self.devices.is_some()
    }

    pub fn flash_volume(&mut self, level: f32) {
        self.volume = Some((level, Instant::now()));
    }

    /// Without a timeline there is no seek row, so the controls move up.
    fn has_timeline(&self) -> bool {
        self.snap.duration > 0.0
    }

    fn ctrl_y(&self) -> f32 {
        if self.has_timeline() {
            CTRL_Y
        } else {
            CTRL_Y - 26.0
        }
    }

    fn marquee_on(&self) -> bool {
        self.devices.is_none() && self.title_w > TW
    }

    fn title(&self) -> &str {
        if self.snap.title.is_empty() {
            "Now playing"
        } else {
            &self.snap.title
        }
    }

    /// Left edge and width of the seek track.
    fn track(&self) -> (f32, f32) {
        let long = self.volume.is_none() && self.snap.duration >= 3600.0;
        let i = long as usize;
        (PAD + GUTTER_L[i], W - 2.0 * PAD - GUTTER_L[i] - GUTTER_R[i])
    }

    fn seek_rect(&self) -> (f32, f32, f32, f32) {
        let (tx, tw) = self.track();
        (tx - 6.0, SEEK_Y - 9.0, tw + 12.0, 18.0)
    }

    fn hit(&self, x: f32, y: f32) -> Option<Btn> {
        if let Some(d) = &self.devices {
            if in_rect(x, y, (PAD - 6.0, 12.0, 90.0, 30.0)) {
                return Some(Btn::Back);
            }
            for i in 0..d.len().min(MAX_ROWS) {
                if in_rect(x, y, (PAD - 6.0, LIST_TOP + i as f32 * ROW_H, W - 2.0 * PAD + 12.0, ROW_H)) {
                    return Some(Btn::Device(i));
                }
            }
            return None;
        }
        let c = W * 0.5;
        let s = &self.snap;
        let cy = self.ctrl_y();
        let btn = |cx: f32, r: f32| in_rect(x, y, (cx - r, cy - r, 2.0 * r, 2.0 * r));
        if s.can_seek && in_rect(x, y, self.seek_rect()) {
            Some(Btn::Seek)
        } else if s.can_toggle && btn(c, 22.0) {
            Some(Btn::Toggle)
        } else if s.can_prev && btn(c - 68.0, 20.0) {
            Some(Btn::Prev)
        } else if s.can_next && btn(c + 68.0, 20.0) {
            Some(Btn::Next)
        } else if btn(W - PAD - 10.0, 18.0) {
            Some(Btn::Output)
        } else if s.session_count > 1 && in_rect(x, y, (PAD, cy - 12.0, 44.0, 24.0)) {
            Some(Btn::Cycle)
        } else {
            None
        }
    }

    fn seek_at(&self, x: f32) -> f64 {
        let (tx, tw) = self.track();
        let t = ((x - tx) / tw).clamp(0.0, 1.0) as f64;
        t * self.snap.duration
    }

    fn draw_main(&mut self, cx: &mut DrawCx) -> Result<()> {
        let dc = cx.dc;
        let b = &cx.r.brush;
        let s = &self.snap;
        if !self.hero {
            draw_art(cx, s.art.as_deref(), ART.0, ART.1, ART.2, ART_RADIUS)?;
        }

        let title = cx.text.layout(self.title(), Style::Title, 2000.0)?;
        self.title_w = text::width(&title);
        unsafe {
            if !self.marquee_on() {
                b.SetColor(&color::TEXT);
                dc.DrawTextLayout(v(TX, TITLE_Y), &title, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            if !s.artist.is_empty() {
                let a = cx.text.layout_trimmed(&s.artist, Style::Body, TW + 30.0)?;
                b.SetColor(&color::TEXT_2);
                dc.DrawTextLayout(v(TX, TITLE_Y + 22.0), &a, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }

        // Controls. Hovered buttons get a soft round backdrop.
        let c = W * 0.5;
        let cy = self.ctrl_y();
        let items = [
            (Btn::Prev, Icon::Prev, c - 68.0, 28.0, s.can_prev),
            (Btn::Toggle, if s.playing { Icon::Pause } else { Icon::Play }, c, 32.0, s.can_toggle),
            (Btn::Next, Icon::Next, c + 68.0, 28.0, s.can_next),
            (Btn::Output, Icon::Headphones, W - PAD - 10.0, 22.0, true),
        ];
        for (btn, icon, x, size, enabled) in items {
            if btn == Btn::Toggle {
                continue;
            }
            Self::draw_button(cx, self.hover, btn, icon, x, cy, size, enabled)?;
        }

        // Session chip when several apps have media sessions.
        if s.session_count > 1 {
            let label = format!("{}/{}", s.session_index + 1, s.session_count);
            let l = cx.text.layout(&label, Style::Mono, 60.0)?;
            let w = text::width(&l) + 16.0;
            unsafe {
                b.SetColor(&if self.hover == Some(Btn::Cycle) { color::with_alpha(color::TEXT, 0.12) } else { color::SURFACE });
                dc.FillRoundedRectangle(&rr(PAD, cy - 11.0, w, 22.0, 11.0), b);
                b.SetColor(&color::HAIRLINE);
                dc.DrawRoundedRectangle(&rr(PAD + 0.5, cy - 10.5, w - 1.0, 21.0, 10.5), b, 1.0, None);
                b.SetColor(&color::TEXT_2);
                dc.DrawTextLayout(v(PAD + 8.0, cy - 7.5), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Ok(())
    }

    /// One round control: hover backdrop, then the glyph.
    #[allow(clippy::too_many_arguments)]
    fn draw_button(cx: &mut DrawCx, hover: Option<Btn>, btn: Btn, icon: Icon, x: f32, cy: f32, size: f32, enabled: bool) -> Result<()> {
        let dc = cx.dc;
        let b = &cx.r.brush;
        unsafe {
            if hover == Some(btn) && enabled {
                b.SetColor(&color::SURFACE);
                let r = size * 0.5 + 8.0;
                let e = D2D1_ELLIPSE { point: v(x, cy), radiusX: r, radiusY: r };
                dc.FillEllipse(&e, b);
            }
            b.SetColor(&if enabled { color::TEXT } else { color::with_alpha(color::TEXT, 0.25) });
        }
        if btn == Btn::Output {
            icons::draw(dc, &cx.r.factory, &cx.r.stroke, b, icon, x - size * 0.5, cy - size * 0.5, size)
        } else {
            icons::fill(dc, &cx.r.factory, b, icon, x - size * 0.5, cy - size * 0.5, size)
        }
    }

    fn draw_play(&mut self, cx: &mut DrawCx) -> Result<()> {
        let s = &self.snap;
        let icon = if s.playing { Icon::Pause } else { Icon::Play };
        Self::draw_button(cx, self.hover, Btn::Toggle, icon, W * 0.5, self.ctrl_y(), 32.0, s.can_toggle)
    }

    fn draw_progress(&mut self, cx: &mut DrawCx) -> Result<()> {
        let dc = cx.dc;
        let b = &cx.r.brush;
        let s = &self.snap;
        let (frac, left, right) = if let Some((lvl, _)) = self.volume {
            (lvl as f64, "Vol".to_string(), format!("{}%", (lvl * 100.0).round()))
        } else if s.duration > 0.0 {
            let pos = self.drag.unwrap_or_else(|| s.position_now());
            (pos / s.duration, fmt_time(pos), format!("-{}", fmt_time(s.duration - pos)))
        } else {
            // The app doesn't report a timeline: show nothing rather than guess.
            return Ok(());
        };
        let (tx, tw) = self.track();
        unsafe {
            // Thin track that thickens while hovered or dragged.
            let active = self.drag.is_some() || self.hover == Some(Btn::Seek);
            let th = if active { 4.0 } else { 3.0 };
            let fw = (tw * frac.clamp(0.0, 1.0) as f32).max(th);
            // The unplayed rest of the track, after a gap that holds the handle.
            // The played part is the wave layer; volume shows a plain fill.
            let rest = tx + fw + 11.0;
            b.SetColor(&color::with_alpha(color::TEXT, 0.16));
            if rest < tx + tw {
                dc.FillRoundedRectangle(&rr(rest, SEEK_Y - th * 0.5, tx + tw - rest, th, th * 0.5), b);
            }
            if self.volume.is_some() {
                b.SetColor(&self.tint);
                dc.FillRoundedRectangle(&rr(tx, SEEK_Y - th * 0.5, fw, th, th * 0.5), b);
            } else {
                // A pill handle at the playhead; it grows when grabbed.
                let hh = if active { 20.0 } else { 15.0 };
                b.SetColor(&color::TEXT);
                dc.FillRoundedRectangle(&rr(tx + fw + 4.5, SEEK_Y - hh * 0.5, 4.0, hh, 2.0), b);
            }
            b.SetColor(&color::TEXT_2);
            let l = cx.text.layout(&left, Style::Mono, 200.0)?;
            dc.DrawTextLayout(v(PAD, SEEK_Y - 7.5), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            if !right.is_empty() {
                let r = cx.text.layout(&right, Style::Mono, 200.0)?;
                dc.DrawTextLayout(v(W - PAD - text::width(&r), SEEK_Y - 7.5), &r, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Ok(())
    }

    /// Played fraction of the track, if a timeline is shown.
    fn played(&self) -> Option<f32> {
        if self.volume.is_some() || self.snap.duration <= 0.0 {
            return None;
        }
        let pos = self.drag.unwrap_or_else(|| self.snap.position_now());
        Some((pos / self.snap.duration).clamp(0.0, 1.0) as f32)
    }

    fn wave_flows(&self) -> bool {
        // Debug builds: ISLET_WAVE=1 shows the playing wave even when paused.
        let forced = cfg!(debug_assertions) && std::env::var("ISLET_WAVE").is_ok();
        (self.snap.playing || forced) && self.drag.is_none() && self.played().is_some()
    }

    /// The played part as a sine wave (flat while paused). While playing the
    /// wave runs the whole track plus one wavelength and DWM scrolls it inside
    /// a window as wide as the played part, so it flows at no CPU cost.
    fn draw_wave(&self, cx: &mut DrawCx) -> Result<()> {
        let Some(frac) = self.played() else { return Ok(()) };
        let (tx, tw) = self.track();
        let fw = (tw * frac).max(3.0);
        let flows = self.wave_flows();
        let (amp, len) = if flows { (WAVE_AMP, tw + WAVE_LEN) } else { (0.0, fw) };
        unsafe {
            let geo = cx.r.factory.CreatePathGeometry()?;
            let sink = geo.Open()?;
            sink.BeginFigure(v(tx, SEEK_Y), D2D1_FIGURE_BEGIN_HOLLOW);
            let steps = (len / 2.0).ceil().max(1.0) as usize;
            for i in 1..=steps {
                let x = len * i as f32 / steps as f32;
                let y = SEEK_Y - amp * (x / WAVE_LEN * std::f32::consts::TAU).sin();
                sink.AddLine(v(tx + x, y));
            }
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            cx.r.brush.SetColor(&self.tint);
            cx.dc.DrawGeometry(&geo, &cx.r.brush, 3.0, &cx.r.stroke);
        }
        Ok(())
    }

    fn draw_marquee(&mut self, cx: &mut DrawCx) -> Result<()> {
        let l = cx.text.layout(self.title(), Style::Title, 2000.0)?;
        let b = &cx.r.brush;
        unsafe {
            b.SetColor(&color::TEXT);
            cx.dc.DrawTextLayout(v(TX, TITLE_Y), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            cx.dc.DrawTextLayout(v(TX + self.title_w + MARQUEE_GAP, TITLE_Y), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }

    /// The art's colour for the album tint; `None` without art, for grey art
    /// (`art_tint` falls back to the accent) or when nothing is active.
    pub fn art_colour(&self) -> Option<D2D1_COLOR_F> {
        (self.snap.active && self.snap.art.is_some() && self.tint != color::ACCENT).then_some(self.tint)
    }

    /// Soft edges for the marquee: they fade into the body colour.
    fn draw_fade(&self, cx: &mut DrawCx) -> Result<()> {
        if self.glass {
            return Ok(());
        }
        let dc = cx.dc;
        unsafe {
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: self.body },
                D2D1_GRADIENT_STOP { position: 1.0, color: color::with_alpha(self.body, 0.0) },
            ];
            let coll = dc.CreateGradientStopCollection(&stops, D2D1_COLOR_SPACE_SRGB, D2D1_COLOR_SPACE_SRGB, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_EXTEND_MODE_CLAMP, D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED)?;
            for (x0, x1) in [(TX - 2.0, TX + 8.0), (TX + TW + 2.0, TX + TW - 20.0)] {
                let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v(x0, 0.0), endPoint: v(x1, 0.0) };
                let g = dc.CreateLinearGradientBrush(&props, None, &coll)?;
                let r = D2D_RECT_F { left: x0.min(x1), top: TITLE_Y - 4.0, right: x0.max(x1), bottom: TITLE_Y + 24.0 };
                dc.FillRectangle(&r, &g);
            }
        }
        Ok(())
    }

    fn draw_devices(&mut self, cx: &mut DrawCx) -> Result<()> {
        let dc = cx.dc;
        let b = &cx.r.brush;
        unsafe {
            b.SetColor(&if self.hover == Some(Btn::Back) { color::TEXT } else { color::TEXT_2 });
        }
        icons::draw(dc, &cx.r.factory, &cx.r.stroke, b, Icon::Back, PAD - 4.0, 16.0, 22.0)?;
        let head = cx.text.layout("Output", Style::Title, 200.0)?;
        unsafe {
            b.SetColor(&color::TEXT);
            dc.DrawTextLayout(v(PAD + 24.0, 17.0), &head, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        let devices = self.devices.clone().unwrap_or_default();
        if devices.is_empty() {
            let l = cx.text.layout("No output devices found.", Style::Body, 300.0)?;
            unsafe {
                b.SetColor(&color::TEXT_2);
                dc.DrawTextLayout(v(PAD, LIST_TOP + 6.0), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        for (i, d) in devices.iter().take(MAX_ROWS).enumerate() {
            let y = LIST_TOP + i as f32 * ROW_H;
            let name = cx.text.layout_trimmed(&d.name, Style::Body, W - 2.0 * PAD - 30.0)?;
            unsafe {
                if self.hover == Some(Btn::Device(i)) {
                    b.SetColor(&color::SURFACE);
                    dc.FillRoundedRectangle(&rr(PAD - 8.0, y, W - 2.0 * PAD + 16.0, ROW_H - 2.0, 10.0), b);
                }
                b.SetColor(&if d.default { color::TEXT } else { color::TEXT_2 });
                dc.DrawTextLayout(v(PAD, y + 7.0), &name, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                if d.default {
                    b.SetColor(&color::ACCENT);
                    let e = D2D1_ELLIPSE { point: v(W - PAD - 4.0, y + ROW_H * 0.5 - 1.0), radiusX: 3.5, radiusY: 3.5 };
                    dc.FillEllipse(&e, b);
                }
            }
        }
        Ok(())
    }
}

impl View for Player {
    fn size(&self) -> (f32, f32) {
        PAGE
    }

    fn layers(&self) -> Vec<LayerDef> {
        if self.devices.is_some() {
            let (w, h) = self.size();
            return vec![LayerDef::new(0.0, 0.0, w, h, false)];
        }
        let (_, h) = self.size();
        let mut l = vec![
            LayerDef::new(0.0, 0.0, W, h, false),
            LayerDef::new(0.0, SEEK_Y - 12.0, W, 24.0, true),
            LayerDef::new(self.track().0 - 4.0, SEEK_Y - 8.0, self.track().1 + WAVE_LEN + 8.0, 16.0, true),
            LayerDef::new(W * 0.5 - 30.0, self.ctrl_y() - 30.0, 60.0, 60.0, false),
        ];
        if self.marquee_on() {
            l.push(LayerDef::new(TX, TITLE_Y - 4.0, 2.0 * self.title_w + MARQUEE_GAP + 2.0, 28.0, false));
            l.push(LayerDef::new(TX - 2.0, TITLE_Y - 4.0, TW + 4.0, 28.0, false));
        }
        l
    }

    fn draw(&mut self, cx: &mut DrawCx, i: usize) -> Result<()> {
        if self.devices.is_some() {
            return self.draw_devices(cx);
        }
        match i {
            L_MAIN => self.draw_main(cx),
            L_PROGRESS => self.draw_progress(cx),
            L_WAVE => self.draw_wave(cx),
            L_PLAY => self.draw_play(cx),
            L_MARQUEE => self.draw_marquee(cx),
            L_FADE => self.draw_fade(cx),
            _ => Ok(()),
        }
    }

    fn marquee(&self, i: usize) -> Option<Scroll> {
        if i == L_MARQUEE && self.marquee_on() {
            return Some(Scroll { visible: TW, distance: self.title_w + MARQUEE_GAP, hold: 2.5, speed: 28.0 });
        }
        if i == L_WAVE && self.wave_flows() {
            // Window = played part (plus the layer's 4 px lead and the stroke cap).
            let fw = self.track().1 * self.played().unwrap_or(0.0);
            return Some(Scroll { visible: fw + 4.0 + 2.0, distance: WAVE_LEN, hold: 0.0, speed: WAVE_LEN / 1.1 });
        }
        None
    }

    fn bars(&self) -> Option<(usize, [f32; 4])> {
        self.devices.is_none().then_some((4, BARS))
    }

    fn bar_color(&self) -> D2D1_COLOR_F {
        self.tint
    }

    fn mouse(&mut self, ev: Mouse, x: f32, y: f32) -> Resp {
        let mut r = Resp::default();
        let hit = self.hit(x, y);
        match ev {
            Mouse::Move => {
                if self.drag.is_some() {
                    self.drag = Some(self.seek_at(x));
                    r.redraw = PROG;
                    r.handled = true;
                    r.hand = true;
                    return r;
                }
                if hit != self.hover {
                    let seek_changed = hit == Some(Btn::Seek) || self.hover == Some(Btn::Seek);
                    self.hover = hit;
                    r.redraw = if self.devices.is_some() { ALL } else { (1 << L_MAIN) | (1 << L_PLAY) };
                    if seek_changed {
                        r.redraw |= PROG;
                    }
                }
                r.hand = hit.is_some();
            }
            Mouse::Down => {
                self.pressed = hit;
                if hit == Some(Btn::Seek) {
                    self.drag = Some(self.seek_at(x));
                    r.capture = Some(true);
                    r.redraw = PROG;
                }
                r.handled = hit.is_some();
                r.hand = hit.is_some();
            }
            Mouse::Up => {
                if let Some(pos) = self.drag.take() {
                    r.capture = Some(false);
                    r.handled = true;
                    self.snap.position = pos;
                    self.snap.stamp = crate::features::media::now_filetime();
                    r.action = Some(Action::Media(Cmd::Seek(pos)));
                    r.redraw = PROG;
                    self.pressed = None;
                    return r;
                }
                let pressed = self.pressed.take();
                r.handled = pressed.is_some();
                if pressed.is_some() && pressed == hit {
                    r.action = match hit.unwrap() {
                        Btn::Prev => Some(Action::Media(Cmd::Prev)),
                        Btn::Next => Some(Action::Media(Cmd::Next)),
                        Btn::Toggle => {
                            self.set_playing_optimistic();
                            r.redraw = ALL;
                            Some(Action::Media(Cmd::Toggle))
                        }
                        Btn::Cycle => Some(Action::Media(Cmd::Cycle)),
                        Btn::Output => Some(Action::OpenDevices),
                        Btn::Back => {
                            self.show_devices(None);
                            r.relayout = true;
                            None
                        }
                        Btn::Device(i) => {
                            let id = self.devices.as_ref().and_then(|d| d.get(i)).map(|d| d.id.clone());
                            self.show_devices(None);
                            r.relayout = true;
                            id.map(Action::SetOutput)
                        }
                        Btn::Seek => None,
                    };
                }
            }
            Mouse::Leave => {
                if self.hover.take().is_some() {
                    r.redraw = ALL;
                }
            }
            Mouse::DoubleClick | Mouse::RightUp => {}
        }
        r
    }

    fn wheel(&mut self, steps: f32) -> Resp {
        Resp { handled: true, action: Some(Action::Volume(steps * 0.04)), ..Default::default() }
    }

    fn tick_ms(&self) -> Option<u32> {
        if self.volume.is_some() {
            Some(250)
        } else if self.snap.playing && self.snap.duration > 0.0 && self.devices.is_none() {
            Some(1000)
        } else {
            None
        }
    }

    fn tick(&mut self) -> Mask {
        let mut mask = 0;
        if let Some((_, t)) = self.volume {
            if t.elapsed().as_millis() > 1200 {
                self.volume = None;
                mask |= PROG;
            }
        }
        let sec = self.snap.position_now() as i64;
        if sec != self.last_second {
            self.last_second = sec;
            mask |= PROG;
        }
        mask
    }
}
