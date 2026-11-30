//! Which apps are using the camera and microphone right now.

use crate::features::privacy::Usage;
use crate::render::color;
use crate::render::icons::{self, Icon};
use crate::render::text::{self, Style};
use crate::ui::views::alert::{AlertAction, AlertKey};
use crate::ui::*;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::Vector2;

const W: f32 = 420.0;
const PAD: f32 = 22.0;
const TOP: f32 = 18.0;
const ROW_H: f32 = 30.0;

pub struct PrivacyView {
    pub usage: Usage,
    pub show_title: bool,
    hover: bool,
    press: bool,
}

impl PrivacyView {
    pub fn new() -> Self {
        PrivacyView { usage: Usage::default(), show_title: true, hover: false, press: false }
    }

    fn rows(&self) -> Vec<(Icon, &str, &'static str, D2D1_COLOR_F)> {
        let mut v = Vec::new();
        for a in &self.usage.cam {
            v.push((Icon::Camera, a.as_str(), "Camera", color::OK));
        }
        for a in &self.usage.mic {
            v.push((Icon::Mic, a.as_str(), "Microphone", color::ACCENT));
        }
        v
    }

    fn list_top(&self) -> f32 {
        if self.show_title {
            TOP + 30.0
        } else {
            TOP
        }
    }

    fn button(&self) -> (f32, f32, f32, f32) {
        let (_, h) = self.size();
        (W - PAD - 124.0, h - 40.0, 124.0, 26.0)
    }
}

impl View for PrivacyView {
    fn size(&self) -> (f32, f32) {
        crate::ui::PAGE
    }

    fn layers(&self) -> Vec<LayerDef> {
        let (w, h) = self.size();
        vec![LayerDef::new(0.0, 0.0, w, h, false)]
    }

    fn draw(&mut self, cx: &mut DrawCx, _i: usize) -> Result<()> {
        let b = &cx.r.brush;
        let dc = cx.dc;
        if self.show_title {
            let t = cx.text.layout("In use", Style::Title, 200.0)?;
            unsafe {
                b.SetColor(&color::TEXT);
                dc.DrawTextLayout(Vector2 { X: PAD, Y: TOP }, &t, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        let rows = self.rows();
        if rows.is_empty() {
            let l = cx.text.layout("Nothing is using the camera or microphone.", Style::Body, W)?;
            unsafe {
                b.SetColor(&color::TEXT_2);
                dc.DrawTextLayout(Vector2 { X: PAD, Y: self.list_top() + 6.0 }, &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        for (i, (icon, app, what, c)) in rows.iter().take(4).enumerate() {
            let y = self.list_top() + i as f32 * ROW_H;
            unsafe { b.SetColor(c) };
            icons::draw(dc, &cx.r.factory, &cx.r.stroke, b, *icon, PAD, y + 4.0, 20.0)?;
            let name = cx.text.layout_trimmed(app, Style::Body, 240.0)?;
            let kind = cx.text.layout(what, Style::Body, 160.0)?;
            unsafe {
                b.SetColor(&color::TEXT);
                dc.DrawTextLayout(Vector2 { X: PAD + 32.0, Y: y + 6.0 }, &name, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                b.SetColor(&color::TEXT_2);
                dc.DrawTextLayout(Vector2 { X: W - PAD - text::width(&kind), Y: y + 6.0 }, &kind, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        let (bx, by, bw, bh) = self.button();
        let l = cx.text.layout("Privacy settings", Style::Body, bw)?;
        let lw = text::width(&l);
        unsafe {
            b.SetColor(&if self.hover { color::with_alpha(color::TEXT, 0.14) } else { color::SURFACE });
            let r = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: bx, top: by, right: bx + bw, bottom: by + bh }, radiusX: bh * 0.5, radiusY: bh * 0.5 };
            dc.FillRoundedRectangle(&r, b);
            b.SetColor(&color::TEXT);
            dc.DrawTextLayout(Vector2 { X: bx + (bw - lw) * 0.5, Y: by + 5.5 }, &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }

    fn mouse(&mut self, ev: Mouse, x: f32, y: f32) -> Resp {
        let (bx, by, bw, bh) = self.button();
        let on = x >= bx && x < bx + bw && y >= by && y < by + bh;
        let mut r = Resp { hand: on, ..Default::default() };
        match ev {
            Mouse::Move | Mouse::Leave => {
                let on = on && ev == Mouse::Move;
                if on != self.hover {
                    self.hover = on;
                    r.redraw = ALL;
                }
            }
            Mouse::Down => {
                self.press = on;
                r.handled = on;
            }
            Mouse::Up => {
                r.handled = self.press;
                if std::mem::take(&mut self.press) && on {
                    let key = if self.usage.cam.is_empty() { AlertKey::Mic } else { AlertKey::Camera };
                    r.action = Some(Action::Alert(key, AlertAction::PrivacySettings));
                }
            }
            _ => {}
        }
        r
    }
}
