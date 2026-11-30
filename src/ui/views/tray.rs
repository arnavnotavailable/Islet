//! Tempstore tray: a row of held items with countdown rings, a drop target
//! state, and a compact capsule badge.

use crate::features::media::Art;
use crate::features::tempstore::{first_line, middle_ellipsis, Payload, Store};
use crate::render::anim::{smoothstep, Spring};
use crate::render::icons::{self, Icon};
use crate::render::text::{self, Style};
use crate::render::color;
use crate::ui::views::player::draw_art;
use crate::ui::*;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows_numerics::{Matrix3x2, Vector2};

const W: f32 = 420.0;
const H: f32 = 172.0;
const PAD: f32 = 22.0;
const HEAD_Y: f32 = 14.0;
const ROW_Y: f32 = 46.0;
const CHIP_W: f32 = 74.0;
const CHIP_H: f32 = 86.0;
const CHIP_GAP: f32 = 6.0;
const THUMB: f32 = 44.0;
/// Logical size thumbnails are decoded at.
pub const THUMB_SIZE: f32 = THUMB;
const FOOT_Y: f32 = 138.0;
const DRAG_SLOP: f32 = 5.0;
/// How long a new chip's accent glow lasts.
const GLOW: Duration = Duration::from_millis(900);
/// How long a removed chip takes to shrink away.
const GHOST: Duration = Duration::from_millis(260);
/// Delay between chips that arrive together.
const STAGGER: Duration = Duration::from_millis(55);

pub fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

fn end_ellipsis(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out = out.trim_end().to_string();
    out.push('…');
    out
}

fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn rr(x: f32, y: f32, w: f32, h: f32, r: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: r, radiusY: r }
}

fn inside(x: f32, y: f32, r: (f32, f32, f32, f32)) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Chip(u64),
    Close(u64),
    PinBtn(u64),
    Hold,
    Clear,
}

/// Per-chip animation: where it is on the row, how far it has popped in, and
/// how much it is lifted by the cursor.
struct Slot {
    x: Spring,
    pop: Spring,
    hover: Spring,
    born: Instant,
    start: Instant,
    name: String,
    thumb: Option<Arc<Art>>,
    is_text: bool,
}

/// A removed chip, shrinking and fading out where it was.
struct Ghost {
    x: f32,
    since: Instant,
    name: String,
    thumb: Option<Arc<Art>>,
    is_text: bool,
}

pub struct Tray {
    pub store: Store,
    /// A drag is hovering the notch: show the drop target.
    pub drop_target: bool,
    /// Show the "Tray" title (off when the tab header already names it).
    pub show_title: bool,
    hover: Option<Hit>,
    press: Option<(Hit, f32, f32)>,
    selected: BTreeSet<u64>,
    scroll: f32,
    /// Footer message: text, when shown, and whether it's a problem.
    notice: Option<(String, Instant, bool)>,
    slots: HashMap<u64, Slot>,
    ghosts: Vec<Ghost>,
    last_frame: Instant,
    last_check: Instant,
    epoch: Instant,
}

impl Tray {
    pub fn new(ttl_ms: Option<u64>) -> Self {
        Tray {
            store: Store::new(ttl_ms, crate::features::tempstore::MEM_CAP),
            drop_target: false,
            show_title: true,
            hover: None,
            press: None,
            selected: BTreeSet::new(),
            scroll: 0.0,
            notice: None,
            slots: HashMap::new(),
            ghosts: Vec::new(),
            last_frame: Instant::now(),
            last_check: Instant::now(),
            epoch: Instant::now(),
        }
    }

    /// Seconds on a clock the ambient motion (drop target, empty state) runs off.
    fn clock(&self) -> f32 {
        self.epoch.elapsed().as_secs_f32()
    }

