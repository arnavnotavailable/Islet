//! Clipboard history: search, a scrollable list, pin and delete on hover,
//! click to copy back.

use crate::features::clipboard::{ago, ClipData, History};
use crate::render::color;
use crate::render::icons::{self, Icon};
use crate::render::text::{self, Style};
use crate::ui::views::player::draw_art;
use crate::ui::views::tray::now_ms;
use crate::ui::*;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::Vector2;

const W: f32 = 420.0;
const H: f32 = 172.0;
const PAD: f32 = 22.0;
const TOP: f32 = 12.0;
const FIELD_W: f32 = 320.0;
const FIELD_H: f32 = 28.0;
const LIST_Y: f32 = 50.0;
const ROW: f32 = 28.0;
const ROWS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Search,
    Clear,
    Row(u64),
    Pin(u64),
    Remove(u64),
}

pub enum ClipCmd {
    Copy(u64),
    Pin(u64),
    Remove(u64),
    Clear,
    /// Start typing in the search field (the notch takes keyboard focus).
    Search,
}

pub struct ClipView {
    pub history: History,
    pub query: String,
    pub typing: bool,
    hover: Option<Hit>,
    press: Option<Hit>,
    scroll: usize,
}

fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn rr(x: f32, y: f32, w: f32, h: f32, r: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: r, radiusY: r }
}

impl ClipView {
    pub fn new() -> Self {
        ClipView { history: History::default(), query: String::new(), typing: false, hover: None, press: None, scroll: 0 }
    }

    pub fn reset_scroll(&mut self) {
        self.scroll = 0;
    }

    /// Ids currently listed, in order (after search and scroll).
    fn visible(&self) -> Vec<u64> {
        self.history.filtered(&self.query).iter().skip(self.scroll).take(ROWS).map(|c| c.id).collect()
    }

    pub fn first_match(&self) -> Option<u64> {
        self.history.filtered(&self.query).first().map(|c| c.id)
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if (TOP..TOP + FIELD_H).contains(&y) {
            if (PAD..PAD + FIELD_W).contains(&x) {
                return Some(Hit::Search);
            }
            if (W - PAD - 64.0..W - PAD).contains(&x) && !self.history.items().is_empty() {
                return Some(Hit::Clear);
            }
            return None;
        }
        if y < LIST_Y || !(PAD - 8.0..W - PAD + 8.0).contains(&x) {
            return None;
        }
        let i = ((y - LIST_Y) / ROW) as usize;
        let id = *self.visible().get(i)?;
        if x > W - PAD - 52.0 && x < W - PAD - 28.0 {
            return Some(Hit::Pin(id));
        }
        if x >= W - PAD - 28.0 {
            return Some(Hit::Remove(id));
        }
        Some(Hit::Row(id))
    }

    fn row_id(h: Option<Hit>) -> Option<u64> {
        match h {
            Some(Hit::Row(id)) | Some(Hit::Pin(id)) | Some(Hit::Remove(id)) => Some(id),
            _ => None,
        }
    }
}

impl View for ClipView {
    fn size(&self) -> (f32, f32) {
        (W, H)
    }

    fn layers(&self) -> Vec<LayerDef> {
        vec![LayerDef::new(0.0, 0.0, W, H, false)]
    }

