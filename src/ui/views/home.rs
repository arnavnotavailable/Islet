//! Home view: shown when the notch is opened with no activity. Time and date.

use crate::render::color;
use crate::render::text::Style;
use crate::ui::{DrawCx, LayerDef, View};
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::Vector2;

pub struct Home {
    time: String,
    date: String,
}

impl Home {
    pub fn new() -> Self {
        Home { time: String::new(), date: String::new() }
    }

    /// Refreshes the clock text. Returns true if it changed.
    pub fn update_clock(&mut self) -> bool {
        let (t, d) = crate::sys::clock_strings();
        let changed = t != self.time || d != self.date;
        self.time = t;
        self.date = d;
        changed
    }
}

impl View for Home {
    fn size(&self) -> (f32, f32) {
        crate::ui::PAGE
    }

    fn layers(&self) -> Vec<LayerDef> {
        vec![LayerDef::new(0.0, 0.0, 420.0, 50.0, false), LayerDef::new(0.0, 46.0, 420.0, 30.0, true)]
    }

    fn draw(&mut self, cx: &mut DrawCx, i: usize) -> Result<()> {
        let b = &cx.r.brush;
        let (style, s, colr, y) = match i {
            0 => (Style::MonoLarge, &self.time, color::TEXT, 14.0),
            _ => (Style::Body, &self.date, color::TEXT_2, 50.0),
        };
        let l = cx.text.layout(s, style, 300.0)?;
        unsafe {
            b.SetColor(&colr);
            cx.dc.DrawTextLayout(Vector2 { X: 24.0, Y: y }, &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }
}