    /// Steps every chip's springs to now, and turns removed chips into ghosts.
    fn advance(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.05);
        self.last_frame = now;
        let live: HashSet<u64> = self.store.items().iter().map(|i| i.id).collect();
        let gone: Vec<u64> = self.slots.keys().filter(|id| !live.contains(id)).copied().collect();
        for id in gone {
            if let Some(sl) = self.slots.remove(&id) {
                self.ghosts.push(Ghost { x: sl.x.pos, since: now, name: sl.name, thumb: sl.thumb, is_text: sl.is_text });
            }
        }
        self.ghosts.retain(|g| now.duration_since(g.since) < GHOST);
        let hover_id = Self::chip_id(self.hover);
        let mut fresh = 0u32;
        for (i, it) in self.store.items().iter().enumerate() {
            let tx = PAD + i as f32 * (CHIP_W + CHIP_GAP);
            let sl = self.slots.entry(it.id).or_insert_with(|| {
                let start = now + STAGGER * fresh;
                fresh += 1;
                Slot {
                    x: Spring::springy(tx, 19.0, 0.72),
                    pop: Spring::springy(0.0, 23.0, 0.52),
                    hover: Spring::new(0.0, 26.0),
                    born: start,
                    start,
                    name: it.name.clone(),
                    thumb: it.thumb.clone(),
                    is_text: matches!(it.payload, Payload::Text(_)),
                }
            });
            sl.thumb = it.thumb.clone();
            sl.x.target = tx;
            sl.x.step(dt);
            if now >= sl.start {
                sl.pop.target = 1.0;
            }
            sl.pop.step(dt);
            sl.hover.target = if hover_id == Some(it.id) { 1.0 } else { 0.0 };
            sl.hover.step(dt);
        }
    }

    /// Whether anything is mid-motion and needs frames.
    fn animating(&self) -> bool {
        self.drop_target
            || !self.ghosts.is_empty()
            || self.slots.len() != self.store.len()
            || self.slots.values().any(|s| {
                !s.x.settled() || !s.pop.settled() || s.pop.target < 1.0 || !s.hover.settled() || s.born.elapsed() < GLOW
            })
    }

    pub fn notify(&mut self, msg: impl Into<String>) {
        self.notice = Some((msg.into(), Instant::now(), true));
    }

    pub fn forget(&mut self, id: u64) {
        self.selected.remove(&id);
    }

    fn ttl_text(&self) -> String {
        match self.store.ttl_ms {
            None => "They stay until you clear them.".into(),
            Some(ms) => {
                let m = (ms / 60_000).max(1);
                format!("They stay for {m} minute{}.", if m == 1 { "" } else { "s" })
            }
        }
    }

    fn chip_x(&self, i: usize) -> f32 {
        PAD + i as f32 * (CHIP_W + CHIP_GAP) - self.scroll
    }

    fn max_scroll(&self) -> f32 {
        let n = self.store.len() as f32;
        (n * (CHIP_W + CHIP_GAP) - CHIP_GAP - (W - 2.0 * PAD)).max(0.0)
    }

    fn header_buttons(&self) -> [(Hit, &'static str, f32, f32); 2] {
        // Right-aligned text buttons; widths are fixed for the type scale.
        let clear_w = 64.0;
        let hold_w = 104.0;
        [
            (Hit::Hold, "Hold clipboard", W - PAD - clear_w - 6.0 - hold_w, hold_w),
            (Hit::Clear, "Clear all", W - PAD - clear_w, clear_w),
        ]
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if self.drop_target {
            return None;
        }
        for (h, _, bx, bw) in self.header_buttons() {
            // The empty state has its own centred Hold button.
            let visible = !self.store.is_empty();
            if visible && inside(x, y, (bx, HEAD_Y - 4.0, bw, 26.0)) {
                return Some(h);
            }
        }
        if self.store.is_empty() {
            // The empty state centres its own Hold button.
            if inside(x, y, (W * 0.5 - 60.0, ROW_Y + 52.0, 120.0, 28.0)) {
                return Some(Hit::Hold);
            }
            return None;
        }
        if !(PAD - 4.0..W - PAD + 4.0).contains(&x) {
            return None;
        }
        for (i, it) in self.store.items().iter().enumerate() {
            let cx = self.chip_x(i);
            if !inside(x, y, (cx, ROW_Y, CHIP_W, CHIP_H)) {
                continue;
            }
            let tx = cx + (CHIP_W - THUMB) * 0.5;
            if inside(x, y, (tx + THUMB - 10.0, ROW_Y - 4.0, 18.0, 18.0)) {
                return Some(Hit::Close(it.id));
            }
            if inside(x, y, (tx - 8.0, ROW_Y - 4.0, 18.0, 18.0)) {
                return Some(Hit::PinBtn(it.id));
            }
            return Some(Hit::Chip(it.id));
        }
        None
    }

    fn chip_id(h: Option<Hit>) -> Option<u64> {
        match h {
            Some(Hit::Chip(id)) | Some(Hit::Close(id)) | Some(Hit::PinBtn(id)) => Some(id),
            _ => None,
        }
    }

    fn draw_text_button(cx: &mut DrawCx, label: &str, x: f32, w: f32, hover: bool) -> Result<()> {
        let b = &cx.r.brush;
        let l = cx.text.layout(label, Style::Body, w)?;
        let tw = text::width(&l);
        unsafe {
            if hover {
                b.SetColor(&color::SURFACE);
                cx.dc.FillRoundedRectangle(&rr(x, HEAD_Y - 4.0, w, 26.0, 13.0), b);
            }
            b.SetColor(&if hover { color::TEXT } else { color::TEXT_2 });
            cx.dc.DrawTextLayout(v(x + (w - tw) * 0.5, HEAD_Y + 1.0), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }

    fn draw_header(&self, cx: &mut DrawCx) -> Result<()> {
        let b = &cx.r.brush;
        let mut x = PAD;
        if self.show_title {
            let t = cx.text.layout("Tray", Style::Title, 200.0)?;
            unsafe {
                b.SetColor(&color::TEXT);
                cx.dc.DrawTextLayout(v(x, HEAD_Y - 1.0), &t, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            x += text::width(&t) + 8.0;
        }
        if self.show_title && !self.store.is_empty() {
            let n = cx.text.layout(&self.store.len().to_string(), Style::Mono, 60.0)?;
            unsafe {
                b.SetColor(&color::TEXT_2);
                cx.dc.DrawTextLayout(v(x, HEAD_Y + 2.0), &n, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        for (h, label, bx, bw) in self.header_buttons() {
            if self.store.is_empty() {
                continue;
            }
            Self::draw_text_button(cx, label, bx, bw, self.hover == Some(h))?;
        }
        Ok(())
    }

    fn draw_thumb(&self, cx: &mut DrawCx, is_text: bool, thumb: Option<&Art>, x: f32, y: f32) -> Result<()> {
        let b = &cx.r.brush;
        match is_text {
            true => unsafe {
                b.SetColor(&color::SURFACE);
                cx.dc.FillRoundedRectangle(&rr(x, y, THUMB, THUMB, 10.0), b);
                b.SetColor(&color::HAIRLINE);
                cx.dc.DrawRoundedRectangle(&rr(x + 0.5, y + 0.5, THUMB - 1.0, THUMB - 1.0, 10.0), b, 1.0, None);
                b.SetColor(&color::TEXT_2);
                icons::draw(cx.dc, &cx.r.factory, &cx.r.stroke, b, Icon::Text, x + 10.0, y + 10.0, THUMB - 20.0)?;
            },
            false => match thumb {
                // Shell thumbnails keep their aspect ratio; fit them in the square.
                Some(a) if a.w != a.h => {
                    let k = THUMB / a.w.max(a.h) as f32;
                    let (w, h) = (a.w as f32 * k, a.h as f32 * k);
                    draw_fit(cx, a, x + (THUMB - w) * 0.5, y + (THUMB - h) * 0.5, w, h)?;
                }
                Some(a) => draw_art(cx, Some(a), x, y, THUMB, 10.0)?,
                None => draw_art(cx, None, x, y, THUMB, 10.0)?,
            },
        }
        Ok(())
    }

    fn draw_items(&self, cx: &mut DrawCx) -> Result<()> {
        let now_i = Instant::now();
        let now = now_ms();
        let b = &cx.r.brush;
        let dc = cx.dc;
        unsafe {
            dc.PushAxisAlignedClip(&D2D_RECT_F { left: PAD - 6.0, top: ROW_Y - 8.0, right: W - PAD + 6.0, bottom: ROW_Y + CHIP_H + 4.0 }, D2D1_ANTIALIAS_MODE_ALIASED);
        }
        // Chips leaving: shrink and fade where they stood.
        for g in &self.ghosts {
            let k = (now_i.duration_since(g.since).as_secs_f32() / GHOST.as_secs_f32()).clamp(0.0, 1.0);
            let e = 1.0 - (1.0 - k) * (1.0 - k);
            let x = g.x - self.scroll;
            let (tx, ty) = (x + (CHIP_W - THUMB) * 0.5, ROW_Y + 8.0);
            let saved = Self::pose(dc, x, 1.0 - 0.35 * e, 8.0 * e, 1.0 - e);
            unsafe {
                b.SetColor(&color::SURFACE);
                dc.FillRoundedRectangle(&rr(x, ROW_Y - 2.0, CHIP_W, CHIP_H, 14.0), b);
                b.SetColor(&color::HAIRLINE);
                dc.DrawRoundedRectangle(&rr(x + 0.5, ROW_Y - 1.5, CHIP_W - 1.0, CHIP_H - 1.0, 13.5), b, 1.0, None);
            }
            self.draw_thumb(cx, g.is_text, g.thumb.as_deref(), tx, ty)?;
            let l = cx.text.layout(&middle_ellipsis(&g.name, 11), Style::Caption, CHIP_W)?;
            let lw = text::width(&l).min(CHIP_W - 4.0);
            unsafe {
                b.SetColor(&color::TEXT_2);
                dc.DrawTextLayout(v(x + (CHIP_W - lw) * 0.5, ROW_Y + 62.0), &l, b, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            }
            Self::unpose(dc, saved);
        }
        let hover_id = Self::chip_id(self.hover);
        for it in self.store.items() {
            let Some(sl) = self.slots.get(&it.id) else { continue };
            let x = sl.x.pos - self.scroll;
            if x > W || x + CHIP_W < 0.0 {
                continue;
            }
            let hovered = hover_id == Some(it.id);
            let hv = sl.hover.pos.clamp(0.0, 1.0);
            let pop = sl.pop.pos;
            if pop < 0.02 {
                continue;
            }
            let selected = self.selected.contains(&it.id);
            // Pops in with a springy overshoot, rising from below; the cursor lifts it.
            let scale = pop * (1.0 + 0.06 * hv);
            let dy = (1.0 - pop.clamp(0.0, 1.0)) * 18.0 - 3.0 * hv;
            let alpha = smoothstep(0.0, 0.45, pop);
            let saved = Self::pose(dc, x, scale, dy, alpha);
            // A fresh chip glows in the accent colour, then settles.
            let glow = 1.0 - now_i.saturating_duration_since(sl.born).as_secs_f32() / GLOW.as_secs_f32();
            unsafe {
                // Soft shadow, deeper as the chip lifts.
                for (grow, a) in [(3.0f32, 0.10f32), (1.5, 0.14)] {
                    b.SetColor(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: a * (1.0 + hv) });
                    dc.FillRoundedRectangle(&rr(x - grow, ROW_Y - 2.0 - grow + 3.0 + 2.0 * hv, CHIP_W + 2.0 * grow, CHIP_H + 2.0 * grow, 14.0 + grow), b);
                }
                b.SetColor(&color::SURFACE);
                dc.FillRoundedRectangle(&rr(x, ROW_Y - 2.0, CHIP_W, CHIP_H, 14.0), b);
                // A faint sheen across the top of the card.
                b.SetColor(&color::with_alpha(color::TEXT, 0.05));
                dc.FillRoundedRectangle(&rr(x + 1.0, ROW_Y - 1.0, CHIP_W - 2.0, CHIP_H * 0.45, 13.0), b);
                if hv > 0.01 {
                    b.SetColor(&color::with_alpha(color::TEXT, 0.09 * hv));
                    dc.FillRoundedRectangle(&rr(x, ROW_Y - 2.0, CHIP_W, CHIP_H, 14.0), b);
                }
                b.SetColor(&color::HAIRLINE);
                dc.DrawRoundedRectangle(&rr(x + 0.5, ROW_Y - 1.5, CHIP_W - 1.0, CHIP_H - 1.0, 13.5), b, 1.0, None);
                if glow > 0.0 {
                    let g = glow * glow;
                    b.SetColor(&color::with_alpha(color::ACCENT, 0.18 * g));
                    dc.FillRoundedRectangle(&rr(x, ROW_Y - 2.0, CHIP_W, CHIP_H, 14.0), b);
                    b.SetColor(&color::with_alpha(color::ACCENT, 0.9 * g));
                    dc.DrawRoundedRectangle(&rr(x + 0.75, ROW_Y - 1.25, CHIP_W - 1.5, CHIP_H - 1.5, 13.5), b, 1.5, None);
                }
                if selected {
                    b.SetColor(&color::ACCENT);
                    dc.DrawRoundedRectangle(&rr(x + 0.75, ROW_Y - 1.25, CHIP_W - 1.5, CHIP_H - 1.5, 13.5), b, 1.5, None);
                }
            }
            let tx = x + (CHIP_W - THUMB) * 0.5;
            let ty = ROW_Y + 8.0;
            let is_text = matches!(it.payload, Payload::Text(_));
            // The thumbnail sits on its own tile, so dark icons read as icons.
            unsafe {
                b.SetColor(&color::with_alpha(color::TEXT, 0.08));
                dc.FillRoundedRectangle(&rr(tx - 3.0, ty - 3.0, THUMB + 6.0, THUMB + 6.0, 13.0), b);
                b.SetColor(&color::HAIRLINE);
                dc.DrawRoundedRectangle(&rr(tx - 2.5, ty - 2.5, THUMB + 5.0, THUMB + 5.0, 12.5), b, 1.0, None);
            }
            if it.missing {
                unsafe {
                    let layer = D2D1_LAYER_PARAMETERS1 { contentBounds: D2D_RECT_F { left: tx, top: ty, right: tx + THUMB, bottom: ty + THUMB }, opacity: 0.35, ..Default::default() };
                    dc.PushLayer(&layer, None);
                }
                self.draw_thumb(cx, is_text, it.thumb.as_deref(), tx, ty)?;
                unsafe { dc.PopLayer() };
            } else {
                self.draw_thumb(cx, is_text, it.thumb.as_deref(), tx, ty)?;
            }

            // Countdown ring: a hairline track with an accent arc for the time left.
            let (cxr, cyr, r) = (tx + THUMB * 0.5, ty + THUMB * 0.5, THUMB * 0.5 + 4.0);
            if let Some(frac) = self.store.remaining(it, now) {
                unsafe {
                    b.SetColor(&color::HAIRLINE);
                    dc.DrawEllipse(&D2D1_ELLIPSE { point: v(cxr, cyr), radiusX: r, radiusY: r }, b, 1.5, None);
                    if frac > 0.002 {
                        let geo = arc(&cx.r.factory, cxr, cyr, r, frac)?;
                        // Quiet while there's time; accent only when it's about to go.
                        b.SetColor(&if frac < 0.25 { color::ACCENT } else { color::with_alpha(color::TEXT, 0.45) });
                        dc.DrawGeometry(&geo, b, 1.5, &cx.r.stroke);
                    }
                }
            } else if it.pinned {
                unsafe { b.SetColor(&color::ACCENT) };
                icons::draw(dc, &cx.r.factory, &cx.r.stroke, b, Icon::Pin, tx - 8.0, ROW_Y - 3.0, 16.0)?;
            }

            // Hover actions: pin (left) and remove (right) on the thumbnail's corners.
            if hovered {
                for (h, icon, bx) in [(Hit::PinBtn(it.id), Icon::Pin, tx - 8.0), (Hit::Close(it.id), Icon::Close, tx + THUMB - 10.0)] {
                    let on = self.hover == Some(h);
                    unsafe {
                        b.SetColor(&if on { color::TEXT } else { color::SURFACE });
                        dc.FillEllipse(&D2D1_ELLIPSE { point: v(bx + 9.0, ROW_Y + 5.0), radiusX: 9.0, radiusY: 9.0 }, b);
                        b.SetColor(&color::HAIRLINE);
                        dc.DrawEllipse(&D2D1_ELLIPSE { point: v(bx + 9.0, ROW_Y + 5.0), radiusX: 8.5, radiusY: 8.5 }, b, 1.0, None);
                        b.SetColor(&if on { color::BODY } else if icon == Icon::Pin && it.pinned { color::ACCENT } else { color::TEXT });
                    }
                    icons::draw(dc, &cx.r.factory, &cx.r.stroke, b, icon, bx + 2.0, ROW_Y - 2.0, 14.0)?;
                }
            }

            // File-type badge on the tile's corner.
            if let (false, Payload::File { .. }) = (it.missing, &it.payload) {
                if let Some((_, ext)) = it.name.rsplit_once('.') {
                    let ext: String = ext.chars().take(4).collect::<String>().to_uppercase();
                    if !ext.is_empty() {
                        let l = cx.text.layout(&ext, Style::Caption, 40.0)?;
                        let (tw, bh) = (text::width(&l), 13.0);
                        let bw = tw + 8.0;
                        let (bx, by) = (tx + THUMB + 3.0 - bw, ty + THUMB - bh + 4.0);
                        unsafe {
                            b.SetColor(&color::ACCENT);
                            dc.FillRoundedRectangle(&rr(bx, by, bw, bh, bh * 0.5), b);
                            b.SetColor(&color::BODY);
                            dc.DrawTextLayout(v(bx + 4.0, by - 1.5), &l, b, D2D1_DRAW_TEXT_OPTIONS_CLIP);
                        }
                    }
                }
            }

            // Label: middle-truncated name, or "Missing".
            let label = if it.missing {
                "Missing".to_string()
            } else {
                match &it.payload {
                    // Text reads from the start; file names keep their extension.
                    Payload::Text(s) => end_ellipsis(first_line(s), 11),
                    _ => middle_ellipsis(&it.name, 11),
                }
            };
            let l = cx.text.layout(&label, Style::Caption, CHIP_W)?;
            let lw = text::width(&l).min(CHIP_W - 4.0);
            unsafe {
                b.SetColor(&if it.missing { color::ALERT } else if hovered { color::TEXT } else { color::TEXT_2 });
                dc.DrawTextLayout(v(x + (CHIP_W - lw) * 0.5, ROW_Y + 62.0), &l, b, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            }
            Self::unpose(dc, saved);
        }
        unsafe { dc.PopAxisAlignedClip() };
        Ok(())
    }

    /// Scales a chip about its centre, shifts it down by `dy` and fades it to
    /// `alpha`. Returns what `unpose` needs to undo it.
    fn pose(dc: &ID2D1DeviceContext, x: f32, scale: f32, dy: f32, alpha: f32) -> (Matrix3x2, bool) {
        let (cx, cy) = (x + CHIP_W * 0.5, ROW_Y - 2.0 + CHIP_H * 0.5);
        unsafe {
            let mut saved = Matrix3x2::default();
            dc.GetTransform(&mut saved);
            let local = Matrix3x2 { M11: scale, M12: 0.0, M21: 0.0, M22: scale, M31: cx - scale * cx, M32: cy - scale * cy + dy };
            dc.SetTransform(&(local * saved));
            let fade = alpha < 0.99;
            if fade {
                let layer = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: D2D_RECT_F { left: x - 14.0, top: ROW_Y - 14.0, right: x + CHIP_W + 14.0, bottom: ROW_Y + CHIP_H + 14.0 },
                    opacity: alpha.clamp(0.0, 1.0),
                    ..Default::default()
                };
                dc.PushLayer(&layer, None);
            }
            (saved, fade)
        }
    }

    fn unpose(dc: &ID2D1DeviceContext, (saved, fade): (Matrix3x2, bool)) {
        unsafe {
            if fade {
                dc.PopLayer();
            }
            dc.SetTransform(&saved);
        }
    }

    fn draw_empty(&self, cx: &mut DrawCx) -> Result<()> {
        let b = &cx.r.brush;
        let line = format!("Drop files here. {}", self.ttl_text());
        let l = cx.text.layout(&line, Style::Body, W)?;
        let lw = text::width(&l);
        unsafe { b.SetColor(&color::TEXT_2) };
        let bob = 2.5 * (self.clock() * 2.2).sin();
        icons::draw(cx.dc, &cx.r.factory, &cx.r.stroke, b, Icon::Inbox, W * 0.5 - 12.0, ROW_Y - 2.0 + bob, 24.0)?;
        unsafe {
            cx.dc.DrawTextLayout(v((W - lw) * 0.5, ROW_Y + 28.0), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        let hover = self.hover == Some(Hit::Hold);
        let label = cx.text.layout("Hold clipboard", Style::Body, 200.0)?;
        let tw = text::width(&label);
        let (bx, by, bw) = (W * 0.5 - 60.0, ROW_Y + 52.0, 120.0);
        let tw = tw + 18.0; // room for the clipboard glyph
        unsafe {
            b.SetColor(&if hover { color::with_alpha(color::TEXT, 0.12) } else { color::SURFACE });
            cx.dc.FillRoundedRectangle(&rr(bx, by, bw, 28.0, 14.0), b);
            b.SetColor(&color::HAIRLINE);
            cx.dc.DrawRoundedRectangle(&rr(bx + 0.5, by + 0.5, bw - 1.0, 27.0, 13.5), b, 1.0, None);
            b.SetColor(&color::TEXT);
            cx.dc.DrawTextLayout(v(bx + (bw - tw) * 0.5 + 18.0, by + 6.0), &label, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        icons::draw(cx.dc, &cx.r.factory, &cx.r.stroke, b, Icon::Clipboard, bx + (bw - tw) * 0.5 - 2.0, by + 6.0, 16.0)?;
        Ok(())
    }

    fn draw_drop_target(&self, cx: &mut DrawCx) -> Result<()> {
        let b = &cx.r.brush;
        let clk = self.clock();
        // The panel breathes, its dashes march, and rings ripple out of the icon.
        let breath = 0.5 + 0.5 * (clk * 3.0).sin();
        unsafe {
            let props = D2D1_STROKE_STYLE_PROPERTIES1 {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 1.0,
                dashStyle: D2D1_DASH_STYLE_CUSTOM,
                dashOffset: (clk * 1.5) % 3.51,
                transformType: D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
            };
            let dashes = [0.01f32, 3.5];
            let dashed = cx.r.factory.CreateStrokeStyle(&props, Some(&dashes))?;
            let grow = breath * 1.5;
            let (x, y, w, h) = (PAD - grow, 18.0 - grow, W - 2.0 * PAD + 2.0 * grow, H - 36.0 + 2.0 * grow);
            b.SetColor(&color::with_alpha(color::ACCENT, 0.05 + 0.06 * breath));
            cx.dc.FillRoundedRectangle(&rr(x, y, w, h, 18.0), b);
            b.SetColor(&color::ACCENT);
            cx.dc.DrawRoundedRectangle(&rr(x + 1.0, y + 1.0, w - 2.0, h - 2.0, 17.0), b, 2.0, &dashed);
        }
        let t = cx.text.layout("Drop to hold", Style::Title, W)?;
        let s = cx.text.layout(&self.ttl_text(), Style::Body, W)?;
        let (tw, sw) = (text::width(&t), text::width(&s));
        unsafe {
            for phase in [0.0f32, 0.5] {
                let k = (clk * 0.7 + phase) % 1.0;
                let r = 14.0 + k * 22.0;
                b.SetColor(&color::with_alpha(color::ACCENT, 0.3 * (1.0 - k) * (1.0 - k)));
                cx.dc.DrawEllipse(&D2D1_ELLIPSE { point: v(W * 0.5, 55.0), radiusX: r, radiusY: r }, b, 1.5, None);
            }
            b.SetColor(&color::ACCENT);
        }
        let bob = 3.0 * (clk * 4.0).sin();
        icons::draw(cx.dc, &cx.r.factory, &cx.r.stroke, b, Icon::Inbox, W * 0.5 - 13.0, 42.0 + bob, 26.0)?;
        unsafe {
            b.SetColor(&color::TEXT);
            cx.dc.DrawTextLayout(v((W - tw) * 0.5, 76.0), &t, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            b.SetColor(&color::TEXT_2);
            cx.dc.DrawTextLayout(v((W - sw) * 0.5, 100.0), &s, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }

    fn draw_footer(&self, cx: &mut DrawCx) -> Result<()> {
        let (msg, colr) = match &self.notice {
            Some((m, _, alert)) => (m.clone(), if *alert { color::ALERT } else { color::TEXT_2 }),
            None if self.store.is_empty() => return Ok(()),
            None => ("Drag out to use. Ctrl-click to select several.".to_string(), color::with_alpha(color::TEXT, 0.4)),
        };
        let l = cx.text.layout(&msg, Style::Caption, W)?;
        let lw = text::width(&l);
        unsafe {
            cx.r.brush.SetColor(&colr);
            // Centred, clear of the rounded bottom corners.
            cx.dc.DrawTextLayout(v((W - lw) * 0.5, FOOT_Y), &l, &cx.r.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }
}

/// Clockwise arc from 12 o'clock covering `frac` of the circle.
fn arc(factory: &ID2D1Factory1, cx: f32, cy: f32, r: f32, frac: f32) -> Result<ID2D1PathGeometry1> {
    let a = frac.min(0.9999) * std::f32::consts::TAU;
    let end = v(cx + r * a.sin(), cy - r * a.cos());
    unsafe {
        let geo = factory.CreatePathGeometry()?;
        let sink = geo.Open()?;
        sink.BeginFigure(v(cx, cy - r), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: end,
            size: D2D_SIZE_F { width: r, height: r },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: if frac > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
        });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        Ok(geo)
    }
}

/// Draws a non-square bitmap scaled into `w`×`h`.
fn draw_fit(cx: &mut DrawCx, a: &Art, x: f32, y: f32, w: f32, h: f32) -> Result<()> {
    unsafe {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let bmp = cx.dc.CreateBitmap(D2D_SIZE_U { width: a.w, height: a.h }, Some(a.px.as_ptr() as *const _), a.w * 4, &props)?;
        let dest = D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h };
        cx.dc.DrawBitmap(&bmp, Some(&dest), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
    }
    Ok(())
}

impl View for Tray {
    fn size(&self) -> (f32, f32) {
        (W, H)
    }

    fn layers(&self) -> Vec<LayerDef> {
        vec![LayerDef::new(0.0, 0.0, W, H, false)]
    }

    fn draw(&mut self, cx: &mut DrawCx, _i: usize) -> Result<()> {
        self.advance();
        if self.drop_target {
            return self.draw_drop_target(cx);
        }
        self.draw_header(cx)?;
        if self.store.is_empty() {
            self.draw_empty(cx)?;
        }
        if !self.store.is_empty() || !self.ghosts.is_empty() {
            self.draw_items(cx)?;
        }
        self.draw_footer(cx)
    }

    fn mouse(&mut self, ev: Mouse, x: f32, y: f32) -> Resp {
        let mut r = Resp::default();
        let hit = self.hit(x, y);
        match ev {
            Mouse::Move => {
                // Dragging a chip far enough starts an OLE drag-out.
                if let Some((Hit::Chip(id), px, py)) = self.press {
                    if (x - px).abs() > DRAG_SLOP || (y - py).abs() > DRAG_SLOP {
                        self.press = None;
                        let ids: Vec<u64> = if self.selected.contains(&id) {
                            self.selected.iter().copied().collect()
                        } else {
                            vec![id]
                        };
                        r.action = Some(Action::Tray(TrayCmd::DragOut(ids)));
                        r.handled = true;
                        return r;
                    }
                }
                if hit != self.hover {
                    self.hover = hit;
                    r.redraw = ALL;
                }
                r.hand = hit.is_some();
            }
            Mouse::Down => {
                self.press = hit.map(|h| (h, x, y));
                r.handled = hit.is_some();
                r.hand = hit.is_some();
            }
            Mouse::Up => {
                let press = self.press.take();
                r.handled = press.is_some();
                let Some((h, _, _)) = press else { return r };
                if Some(h) != hit {
                    return r;
                }
                r.redraw = ALL;
                let ctrl = crate::sys::key_down(0x11);
                let shift = crate::sys::key_down(0x10);
                r.action = match h {
                    Hit::Hold => Some(Action::Tray(TrayCmd::HoldClipboard)),
                    Hit::Clear => Some(Action::Tray(TrayCmd::ClearAll)),
                    Hit::Close(id) => Some(Action::Tray(TrayCmd::Remove(id))),
                    Hit::PinBtn(id) => Some(Action::Tray(TrayCmd::Pin(id))),
                    Hit::Chip(id) if ctrl => {
                        if !self.selected.remove(&id) {
                            self.selected.insert(id);
                        }
                        None
                    }
                    Hit::Chip(id) if shift => {
                        // Select the range from the last selected chip.
                        let items = self.store.items();
                        let to = items.iter().position(|i| i.id == id);
                        let from = self.selected.iter().next_back().and_then(|s| items.iter().position(|i| i.id == *s));
                        if let (Some(a), Some(b)) = (from, to) {
                            for it in &items[a.min(b)..=a.max(b)] {
                                self.selected.insert(it.id);
                            }
                        } else {
                            self.selected.insert(id);
                        }
                        None
                    }
                    Hit::Chip(id) => {
                        self.selected.clear();
                        // Text and images go straight back to the clipboard.
                        match self.store.get(id).map(|i| &i.payload) {
                            Some(Payload::Text(_)) | Some(Payload::Image { .. }) => {
                                self.notify_ok("Copied to the clipboard.");
                                Some(Action::Tray(TrayCmd::Copy(id)))
                            }
                            _ => {
                                self.selected.insert(id);
                                None
                            }
                        }
                    }
                };
            }
            Mouse::DoubleClick => {
                if let Some(Hit::Chip(id)) = hit {
                    r.handled = true;
                    r.action = Some(Action::Tray(TrayCmd::Open(id)));
                }
            }
            Mouse::RightUp => {
                if let Some(id) = Self::chip_id(hit) {
                    r.handled = true;
                    r.action = Some(Action::Tray(TrayCmd::Menu(id)));
                }
            }
            Mouse::Leave => {
                self.press = None;
                if self.hover.take().is_some() {
                    r.redraw = ALL;
                }
            }
        }
        r
    }

    fn wheel(&mut self, steps: f32) -> Resp {
        let max = self.max_scroll();
        if max <= 0.0 {
            return Resp::default();
        }
        self.scroll = (self.scroll - steps * 60.0).clamp(0.0, max);
        Resp { handled: true, redraw: ALL, ..Default::default() }
    }

    fn tick_ms(&self) -> Option<u32> {
        if self.animating() {
            Some(16)
        } else if self.store.is_empty() {
            // The empty state's icon floats.
            Some(33)
        } else {
            Some(1000)
        }
    }

    fn tick(&mut self) -> Mask {
        if let Some((_, t, _)) = &self.notice {
            if t.elapsed().as_secs() >= 3 {
                self.notice = None;
            }
        }
        // Refresh "Missing" for files moved or deleted since they were dropped,
        // about once a second even when frames run faster.
        if self.last_check.elapsed() < Duration::from_millis(900) {
            return ALL;
        }
        self.last_check = Instant::now();
        let mut ids = Vec::new();
        for it in self.store.items() {
            if let Some(p) = it.payload.path() {
                if p.exists() == it.missing {
                    ids.push(it.id);
                }
            }
        }
        for id in ids {
            if let Some(it) = self.store.get_mut(id) {
                it.missing = !it.missing;
            }
        }
        self.scroll = self.scroll.min(self.max_scroll());
        ALL // countdown rings move every tick
    }
}

impl Tray {
    fn notify_ok(&mut self, msg: &str) {
        self.notice = Some((msg.to_string(), Instant::now(), false));
    }
}