    fn draw(&mut self, cx: &mut DrawCx, _i: usize) -> Result<()> {
        let b = &cx.r.brush;
        let dc = cx.dc;
        // Search field.
        unsafe {
            b.SetColor(&color::SURFACE);
            dc.FillRoundedRectangle(&rr(PAD, TOP, FIELD_W, FIELD_H, FIELD_H * 0.5), b);
            b.SetColor(&if self.typing { color::with_alpha(color::ACCENT, 0.7) } else if self.hover == Some(Hit::Search) { color::with_alpha(color::TEXT, 0.18) } else { color::HAIRLINE });
            dc.DrawRoundedRectangle(&rr(PAD + 0.5, TOP + 0.5, FIELD_W - 1.0, FIELD_H - 1.0, FIELD_H * 0.5), b, 1.0, None);
            b.SetColor(&color::TEXT_2);
        }
        icons::draw(dc, &cx.r.factory, &cx.r.stroke, b, Icon::Search, PAD + 9.0, TOP + 6.0, 16.0)?;
        let (label, c) = if self.query.is_empty() { ("Search", color::with_alpha(color::TEXT, 0.4)) } else { (self.query.as_str(), color::TEXT) };
        let l = cx.text.layout_trimmed(label, Style::Body, FIELD_W - 50.0)?;
        let lw = if self.query.is_empty() { 0.0 } else { text::width(&l) };
        unsafe {
            b.SetColor(&c);
            dc.DrawTextLayout(v(PAD + 32.0, TOP + 6.5), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            if self.typing {
                // Static caret: no blink timer.
                b.SetColor(&color::ACCENT);
                let x = PAD + 33.0 + lw.min(FIELD_W - 50.0);
                dc.FillRectangle(&D2D_RECT_F { left: x, top: TOP + 7.0, right: x + 1.5, bottom: TOP + FIELD_H - 7.0 }, b);
            }
        }
        if !self.history.items().is_empty() {
            let hover = self.hover == Some(Hit::Clear);
            let l = cx.text.layout("Clear", Style::Body, 64.0)?;
            let lw = text::width(&l);
            unsafe {
                if hover {
                    b.SetColor(&color::SURFACE);
                    dc.FillRoundedRectangle(&rr(W - PAD - 64.0, TOP, 64.0, FIELD_H, FIELD_H * 0.5), b);
                }
                b.SetColor(&if hover { color::TEXT } else { color::TEXT_2 });
                dc.DrawTextLayout(v(W - PAD - 32.0 - lw * 0.5, TOP + 6.5), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }

        let list = self.history.filtered(&self.query);
        if list.is_empty() {
            let msg = if self.history.items().is_empty() {
                "Copy something and it shows up here.".to_string()
            } else {
                format!("Nothing matches \u{201c}{}\u{201d}.", self.query)
            };
            let l = cx.text.layout(&msg, Style::Body, W)?;
            unsafe {
                b.SetColor(&color::TEXT_2);
                dc.DrawTextLayout(v((W - text::width(&l)) * 0.5, LIST_Y + 40.0), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            return Ok(());
        }
        let now = now_ms();
        let hover_id = Self::row_id(self.hover);
        let rows: Vec<_> = list.iter().skip(self.scroll).take(ROWS).map(|c| (*c).clone()).collect();
        for (i, c) in rows.iter().enumerate() {
            let y = LIST_Y + i as f32 * ROW;
            let hovered = hover_id == Some(c.id);
            unsafe {
                if hovered {
                    b.SetColor(&color::SURFACE);
                    dc.FillRoundedRectangle(&rr(PAD - 8.0, y, W - 2.0 * PAD + 16.0, ROW - 2.0, 10.0), b);
                }
            }
            let mut tx = PAD;
            let label = match &c.data {
                ClipData::Text(s) => s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string(),
                ClipData::Image { w, h, thumb, .. } => {
                    draw_art(cx, thumb.as_deref(), PAD, y + 3.0, 20.0, 5.0)?;
                    tx += 28.0;
                    format!("Image \u{00b7} {w} \u{00d7} {h}")
                }
            };
            let l = cx.text.layout_trimmed(&label, Style::Body, W - 2.0 * PAD - (tx - PAD) - 64.0)?;
            unsafe {
                b.SetColor(&color::TEXT);
                dc.DrawTextLayout(v(tx, y + 5.5), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            if hovered {
                for (h, icon, x) in [(Hit::Pin(c.id), Icon::Pin, W - PAD - 48.0), (Hit::Remove(c.id), Icon::Close, W - PAD - 22.0)] {
                    unsafe {
                        b.SetColor(&if self.hover == Some(h) { color::TEXT } else if icon == Icon::Pin && c.pinned { color::ACCENT } else { color::TEXT_2 });
                    }
                    icons::draw(dc, &cx.r.factory, &cx.r.stroke, b, icon, x, y + 4.0, 18.0)?;
                }
            } else {
                let t = cx.text.layout(&ago(now.saturating_sub(c.at)), Style::Caption, 60.0)?;
                let tw = text::width(&t);
                unsafe {
                    b.SetColor(&color::TEXT_2);
                    dc.DrawTextLayout(v(W - PAD - tw, y + 7.0), &t, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                    b.SetColor(&color::ACCENT);
                }
                if c.pinned {
                    icons::draw(dc, &cx.r.factory, &cx.r.stroke, b, Icon::Pin, W - PAD - tw - 20.0, y + 6.0, 14.0)?;
                }
            }
        }
        Ok(())
    }

    fn mouse(&mut self, ev: Mouse, x: f32, y: f32) -> Resp {
        let mut r = Resp::default();
        let hit = self.hit(x, y);
        match ev {
            Mouse::Move => {
                if hit != self.hover {
                    self.hover = hit;
                    r.redraw = ALL;
                }
                r.hand = hit.is_some();
            }
            Mouse::Down => {
                self.press = hit;
                r.handled = hit.is_some();
            }
            Mouse::Up => {
                let p = self.press.take();
                r.handled = p.is_some();
                if p.is_some() && p == hit {
                    r.redraw = ALL;
                    r.action = Some(Action::Clip(match hit.unwrap() {
                        Hit::Search => ClipCmd::Search,
                        Hit::Clear => ClipCmd::Clear,
                        Hit::Row(id) => ClipCmd::Copy(id),
                        Hit::Pin(id) => ClipCmd::Pin(id),
                        Hit::Remove(id) => ClipCmd::Remove(id),
                    }));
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
        let n = self.history.filtered(&self.query).len();
        let max = n.saturating_sub(ROWS);
        let next = (self.scroll as i32 - steps.round() as i32).clamp(0, max as i32) as usize;
        let changed = next != self.scroll;
        self.scroll = next;
        Resp { handled: true, redraw: if changed { ALL } else { 0 }, ..Default::default() }
    }

    fn tick_ms(&self) -> Option<u32> {
        // "4 m" labels age; once a minute is plenty.
        (!self.history.items().is_empty()).then_some(60_000)
    }

    fn tick(&mut self) -> Mask {
        ALL
    }
}
