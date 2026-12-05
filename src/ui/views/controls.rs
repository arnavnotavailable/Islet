//! Controls: volume and brightness sliders, then a row of round buttons for
//! radios, dark mode, screenshot, lock, sleep and settings — plus an in-notch
//! Settings menu and Islet toggle panel.

use crate::core::config::{Config, Trigger};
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

const LIST_Y: f32 = 48.0;
const LIST_ROW_H: f32 = 28.0;
const MAX_VISIBLE: usize = 4;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    Closed,
    Menu,
    Islet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    Style,
    Popups,
    General,
}

const TABS: [(SettingsTab, &str, f32, f32); 3] = [
    (SettingsTab::Style, "Style", 200.0, 54.0),
    (SettingsTab::Popups, "Popups", 260.0, 64.0),
    (SettingsTab::General, "General", 330.0, 68.0),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKey {
    AlbumTint,
    GooglyEyes,
    Glass,
    HideSystemOsd,
    AlertVolume,
    AlertBrightness,
    AlertCapsLock,
    AlertOutput,
    AlertNetwork,
    AutoHide,
    HideFullscreen,
    Autostart,
    HoverExpand,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SettingsState {
    pub album_tint: bool,
    pub googly_eyes: bool,
    pub glass: bool,
    pub hide_system_osd: bool,
    pub alert_volume: bool,
    pub alert_brightness: bool,
    pub alert_caps_lock: bool,
    pub alert_output: bool,
    pub alert_network: bool,
    pub auto_hide: bool,
    pub hide_fullscreen: bool,
    pub autostart: bool,
    pub hover_expand: bool,
}

impl SettingsState {
    pub fn from_config(cfg: &Config) -> Self {
        SettingsState {
            album_tint: cfg.album_tint,
            googly_eyes: cfg.googly_eyes,
            glass: cfg.glass,
            hide_system_osd: cfg.alerts.hide_system_osd,
            alert_volume: cfg.alerts.volume,
            alert_brightness: cfg.alerts.brightness,
            alert_caps_lock: cfg.alerts.caps_lock,
            alert_output: cfg.alerts.output_device,
            alert_network: cfg.alerts.network,
            auto_hide: cfg.auto_hide,
            hide_fullscreen: cfg.hide_fullscreen,
            autostart: cfg.autostart,
            hover_expand: cfg.expand_trigger == Trigger::Hover,
        }
    }

    pub fn get(&self, k: SettingKey) -> bool {
        match k {
            SettingKey::AlbumTint => self.album_tint,
            SettingKey::GooglyEyes => self.googly_eyes,
            SettingKey::Glass => self.glass,
            SettingKey::HideSystemOsd => self.hide_system_osd,
            SettingKey::AlertVolume => self.alert_volume,
            SettingKey::AlertBrightness => self.alert_brightness,
            SettingKey::AlertCapsLock => self.alert_caps_lock,
            SettingKey::AlertOutput => self.alert_output,
            SettingKey::AlertNetwork => self.alert_network,
            SettingKey::AutoHide => self.auto_hide,
            SettingKey::HideFullscreen => self.hide_fullscreen,
            SettingKey::Autostart => self.autostart,
            SettingKey::HoverExpand => self.hover_expand,
        }
    }

    pub fn toggle(&mut self, k: SettingKey) -> bool {
        let slot = match k {
            SettingKey::AlbumTint => &mut self.album_tint,
            SettingKey::GooglyEyes => &mut self.googly_eyes,
            SettingKey::Glass => &mut self.glass,
            SettingKey::HideSystemOsd => &mut self.hide_system_osd,
            SettingKey::AlertVolume => &mut self.alert_volume,
            SettingKey::AlertBrightness => &mut self.alert_brightness,
            SettingKey::AlertCapsLock => &mut self.alert_caps_lock,
            SettingKey::AlertOutput => &mut self.alert_output,
            SettingKey::AlertNetwork => &mut self.alert_network,
            SettingKey::AutoHide => &mut self.auto_hide,
            SettingKey::HideFullscreen => &mut self.hide_fullscreen,
            SettingKey::Autostart => &mut self.autostart,
            SettingKey::HoverExpand => &mut self.hover_expand,
        };
        *slot = !*slot;
        *slot
    }
}

struct SettingItem {
    key: SettingKey,
    label: &'static str,
    hint: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Track(Slider),
    Mute,
    Btn(Button),
    SettingsBack,
    CardIslet,
    CardSystem,
    SettingsTab(SettingsTab),
    SettingRow(SettingKey),
    ScrollTrack(bool),
}

pub enum ControlCmd {
    Volume(f32),
    ToggleMute,
    Brightness(u8),
    Press(Button),
    OpenSystemSettings,
    ToggleSetting(SettingKey),
}

pub struct Controls {
    pub volume: Option<(f32, bool)>,
    pub brightness: Option<u8>,
    pub radios: Radios,
    pub dark: bool,
    pub glass: bool,
    pub settings: SettingsState,
    settings_page: SettingsPage,
    settings_tab: SettingsTab,
    settings_scroll: usize,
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
        Controls {
            volume: None,
            brightness: None,
            radios: Radios::default(),
            dark: false,
            glass: false,
            settings: SettingsState::default(),
            settings_page: SettingsPage::Closed,
            settings_tab: SettingsTab::Style,
            settings_scroll: 0,
            hover: None,
            press: None,
            drag: None,
        }
    }

    pub fn sync_settings(&mut self, cfg: &Config) {
        self.glass = cfg.glass;
        self.settings = SettingsState::from_config(cfg);
    }

    pub fn in_settings(&self) -> bool {
        self.settings_page != SettingsPage::Closed
    }

    pub fn open_islet_settings(&mut self) {
        self.settings_page = SettingsPage::Islet;
        self.settings_scroll = 0;
        self.hover = None;
        self.press = None;
        self.drag = None;
    }

    pub fn close_settings(&mut self) -> bool {
        if self.settings_page != SettingsPage::Closed {
            self.settings_page = SettingsPage::Closed;
            self.hover = None;
            self.press = None;
            self.drag = None;
            true
        } else {
            false
        }
    }

    fn islet_items(&self) -> Vec<SettingItem> {
        match self.settings_tab {
            SettingsTab::Style => vec![
                SettingItem {
                    key: SettingKey::AlbumTint,
                    label: "Album tint",
                    hint: self.settings.glass.then_some("off while Glass is on"),
                },
                SettingItem { key: SettingKey::GooglyEyes, label: "Googly eyes", hint: None },
                SettingItem { key: SettingKey::Glass, label: "Frosted glass", hint: None },
            ],
            SettingsTab::Popups => vec![
                SettingItem {
                    key: SettingKey::HideSystemOsd,
                    label: "Hide Windows popups",
                    hint: Some("volume & brightness"),
                },
                SettingItem { key: SettingKey::AlertVolume, label: "Volume pill", hint: None },
                SettingItem { key: SettingKey::AlertBrightness, label: "Brightness pill", hint: None },
                SettingItem { key: SettingKey::AlertCapsLock, label: "Caps Lock pill", hint: None },
                SettingItem { key: SettingKey::AlertOutput, label: "Audio output pill", hint: None },
                SettingItem { key: SettingKey::AlertNetwork, label: "Network pill", hint: None },
            ],
            SettingsTab::General => vec![
                SettingItem { key: SettingKey::AutoHide, label: "Auto-hide notch", hint: None },
                SettingItem { key: SettingKey::HideFullscreen, label: "Hide in fullscreen", hint: None },
                SettingItem { key: SettingKey::Autostart, label: "Launch at startup", hint: None },
                SettingItem {
                    key: SettingKey::HoverExpand,
                    label: "Hover to open",
                    hint: (!self.settings.hover_expand).then_some("off = click only"),
                },
            ],
        }
    }

    fn row_y(s: Slider) -> f32 {
        match s {
            Slider::Volume => ROW1,
            Slider::Brightness => ROW2,
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        match self.settings_page {
            SettingsPage::Menu => {
                if (16.0..140.0).contains(&x) && (10.0..42.0).contains(&y) {
                    return Some(Hit::SettingsBack);
                }
                if (54.0..150.0).contains(&y) {
                    if (22.0..204.0).contains(&x) {
                        return Some(Hit::CardIslet);
                    }
                    if (216.0..398.0).contains(&x) {
                        return Some(Hit::CardSystem);
                    }
                }
                return None;
            }
            SettingsPage::Islet => {
                if (16.0..108.0).contains(&x) && (10.0..40.0).contains(&y) {
                    return Some(Hit::SettingsBack);
                }
                if (14.0..38.0).contains(&y) {
                    for (tab, _, tx, tw) in TABS {
                        if (tx..tx + tw).contains(&x) {
                            return Some(Hit::SettingsTab(tab));
                        }
                    }
                }
                let items = self.islet_items();
                if items.len() > MAX_VISIBLE && (400.0..414.0).contains(&x) && (LIST_Y..LIST_Y + LIST_ROW_H * MAX_VISIBLE as f32).contains(&y) {
                    let mid = LIST_Y + LIST_ROW_H * (MAX_VISIBLE as f32 * 0.5);
                    return Some(Hit::ScrollTrack(y >= mid));
                }
                let row_w = if items.len() > MAX_VISIBLE { 398.0 } else { 402.0 };
                if (18.0..row_w).contains(&x) && y >= LIST_Y {
                    let idx = ((y - LIST_Y) / LIST_ROW_H).floor() as usize;
                    if idx < MAX_VISIBLE {
                        if let Some(item) = items.get(self.settings_scroll + idx) {
                            return Some(Hit::SettingRow(item.key));
                        }
                    }
                }
                return None;
            }
            SettingsPage::Closed => {}
        }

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

    fn draw_settings_header(&self, cx: &mut DrawCx, title: &str) -> Result<()> {
        let b = &cx.r.brush;
        let back_hover = self.hover == Some(Hit::SettingsBack);
        unsafe {
            b.SetColor(&if back_hover { color::TEXT } else { color::TEXT_2 });
        }
        icons::draw(cx.dc, &cx.r.factory, &cx.r.stroke, b, Icon::Back, 18.0, 14.0, 22.0)?;
        let l = cx.text.layout(title, Style::Title, 140.0)?;
        unsafe {
            b.SetColor(&color::TEXT);
            cx.dc.DrawTextLayout(v(42.0, 15.0), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }

    fn draw_settings_menu(&self, cx: &mut DrawCx) -> Result<()> {
        self.draw_settings_header(cx, "Settings")?;
        let b = &cx.r.brush;
        let cards = [
            (22.0, Hit::CardIslet, Icon::Sliders, true, "Islet settings", "Toggles, style & popups"),
            (216.0, Hit::CardSystem, Icon::Gear, false, "System settings", "Windows Settings app"),
        ];
        for (x, hit, icon, accent, title, sub) in cards {
            let hover = self.hover == Some(hit);
            unsafe {
                b.SetColor(&if hover {
                    color::with_alpha(color::TEXT, 0.10)
                } else {
                    color::SURFACE
                });
                cx.dc.FillRoundedRectangle(&rr(x, 54.0, 182.0, 96.0, 14.0), b);
                b.SetColor(&if hover && accent {
                    color::with_alpha(color::ACCENT, 0.45)
                } else {
                    color::HAIRLINE
                });
                cx.dc.DrawRoundedRectangle(&rr(x + 0.5, 54.5, 181.0, 95.0, 14.0), b, 1.0, None);

                let badge_c = D2D1_ELLIPSE { point: v(x + 31.0, 82.0), radiusX: 16.0, radiusY: 16.0 };
                b.SetColor(&if accent {
                    color::with_alpha(color::ACCENT, if hover { 0.28 } else { 0.18 })
                } else {
                    color::with_alpha(color::TEXT, if hover { 0.16 } else { 0.09 })
                });
                cx.dc.FillEllipse(&badge_c, b);
                b.SetColor(&if accent { color::ACCENT } else { color::TEXT });
            }
            icons::draw(cx.dc, &cx.r.factory, &cx.r.stroke, b, icon, x + 22.0, 73.0, 18.0)?;
            let tl = cx.text.layout(title, Style::Label, 154.0)?;
            let sl = cx.text.layout(sub, Style::Caption, 154.0)?;
            unsafe {
                b.SetColor(&color::TEXT);
                cx.dc.DrawTextLayout(v(x + 15.0, 108.0), &tl, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                b.SetColor(&color::TEXT_2);
                cx.dc.DrawTextLayout(v(x + 15.0, 127.0), &sl, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Ok(())
    }

    fn draw_islet_settings(&self, cx: &mut DrawCx) -> Result<()> {
        self.draw_settings_header(cx, "Islet")?;
        let b = &cx.r.brush;
        for (tab, label, tx, tw) in TABS {
            let active = self.settings_tab == tab;
            let hover = self.hover == Some(Hit::SettingsTab(tab));
            unsafe {
                b.SetColor(&if active {
                    color::with_alpha(color::ACCENT, if hover { 0.28 } else { 0.20 })
                } else if hover {
                    color::with_alpha(color::TEXT, 0.12)
                } else {
                    color::SURFACE
                });
                cx.dc.FillRoundedRectangle(&rr(tx, 14.0, tw, 24.0, 12.0), b);
                b.SetColor(&if active {
                    color::with_alpha(color::ACCENT, 0.45)
                } else {
                    color::HAIRLINE
                });
                cx.dc.DrawRoundedRectangle(&rr(tx + 0.5, 14.5, tw - 1.0, 23.0, 12.0), b, 1.0, None);
            }
            let l = cx.text.layout(label, Style::Body, tw)?;
            let lw = text::width(&l);
            unsafe {
                b.SetColor(&if active {
                    color::ACCENT
                } else if hover {
                    color::TEXT
                } else {
                    color::TEXT_2
                });
                cx.dc.DrawTextLayout(v(tx + (tw - lw) * 0.5, 18.0), &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }

        let items = self.islet_items();
        let has_scroll = items.len() > MAX_VISIBLE;
        let row_w = if has_scroll { 380.0 } else { 384.0 };
        let switch_x = if has_scroll { 358.0 } else { 362.0 };

        for (slot, item) in items.iter().skip(self.settings_scroll).take(MAX_VISIBLE).enumerate() {
            let ry = LIST_Y + slot as f32 * LIST_ROW_H;
            let hover = self.hover == Some(Hit::SettingRow(item.key));
            let on = self.settings.get(item.key);
            if hover {
                unsafe {
                    b.SetColor(&color::with_alpha(color::TEXT, 0.08));
                    cx.dc.FillRoundedRectangle(&rr(18.0, ry, row_w, 26.0, 8.0), b);
                }
            }
            let lbl = cx.text.layout(item.label, Style::Body, 220.0)?;
            let lw = text::width(&lbl);
            unsafe {
                b.SetColor(&color::TEXT);
                cx.dc.DrawTextLayout(v(28.0, ry + 5.0), &lbl, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            if let Some(hint) = item.hint {
                let hx = 28.0 + lw + 8.0;
                let avail = (switch_x - 10.0 - hx).max(20.0);
                let hl = cx.text.layout_trimmed(hint, Style::Caption, avail)?;
                unsafe {
                    b.SetColor(&color::with_alpha(color::TEXT_2, 0.72));
                    cx.dc.DrawTextLayout(v(hx, ry + 6.0), &hl, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
            }
            unsafe {
                b.SetColor(&if on {
                    color::ACCENT
                } else {
                    color::with_alpha(color::TEXT, if hover { 0.22 } else { 0.14 })
                });
                cx.dc.FillRoundedRectangle(&rr(switch_x, ry + 5.0, 30.0, 16.0, 8.0), b);
                b.SetColor(&if on { color::TEXT } else { color::TEXT_2 });
                let kx = if on { switch_x + 22.0 } else { switch_x + 8.0 };
                let knob = D2D1_ELLIPSE { point: v(kx, ry + 13.0), radiusX: 5.5, radiusY: 5.5 };
                cx.dc.FillEllipse(&knob, b);
            }
        }

        if has_scroll {
            let max_scroll = items.len() - MAX_VISIBLE;
            let track_h = 108.0;
            let thumb_h = (track_h * (MAX_VISIBLE as f32 / items.len() as f32)).max(24.0);
            let thumb_y = 50.0 + (track_h - thumb_h) * (self.settings_scroll as f32 / max_scroll as f32);
            unsafe {
                b.SetColor(&color::with_alpha(color::TEXT, 0.10));
                cx.dc.FillRoundedRectangle(&rr(405.0, 50.0, 3.0, track_h, 1.5), b);
                b.SetColor(&color::with_alpha(color::TEXT, 0.35));
                cx.dc.FillRoundedRectangle(&rr(405.0, thumb_y, 3.0, thumb_h, 1.5), b);
            }
        }
        Ok(())
    }
}

impl View for Controls {
    fn size(&self) -> (f32, f32) {
        (W, H)
    }

    fn layers(&self) -> Vec<LayerDef> {
        if self.in_settings() {
            return vec![LayerDef::new(0.0, 0.0, W, H, false)];
        }
        vec![LayerDef::new(0.0, 0.0, W, ROW2 + 16.0, false), LayerDef::new(0.0, BTN_Y - 4.0, W, H - BTN_Y + 4.0, true)]
    }

    fn draw(&mut self, cx: &mut DrawCx, i: usize) -> Result<()> {
        match self.settings_page {
            SettingsPage::Menu => return self.draw_settings_menu(cx),
            SettingsPage::Islet => return self.draw_islet_settings(cx),
            SettingsPage::Closed => {}
        }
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
                    if self.in_settings() {
                        r.redraw = ALL;
                    } else {
                        for h in [old, hit] {
                            r.redraw |= match h {
                                Some(Hit::Btn(_)) => 2,
                                Some(_) => 1,
                                None => 0,
                            };
                        }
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
                    match hit.unwrap() {
                        Hit::Mute => {
                            if let Some((l, m)) = self.volume {
                                self.volume = Some((l, !m));
                            }
                            r.redraw = 1;
                            r.action = Some(Action::Control(ControlCmd::ToggleMute));
                        }
                        Hit::Btn(Button::Settings) => {
                            self.settings_page = SettingsPage::Menu;
                            self.hover = None;
                            r.redraw = ALL;
                            r.relayout = true;
                        }
                        Hit::Btn(b) => {
                            if b == Button::Glass {
                                self.glass = !self.glass;
                                self.settings.glass = self.glass;
                                r.redraw = 2;
                            }
                            if b == Button::Dark {
                                self.dark = !self.dark;
                                r.redraw = 2;
                            }
                            r.action = Some(Action::Control(ControlCmd::Press(b)));
                        }
                        Hit::SettingsBack => {
                            self.hover = None;
                            if self.settings_page == SettingsPage::Islet {
                                self.settings_page = SettingsPage::Menu;
                                r.redraw = ALL;
                            } else {
                                self.settings_page = SettingsPage::Closed;
                                r.redraw = ALL;
                                r.relayout = true;
                            }
                        }
                        Hit::CardIslet => {
                            self.open_islet_settings();
                            r.redraw = ALL;
                        }
                        Hit::CardSystem => {
                            self.close_settings();
                            r.redraw = ALL;
                            r.relayout = true;
                            r.action = Some(Action::Control(ControlCmd::OpenSystemSettings));
                        }
                        Hit::SettingsTab(tab) => {
                            if self.settings_tab != tab {
                                self.settings_tab = tab;
                                self.settings_scroll = 0;
                                r.redraw = ALL;
                            }
                        }
                        Hit::SettingRow(key) => {
                            let val = self.settings.toggle(key);
                            if key == SettingKey::Glass {
                                self.glass = val;
                            }
                            r.redraw = ALL;
                            r.action = Some(Action::Control(ControlCmd::ToggleSetting(key)));
                        }
                        Hit::ScrollTrack(down) => {
                            let max_scroll = self.islet_items().len().saturating_sub(MAX_VISIBLE);
                            let next = if down {
                                (self.settings_scroll + 1).min(max_scroll)
                            } else {
                                self.settings_scroll.saturating_sub(1)
                            };
                            if next != self.settings_scroll {
                                self.settings_scroll = next;
                                r.redraw = ALL;
                            }
                        }
                        Hit::Track(_) => {}
                    }
                }
            }
            Mouse::Leave => {
                if self.drag.is_none() && self.hover.take().is_some() {
                    r.redraw = ALL;
                }
            }
            Mouse::DoubleClick | Mouse::RightUp => {}
        }
        r
    }

    fn wheel(&mut self, steps: f32) -> Resp {
        if self.settings_page == SettingsPage::Islet {
            let max_scroll = self.islet_items().len().saturating_sub(MAX_VISIBLE);
            if max_scroll > 0 {
                let next = if steps < 0.0 {
                    (self.settings_scroll + 1).min(max_scroll)
                } else if steps > 0.0 {
                    self.settings_scroll.saturating_sub(1)
                } else {
                    self.settings_scroll
                };
                if next != self.settings_scroll {
                    self.settings_scroll = next;
                    return Resp { handled: true, redraw: ALL, ..Default::default() };
                }
            }
            return Resp { handled: true, ..Default::default() };
        }
        let (l, _) = self.volume.unwrap_or((0.0, false));
        let next = (l + steps * 0.04).clamp(0.0, 1.0);
        self.volume = Some((next, false));
        Resp { handled: true, redraw: 1, action: Some(Action::Control(ControlCmd::Volume(next))), ..Default::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(v: &mut Controls, x: f32, y: f32) -> Resp {
        let _ = v.mouse(Mouse::Down, x, y);
        v.mouse(Mouse::Up, x, y)
    }

    #[test]
    fn settings_navigation_and_system_handoff() {
        let mut c = Controls::new();
        assert!(!c.in_settings());
        assert_eq!(c.layers().len(), 2);

        // Press the Settings button -> enters Menu (does not emit OpenSystemSettings).
        let sx = btn_x(7) + BTN * 0.5;
        let sy = BTN_Y + BTN * 0.5;
        let r = click(&mut c, sx, sy);
        assert!(r.handled);
        assert!(r.relayout);
        assert!(r.action.is_none());
        assert_eq!(c.settings_page, SettingsPage::Menu);
        assert_eq!(c.layers().len(), 1);

        // Click Islet settings card -> enters Islet panel.
        let r = click(&mut c, 100.0, 90.0);
        assert!(r.handled);
        assert_eq!(c.settings_page, SettingsPage::Islet);

        // Back from Islet -> Menu -> Closed.
        let _ = click(&mut c, 40.0, 24.0);
        assert_eq!(c.settings_page, SettingsPage::Menu);
        let r = click(&mut c, 40.0, 24.0);
        assert!(r.relayout);
        assert_eq!(c.settings_page, SettingsPage::Closed);
        assert_eq!(c.layers().len(), 2);

        // Enter Menu again and click System settings -> closes menu & emits OpenSystemSettings.
        let _ = click(&mut c, sx, sy);
        let r = click(&mut c, 300.0, 90.0);
        assert!(r.relayout);
        assert_eq!(c.settings_page, SettingsPage::Closed);
        assert!(matches!(r.action, Some(Action::Control(ControlCmd::OpenSystemSettings))));
    }

    #[test]
    fn settings_toggles_and_popups_scroll_bounds() {
        let mut c = Controls::new();
        c.open_islet_settings();
        assert_eq!(c.settings_tab, SettingsTab::Style);

        // Toggle AlbumTint (first row on Style tab).
        let r = click(&mut c, 100.0, LIST_Y + 10.0);
        assert!(c.settings.album_tint);
        assert!(matches!(r.action, Some(Action::Control(ControlCmd::ToggleSetting(SettingKey::AlbumTint)))));

        // Switch to Popups tab (6 items, max_scroll = 2).
        let _ = click(&mut c, 280.0, 26.0);
        assert_eq!(c.settings_tab, SettingsTab::Popups);
        assert_eq!(c.settings_scroll, 0);

        let r = c.wheel(-1.0);
        assert!(r.handled);
        assert_eq!(c.settings_scroll, 1);
        let _ = c.wheel(-1.0);
        assert_eq!(c.settings_scroll, 2);
        let _ = c.wheel(-1.0);
        assert_eq!(c.settings_scroll, 2); // clamped
        let _ = c.wheel(1.0);
        assert_eq!(c.settings_scroll, 1);

        // Click first visible row (scrolled by 1 -> AlertVolume).
        let r = click(&mut c, 100.0, LIST_Y + 10.0);
        assert!(matches!(r.action, Some(Action::Control(ControlCmd::ToggleSetting(SettingKey::AlertVolume)))));
    }
}
