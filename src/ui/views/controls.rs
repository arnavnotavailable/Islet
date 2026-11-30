//! Controls: volume and brightness sliders, then a row of round buttons for
//! radios, dark mode, screenshot, lock, sleep and settings.

use crate::features::system_actions::Radios;
use crate::render::color;
use crate::render::icons::{self, Icon};
use crate::render::text::{self, Style};
use crate::ui::*;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::Vector2;

const W: f32 = 420.0;
const H: f32 = 172.0;
const PAD: f32 = 22.0;
const ROW1: f32 = 26.0;
const ROW2: f32 = 58.0;
const TRACK_X: f32 = 56.0;
const TRACK_W: f32 = 300.0;
const BTN: f32 = 42.0;
const BTN_Y: f32 = 86.0;
const BTN_GAP: f32 = 7.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slider {
    Volume,
    Brightness,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Wifi,
    Bluetooth,
    Dark,
    Snip,
    Lock,
    Sleep,
    Settings,
    Glass,
}

const BUTTONS: [(Button, Icon, &str); 8] = [
    (Button::Wifi, Icon::Wifi, "Wi-Fi"),
    (Button::Bluetooth, Icon::Bluetooth, "Bluetooth"),
    (Button::Dark, Icon::Contrast, "Dark"),
    (Button::Snip, Icon::Snip, "Snip"),
    (Button::Lock, Icon::Lock, "Lock"),
    (Button::Sleep, Icon::Moon, "Sleep"),
    (Button::Glass, Icon::Glass, "Glass"),
    (Button::Settings, Icon::Gear, "Settings"),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Track(Slider),
    Mute,
    Btn(Button),
}

pub enum ControlCmd {
    Volume(f32),
    ToggleMute,
    Brightness(u8),
    Press(Button),
}

pub struct Controls {
    pub volume: Option<(f32, bool)>,
    pub brightness: Option<u8>,
    pub radios: Radios,
    pub dark: bool,
    pub glass: bool,
    hover: Option<Hit>,
    press: Option<Hit>,
    drag: Option<Slider>,
}

fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn rr(x: f32, y: f32, w: f32, h: f32, r: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: r, radiusY: r }
}

fn btn_x(i: usize) -> f32 {
    let total = BUTTONS.len() as f32 * BTN + (BUTTONS.len() - 1) as f32 * BTN_GAP;
    (W - total) * 0.5 + i as f32 * (BTN + BTN_GAP)
}

impl Controls {
    pub fn new() -> Self {
        Controls { volume: None, brightness: None, radios: Radios::default(), dark: false, glass: false, hover: None, press: None, drag: None }
    }

    fn row_y(s: Slider) -> f32 {
        match s {
            Slider::Volume => ROW1,
            Slider::Brightness => ROW2,
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        for s in [Slider::Volume, Slider::Brightness] {
            let cy = Self::row_y(s);
            if (y - cy).abs() < 13.0 {
                if s == Slider::Volume && (PAD - 4.0..PAD + 24.0).contains(&x) {
                    return Some(Hit::Mute);
                }
                let available = match s {
                    Slider::Volume => self.volume.is_some(),
                    Slider::Brightness => self.brightness.is_some(),
                };
                if available && (TRACK_X - 6.0..TRACK_X + TRACK_W + 6.0).contains(&x) {
                    return Some(Hit::Track(s));
                }
            }
        }
        if (BTN_Y..BTN_Y + BTN).contains(&y) {
            for (i, (b, _, _)) in BUTTONS.iter().enumerate() {
                let bx = btn_x(i);
                if (bx..bx + BTN).contains(&x) && self.enabled(*b) {
                    return Some(Hit::Btn(*b));
                }
            }
        }
        None
    }

    fn enabled(&self, b: Button) -> bool {
        match b {
            Button::Wifi => self.radios.wifi.is_some(),
            Button::Bluetooth => self.radios.bluetooth.is_some(),
            _ => true,
        }
    }

    fn active(&self, b: Button) -> bool {
        match b {
            Button::Wifi => self.radios.wifi == Some(true),
            Button::Bluetooth => self.radios.bluetooth == Some(true),
            Button::Dark => self.dark,
            Button::Glass => self.glass,
            _ => false,
        }
    }

    fn frac_at(x: f32) -> f32 {
        ((x - TRACK_X) / TRACK_W).clamp(0.0, 1.0)
    }

    fn apply_drag(&mut self, s: Slider, x: f32) -> ControlCmd {
        let f = Self::frac_at(x);
        match s {
            Slider::Volume => {
                self.volume = Some((f, false));
                ControlCmd::Volume(f)
            }
            Slider::Brightness => {
                let b = (f * 100.0).round() as u8;
                self.brightness = Some(b);
                ControlCmd::Brightness(b)
            }
        }
    }

    fn draw_slider(&self, cx: &mut DrawCx, s: Slider) -> Result<()> {
        let b = &cx.r.brush;
        let cy = Self::row_y(s);
        let (icon, value) = match s {
            Slider::Volume => {
                let (lvl, muted) = self.volume.unwrap_or((0.0, false));
                (if muted || lvl == 0.0 { Icon::Mute } else { Icon::Speaker }, self.volume.map(|(l, m)| if m { 0.0 } else { l }))
            }
            Slider::Brightness => (Icon::Sun, self.brightness.map(|b| b as f32 / 100.0)),
        };
        let hover_icon = s == Slider::Volume && self.hover == Some(Hit::Mute);
        unsafe { b.SetColor(&if hover_icon { color::TEXT } else { color::TEXT_2 }) };
        icons::draw(cx.dc, &cx.r.factory, &cx.r.stroke, b, icon, PAD, cy - 10.0, 20.0)?;
        let Some(f) = value else {
            let msg = match s {
                Slider::Volume => "No output device.",
                Slider::Brightness => "This display doesn't report brightness.",
            };
            let l = cx.text.layout(msg, Style::Body, 320.0)?;
            unsafe {
                b.SetColor(&color::with_alpha(color::TEXT, 0.4));
                cx.dc.DrawTextLayout(v(TRACK_X, cy - 8.0), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            return Ok(());
        };
        let active = self.drag == Some(s) || self.hover == Some(Hit::Track(s));
        unsafe {
            b.SetColor(&color::with_alpha(color::TEXT, 0.12));
            cx.dc.FillRoundedRectangle(&rr(TRACK_X, cy - 3.0, TRACK_W, 6.0, 3.0), b);
            let fw = (TRACK_W * f).max(6.0);
            b.SetColor(&color::ACCENT);
            cx.dc.FillRoundedRectangle(&rr(TRACK_X, cy - 3.0, fw, 6.0, 3.0), b);
            if active {
                b.SetColor(&color::TEXT);
                let e = D2D1_ELLIPSE { point: v(TRACK_X + TRACK_W * f, cy), radiusX: 7.0, radiusY: 7.0 };
                cx.dc.FillEllipse(&e, b);
            }
        }
        let l = cx.text.layout(&format!("{}%", (f * 100.0).round()), Style::Mono, 60.0)?;
        unsafe {
            b.SetColor(&color::TEXT_2);
            cx.dc.DrawTextLayout(v(W - PAD - text::width(&l), cy - 7.5), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }
}

impl View for Controls {
    fn size(&self) -> (f32, f32) {
        (W, H)
    }

    fn layers(&self) -> Vec<LayerDef> {
        vec![LayerDef::new(0.0, 0.0, W, ROW2 + 16.0, false), LayerDef::new(0.0, BTN_Y - 4.0, W, H - BTN_Y + 4.0, true)]
    }

    fn draw(&mut self, cx: &mut DrawCx, i: usize) -> Result<()> {
        if i == 0 {
            self.draw_slider(cx, Slider::Volume)?;
            return self.draw_slider(cx, Slider::Brightness);
        }
        let b = &cx.r.brush;
        for (n, (btn, icon, label)) in BUTTONS.iter().enumerate() {
            let x = btn_x(n);
            let (en, on) = (self.enabled(*btn), self.active(*btn));
            let hover = self.hover == Some(Hit::Btn(*btn));
            unsafe {
                b.SetColor(&if on {
                    color::with_alpha(color::ACCENT, if hover { 0.28 } else { 0.18 })
                } else if hover {
                    color::with_alpha(color::TEXT, 0.12)
                } else {
                    color::SURFACE
                });
                let c = D2D1_ELLIPSE { point: v(x + BTN * 0.5, BTN_Y + BTN * 0.5), radiusX: BTN * 0.5, radiusY: BTN * 0.5 };
                cx.dc.FillEllipse(&c, b);
                b.SetColor(&color::HAIRLINE);
                let c2 = D2D1_ELLIPSE { point: c.point, radiusX: BTN * 0.5 - 0.5, radiusY: BTN * 0.5 - 0.5 };
                cx.dc.DrawEllipse(&c2, b, 1.0, None);
                b.SetColor(&if !en {
                    color::with_alpha(color::TEXT, 0.25)
                } else if on {
                    color::ACCENT
                } else {
                    color::TEXT
                });
            }
            icons::draw(cx.dc, &cx.r.factory, &cx.r.stroke, b, *icon, x + (BTN - 20.0) * 0.5, BTN_Y + (BTN - 20.0) * 0.5, 20.0)?;
            let l = cx.text.layout(label, Style::Caption, 80.0)?;
            let lw = text::width(&l);
            unsafe {
                b.SetColor(&if hover { color::TEXT } else { color::TEXT_2 });
                cx.dc.DrawTextLayout(v(x + (BTN - lw) * 0.5, BTN_Y + BTN + 5.0), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Ok(())
    }

    fn mouse(&mut self, ev: Mouse, x: f32, y: f32) -> Resp {
        let mut r = Resp::default();
        let hit = self.hit(x, y);
        match ev {
            Mouse::Move => {
                if let Some(s) = self.drag {
                    let cmd = self.apply_drag(s, x);
                    if s == Slider::Volume {
                        r.action = Some(Action::Control(cmd));
                    }
                    r.redraw = 1;
                    r.handled = true;
                    r.hand = true;
                    return r;
                }
                if hit != self.hover {
                    let old = self.hover;
                    self.hover = hit;
                    for h in [old, hit] {
                        r.redraw |= match h {
                            Some(Hit::Btn(_)) => 2,
                            Some(_) => 1,
                            None => 0,
                        };
                    }
                }
                r.hand = hit.is_some();
            }
            Mouse::Down => {
                self.press = hit;
                if let Some(Hit::Track(s)) = hit {
                    self.drag = Some(s);
                    r.capture = Some(true);
                    let cmd = self.apply_drag(s, x);
                    if s == Slider::Volume {
                        r.action = Some(Action::Control(cmd));
                    }
                    r.redraw = 1;
                }
                r.handled = hit.is_some();
            }
            Mouse::Up => {
                let press = self.press.take();
                r.handled = press.is_some();
                if let Some(s) = self.drag.take() {
                    r.capture = Some(false);
                    r.redraw = 1;
                    // Brightness commits on release; WMI is too slow to call per move.
                    if s == Slider::Brightness {
                        r.action = self.brightness.map(|b| Action::Control(ControlCmd::Brightness(b)));
                    }
                    return r;
                }
                if press.is_some() && press == hit {
                    r.action = match hit.unwrap() {
                        Hit::Mute => {
                            if let Some((l, m)) = self.volume {
                                self.volume = Some((l, !m));
                            }
                            r.redraw = 1;
                            Some(Action::Control(ControlCmd::ToggleMute))
                        }
                        Hit::Btn(b) => {
                            if b == Button::Glass {
                                self.glass = !self.glass;
                                r.redraw = 2;
                            }
                            if b == Button::Dark {
                                self.dark = !self.dark;
                                r.redraw = 2;
                            }
                            Some(Action::Control(ControlCmd::Press(b)))
                        }
                        Hit::Track(_) => None,
                    };
                }
            }
            Mouse::Leave => {
                if self.drag.is_none() && self.hover.take().is_some() {
                    r.redraw = 3;
                }
            }
            Mouse::DoubleClick | Mouse::RightUp => {}
        }
        r
    }

    fn wheel(&mut self, steps: f32) -> Resp {
        let (l, _) = self.volume.unwrap_or((0.0, false));
        let next = (l + steps * 0.04).clamp(0.0, 1.0);
        self.volume = Some((next, false));
        Resp { handled: true, redraw: 1, action: Some(Action::Control(ControlCmd::Volume(next))), ..Default::default() }
    }
}
