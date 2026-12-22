//! Declarative scene, animation, capsule, and alert schema for Islet
//! connectors.

use super::json::Json;
use crate::core::activity::Priority;
use crate::render::color;
use crate::render::icons::Icon;
use crate::render::text::Style;
use std::time::Instant;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

pub const MAX_NODES: usize = 256;
pub const MAX_STOPS: usize = 16;
pub const MIN_W: f32 = 170.0;
pub const MAX_W: f32 = 580.0;
pub const MIN_H: f32 = 48.0;
pub const MAX_H: f32 = 200.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Color { r, g, b, a }
    }

    pub fn from_d2d(c: D2D1_COLOR_F) -> Self {
        Color { r: c.r, g: c.g, b: c.b, a: c.a }
    }

    pub fn to_d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r: self.r, g: self.g, b: self.b, a: self.a }
    }

    pub fn with_alpha(self, alpha: f32) -> Self {
        Color { a: (self.a * alpha).clamp(0.0, 1.0), ..self }
    }

    pub fn lerp(a: Self, b: Self, t: f32) -> Self {
        Color {
            r: a.r + (b.r - a.r) * t,
            g: a.g + (b.g - a.g) * t,
            b: a.b + (b.b - a.b) * t,
            a: a.a + (b.a - a.a) * t,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if let Some(hex) = s.strip_prefix('#') {
            let h = |a: usize, b: usize| u8::from_str_radix(&hex[a..b], 16).ok();
            return match hex.len() {
                3 => {
                    let r = h(0, 1)? * 17;
                    let g = h(1, 2)? * 17;
                    let b = h(2, 3)? * 17;
                    Some(Color::rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0))
                }
                4 => {
                    let r = h(0, 1)? * 17;
                    let g = h(1, 2)? * 17;
                    let b = h(2, 3)? * 17;
                    let a = h(3, 4)? * 17;
                    Some(Color::rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0))
                }
                6 => {
                    let (r, g, b) = (h(0, 2)?, h(2, 4)?, h(4, 6)?);
                    Some(Color::rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0))
                }
                8 => {
                    let (r, g, b, a) = (h(0, 2)?, h(2, 4)?, h(4, 6)?, h(6, 8)?);
                    Some(Color::rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0))
                }
                _ => None,
            };
        }
        match s.to_ascii_lowercase().as_str() {
            "accent" => Some(Color::from_d2d(color::ACCENT)),
            "text" => Some(Color::from_d2d(color::TEXT)),
            "text2" | "text_2" | "muted" => Some(Color::from_d2d(color::TEXT_2)),
            "surface" => Some(Color::from_d2d(color::SURFACE)),
            "ok" | "green" => Some(Color::from_d2d(color::OK)),
            "alert" | "red" => Some(Color::from_d2d(color::ALERT)),
            "body" | "black" => Some(Color::rgba(0.0, 0.0, 0.0, 1.0)),
            "white" => Some(Color::rgba(1.0, 1.0, 1.0, 1.0)),
            "clear" | "transparent" => Some(Color::rgba(0.0, 0.0, 0.0, 0.0)),
            "hairline" => Some(Color::from_d2d(color::HAIRLINE)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fill {
    Solid(Color),
    Linear { x1: f32, y1: f32, x2: f32, y2: f32, stops: Vec<(f32, Color)> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Easing {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    Spring,
}

impl Easing {
    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "linear" => Easing::Linear,
            "ease_in" | "easein" | "in" => Easing::EaseIn,
            "ease_in_out" | "easeinout" | "inout" => Easing::EaseInOut,
            "spring" => Easing::Spring,
            _ => Easing::EaseOut,
        }
    }

    pub fn eval(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Easing::Linear => t,
            Easing::EaseIn => t * t * t,
            Easing::EaseOut => 1.0 - (1.0 - t).powi(3),
            Easing::EaseInOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
            Easing::Spring => {
                if t <= 0.0 {
                    0.0
                } else if t >= 1.0 {
                    1.0
                } else {
                    // Underdamped spring curve normalized to hit 1.0 at t=1.
                    let raw = 1.0 - (-6.0 * t).exp() * (t * 10.0).cos();
                    let end = 1.0 - (-6.0f32).exp() * (10.0f32).cos();
                    raw / end
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopMode {
    Once,
    Loop,
    PingPong,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AnimVal {
    Num(f32),
    Color(Color),
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnimSpec {
    pub prop: String,
    pub from: Option<AnimVal>,
    pub to: AnimVal,
    pub duration_ms: u32,
    pub delay_ms: u32,
    pub easing: Easing,
    pub repeat: LoopMode,
}

impl AnimSpec {
    fn progress(&self, elapsed_ms: f32) -> Option<f32> {
        let dur = self.duration_ms.max(1) as f32;
        let t = elapsed_ms - self.delay_ms as f32;
        if t < 0.0 {
            return Some(0.0);
        }
        let u = match self.repeat {
            LoopMode::Once => (t / dur).clamp(0.0, 1.0),
            LoopMode::Loop => (t % dur) / dur,
            LoopMode::PingPong => {
                let cycle = (t / dur) % 2.0;
                if cycle <= 1.0 {
                    cycle
                } else {
                    2.0 - cycle
                }
            }
        };
        Some(self.easing.eval(u))
    }

    pub fn is_active(&self, elapsed_ms: f32) -> bool {
        match self.repeat {
            LoopMode::Loop | LoopMode::PingPong => true,
            LoopMode::Once => elapsed_ms < (self.delay_ms + self.duration_ms) as f32,
        }
    }
}

pub fn eval_num(anims: &[AnimSpec], prop: &str, base: f32, elapsed_ms: f32) -> f32 {
    let mut val = base;
    for a in anims {
        if a.prop == prop {
            if let AnimVal::Num(to) = a.to {
                let from = match a.from {
                    Some(AnimVal::Num(f)) => f,
                    _ => val,
                };
                if let Some(p) = a.progress(elapsed_ms) {
                    val = from + (to - from) * p;
                }
            }
        }
    }
    val
}

pub fn eval_color(anims: &[AnimSpec], prop: &str, base: Color, elapsed_ms: f32) -> Color {
    let mut val = base;
    for a in anims {
        if a.prop == prop {
            if let AnimVal::Color(to) = a.to {
                let from = match a.from {
                    Some(AnimVal::Color(f)) => f,
                    _ => val,
                };
                if let Some(p) = a.progress(elapsed_ms) {
                    val = Color::lerp(from, to, p);
                }
            }
        }
    }
    val
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        fill: Option<Fill>,
        stroke: Option<Color>,
        stroke_width: f32,
        opacity: f32,
        anims: Vec<AnimSpec>,
    },
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
        fill: Option<Fill>,
        stroke: Option<Color>,
        stroke_width: f32,
        opacity: f32,
        anims: Vec<AnimSpec>,
    },
    Ellipse {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        fill: Option<Fill>,
        stroke: Option<Color>,
        stroke_width: f32,
        opacity: f32,
        anims: Vec<AnimSpec>,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        stroke: Color,
        stroke_width: f32,
        opacity: f32,
        anims: Vec<AnimSpec>,
    },
    Arc {
        cx: f32,
        cy: f32,
        r: f32,
        start_deg: f32,
        sweep_deg: f32,
        stroke: Color,
        track: Option<Color>,
        stroke_width: f32,
        opacity: f32,
        anims: Vec<AnimSpec>,
    },
    Path {
        d: String,
        fill: Option<Fill>,
        stroke: Option<Color>,
        stroke_width: f32,
        opacity: f32,
        anims: Vec<AnimSpec>,
    },
    Text {
        x: f32,
        y: f32,
        w: f32,
        text: String,
        style: Style,
        align: TextAlign,
        color: Color,
        opacity: f32,
        trim: bool,
        anims: Vec<AnimSpec>,
    },
    Progress {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        value: f32,
        fill: Fill,
        track: Color,
        radius: f32,
        opacity: f32,
        anims: Vec<AnimSpec>,
    },
    Button {
        id: String,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        label: String,
        fill: Color,
        hover_fill: Option<Color>,
        text_color: Color,
        radius: f32,
        stroke: Option<Color>,
        opacity: f32,
        anims: Vec<AnimSpec>,
    },
}

impl Node {
    pub fn anims(&self) -> &[AnimSpec] {
        match self {
            Node::Rect { anims, .. }
            | Node::Circle { anims, .. }
            | Node::Ellipse { anims, .. }
            | Node::Line { anims, .. }
            | Node::Arc { anims, .. }
            | Node::Path { anims, .. }
            | Node::Text { anims, .. }
            | Node::Progress { anims, .. }
            | Node::Button { anims, .. } => anims,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Scene {
    pub id: String,
    pub title: String,
    pub width: f32,
    pub height: f32,
    pub background: Option<Fill>,
    pub border: Option<(Color, f32)>,
    pub nodes: Vec<Node>,
    pub ephemeral: bool,
    pub born: Instant,
}

impl Scene {
    pub fn has_active_anims(&self, elapsed_ms: f32) -> bool {
        self.nodes.iter().any(|n| n.anims().iter().any(|a| a.is_active(elapsed_ms)))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CapsuleSlot {
    Text { text: String, color: Color },
    Ring { value: f32, color: Color, show_pct: bool },
    Icon { icon: Icon, color: Color, text: Option<String> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct CapsuleSpec {
    pub id: String,
    pub left: Option<CapsuleSlot>,
    pub right: Option<CapsuleSlot>,
    pub badge: Option<CapsuleSlot>,
    pub width: Option<f32>,
    pub priority: Priority,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AlertSpec {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub value: Option<(String, Color)>,
    pub color: Color,
    pub icon: Icon,
    pub dismiss_ms: Option<u32>,
    pub slim: bool,
    pub priority: Priority,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenCmd {
    Expand,
    Pin,
    Collapse,
    Toggle,
    Custom,
}

#[derive(Clone, Debug)]
pub enum Command {
    Scene { scene: Scene, open: Option<OpenCmd> },
    Capsule { id: String, capsule: Option<CapsuleSpec> },
    Alert { id: String, alert: Option<AlertSpec> },
    Remove { id: String },
    Control { action: OpenCmd },
    Ping,
}

pub fn icon_from_name(s: &str) -> Icon {
    match s.to_ascii_lowercase().as_str() {
        "play" => Icon::Play,
        "pause" => Icon::Pause,
        "prev" | "previous" => Icon::Prev,
        "next" => Icon::Next,
        "headphones" | "audio" => Icon::Speaker,
        "note" | "music" => Icon::Music,
        "back" => Icon::ChevronLeft,
        "pin" => Icon::Pin,
        "close" | "x" => Icon::Close,
        "inbox" | "tray" => Icon::Tray,
        "clipboard" => Icon::Clipboard,
        "text" => Icon::Lyrics,
        "camera" | "cam" => Icon::Camera,
        "mic" | "microphone" => Icon::Mic,
        "moon" | "sleep" => Icon::Moon,
        "speaker" | "volume" => Icon::Speaker,
        "mute" => Icon::Muted,
        "sun" | "brightness" => Icon::Brightness,
        "wifi" | "wi-fi" => Icon::Wifi,
        "bluetooth" | "bt" => Icon::Bluetooth,
        "contrast" | "dark" => Icon::Moon,
        "snip" | "scissors" => Icon::Snip,
        "lock" => Icon::Lock,
        "gear" | "settings" => Icon::Settings,
        "search" => Icon::Eye,
        "glass" | "layers" => Icon::Glass,
        _ => Icon::Music,
    }
}

fn style_from_name(s: &str) -> Style {
    match s.to_ascii_lowercase().as_str() {
        "title" => Style::Title,
        "caption" => Style::Caption,
        "mono" => Style::Mono,
        "monolarge" | "mono_large" | "large" => Style::MonoHero,
        "monomid" | "mono_mid" => Style::MonoMid,
        "heading" => Style::TitleBulk,
        "label" => Style::Label,
        "detail" => Style::Row,
        _ => Style::Body,
    }
}

fn align_from_name(s: &str) -> TextAlign {
    match s.to_ascii_lowercase().as_str() {
        "center" | "middle" => TextAlign::Center,
        "right" | "end" => TextAlign::Right,
        _ => TextAlign::Left,
    }
}

fn parse_color_val(v: Option<&Json>) -> Option<Color> {
    v.and_then(Json::as_str).and_then(Color::parse)
}

fn parse_fill(v: Option<&Json>) -> Option<Fill> {
    let v = v?;
    if let Some(s) = v.as_str() {
        return Color::parse(s).map(Fill::Solid);
    }
    let kind = v.get("type").and_then(Json::as_str).unwrap_or("solid");
    if kind.eq_ignore_ascii_case("linear") {
        let x1 = v.get("x1").and_then(Json::as_f32).unwrap_or(0.0);
        let y1 = v.get("y1").and_then(Json::as_f32).unwrap_or(0.0);
        let x2 = v.get("x2").and_then(Json::as_f32).unwrap_or(0.0);
        let y2 = v.get("y2").and_then(Json::as_f32).unwrap_or(172.0);
        let mut stops = Vec::new();
        if let Some(arr) = v.get("stops").and_then(Json::as_arr) {
            for st in arr.iter().take(MAX_STOPS) {
                let off = st.get("offset").and_then(Json::as_f32).unwrap_or(0.0).clamp(0.0, 1.0);
                if let Some(col) = parse_color_val(st.get("color")) {
                    stops.push((off, col));
                }
            }
        }
        if stops.len() >= 2 {
            return Some(Fill::Linear { x1, y1, x2, y2, stops });
        }
        if let Some((_, c)) = stops.first() {
            return Some(Fill::Solid(*c));
        }
        return None;
    }
    parse_color_val(v.get("color")).map(Fill::Solid)
}

fn parse_anim_val(v: &Json) -> Option<AnimVal> {
    if let Some(n) = v.as_f32() {
        return Some(AnimVal::Num(n));
    }
    if let Some(s) = v.as_str() {
        return Color::parse(s).map(AnimVal::Color);
    }
    None
}

fn parse_anims(obj: &Json) -> Vec<AnimSpec> {
    let mut out = Vec::new();
    let parse_one = |item: &Json| -> Option<AnimSpec> {
        let prop = item.get("prop").and_then(Json::as_str)?.to_string();
        let to = parse_anim_val(item.get("to")?)?;
        let from = item.get("from").and_then(parse_anim_val);
        let duration_ms = item.get("duration_ms").and_then(Json::as_u32).unwrap_or(600).clamp(16, 60_000);
        let delay_ms = item.get("delay_ms").and_then(Json::as_u32).unwrap_or(0).min(60_000);
        let easing = item.get("easing").and_then(Json::as_str).map(Easing::parse).unwrap_or(Easing::EaseOut);
        let repeat = match item.get("loop") {
            Some(Json::Bool(true)) => LoopMode::Loop,
            Some(Json::Str(s)) if s.eq_ignore_ascii_case("pingpong") || s.eq_ignore_ascii_case("ping_pong") => LoopMode::PingPong,
            Some(Json::Str(s)) if s.eq_ignore_ascii_case("loop") || s.eq_ignore_ascii_case("true") => LoopMode::Loop,
            _ => LoopMode::Once,
        };
        Some(AnimSpec { prop, from, to, duration_ms, delay_ms, easing, repeat })
    };
    if let Some(arr) = obj.get("animate").and_then(Json::as_arr) {
        for item in arr.iter().take(16) {
            if let Some(a) = parse_one(item) {
                out.push(a);
            }
        }
    } else if let Some(single) = obj.get("animate") {
        if let Some(a) = parse_one(single) {
            out.push(a);
        }
    }
    out
}

fn parse_node(v: &Json) -> Option<Node> {
    let kind = v.get("type").and_then(Json::as_str)?.to_ascii_lowercase();
    let opacity = v.get("opacity").and_then(Json::as_f32).unwrap_or(1.0).clamp(0.0, 1.0);
    let anims = parse_anims(v);
    let f = |k: &str, d: f32| v.get(k).and_then(Json::as_f32).unwrap_or(d);
    match kind.as_str() {
        "rect" | "round_rect" => Some(Node::Rect {
            x: f("x", 0.0),
            y: f("y", 0.0),
            w: f("w", 40.0).max(0.0),
            h: f("h", 20.0).max(0.0),
            radius: f("radius", if kind == "round_rect" { 8.0 } else { 0.0 }).max(0.0),
            fill: parse_fill(v.get("fill")),
            stroke: parse_color_val(v.get("stroke")),
            stroke_width: f("stroke_width", 1.5).max(0.1),
            opacity,
            anims,
        }),
        "circle" => Some(Node::Circle {
            cx: f("cx", f("x", 0.0)),
            cy: f("cy", f("y", 0.0)),
            r: f("r", 12.0).max(0.0),
            fill: parse_fill(v.get("fill")),
            stroke: parse_color_val(v.get("stroke")),
            stroke_width: f("stroke_width", 1.5).max(0.1),
            opacity,
            anims,
        }),
        "ellipse" => Some(Node::Ellipse {
            cx: f("cx", f("x", 0.0)),
            cy: f("cy", f("y", 0.0)),
            rx: f("rx", 20.0).max(0.0),
            ry: f("ry", 12.0).max(0.0),
            fill: parse_fill(v.get("fill")),
            stroke: parse_color_val(v.get("stroke")),
            stroke_width: f("stroke_width", 1.5).max(0.1),
            opacity,
            anims,
        }),
        "line" => Some(Node::Line {
            x1: f("x1", 0.0),
            y1: f("y1", 0.0),
            x2: f("x2", 40.0),
            y2: f("y2", 0.0),
            stroke: parse_color_val(v.get("stroke")).unwrap_or_else(|| Color::from_d2d(color::TEXT)),
            stroke_width: f("stroke_width", 1.5).max(0.1),
            opacity,
            anims,
        }),
        "arc" | "ring" => {
            let sweep = if let Some(val) = v.get("value").and_then(Json::as_f32) {
                val.clamp(0.0, 1.0) * 360.0
            } else {
                f("sweep_deg", 270.0)
            };
            Some(Node::Arc {
                cx: f("cx", f("x", 0.0)),
                cy: f("cy", f("y", 0.0)),
                r: f("r", 24.0).max(1.0),
                start_deg: f("start_deg", 0.0),
                sweep_deg: sweep,
                stroke: parse_color_val(v.get("stroke")).unwrap_or_else(|| Color::from_d2d(color::ACCENT)),
                track: parse_color_val(v.get("track")).or_else(|| (kind == "ring").then(|| Color::from_d2d(color::with_alpha(color::TEXT, 0.12)))),
                stroke_width: f("stroke_width", 4.0).max(0.5),
                opacity,
                anims,
            })
        }
        "path" => Some(Node::Path {
            d: v.get("d").and_then(Json::as_str)?.to_string(),
            fill: parse_fill(v.get("fill")),
            stroke: parse_color_val(v.get("stroke")),
            stroke_width: f("stroke_width", 1.75).max(0.1),
            opacity,
            anims,
        }),
        "text" => Some(Node::Text {
            x: f("x", 16.0),
            y: f("y", 16.0),
            w: f("w", 280.0).max(10.0),
            text: v.get("text").and_then(Json::as_str).unwrap_or("").to_string(),
            style: v.get("style").and_then(Json::as_str).map(style_from_name).unwrap_or(Style::Body),
            align: v.get("align").and_then(Json::as_str).map(align_from_name).unwrap_or(TextAlign::Left),
            color: parse_color_val(v.get("color")).unwrap_or_else(|| Color::from_d2d(color::TEXT)),
            opacity,
            trim: v.get("trim").and_then(Json::as_bool).unwrap_or(true),
            anims,
        }),
        "progress" => Some(Node::Progress {
            x: f("x", 20.0),
            y: f("y", 80.0),
            w: f("w", 240.0).max(8.0),
            h: f("h", 6.0).max(2.0),
            value: f("value", 0.5).clamp(0.0, 1.0),
            fill: parse_fill(v.get("fill")).unwrap_or(Fill::Solid(Color::from_d2d(color::ACCENT))),
            track: parse_color_val(v.get("track")).unwrap_or_else(|| Color::from_d2d(color::with_alpha(color::TEXT, 0.14))),
            radius: f("radius", 3.0).max(0.0),
            opacity,
            anims,
        }),
        "button" => Some(Node::Button {
            id: v.get("id").and_then(Json::as_str).unwrap_or("button").to_string(),
            x: f("x", 20.0),
            y: f("y", 110.0),
            w: f("w", 100.0).max(24.0),
            h: f("h", 30.0).max(18.0),
            label: v.get("label").and_then(Json::as_str).unwrap_or("Action").to_string(),
            fill: parse_color_val(v.get("fill")).unwrap_or_else(|| Color::from_d2d(color::SURFACE)),
            hover_fill: parse_color_val(v.get("hover_fill")),
            text_color: parse_color_val(v.get("text_color")).unwrap_or_else(|| Color::from_d2d(color::TEXT)),
            radius: f("radius", 15.0).max(0.0),
            stroke: parse_color_val(v.get("stroke")),
            opacity,
            anims,
        }),
        _ => None,
    }
}

pub fn parse_scene_obj(v: &Json) -> Result<Scene, String> {
    let id = v.get("id").and_then(Json::as_str).unwrap_or("default").to_string();
    let title = v.get("title").and_then(Json::as_str).unwrap_or("Custom").to_string();
    let width = v.get("width").and_then(Json::as_f32).unwrap_or(420.0).clamp(MIN_W, MAX_W);
    let height = v.get("height").and_then(Json::as_f32).unwrap_or(172.0).clamp(MIN_H, MAX_H);
    let background = parse_fill(v.get("background"));
    let border = parse_color_val(v.get("border")).map(|c| {
        let w = v.get("border_width").and_then(Json::as_f32).unwrap_or(1.0).clamp(0.5, 4.0);
        (c, w)
    });
    let ephemeral = v.get("ephemeral").and_then(Json::as_bool).unwrap_or(false);
    let mut nodes = Vec::new();
    if let Some(arr) = v.get("nodes").and_then(Json::as_arr) {
        for n in arr.iter().take(MAX_NODES) {
            if let Some(parsed) = parse_node(n) {
                nodes.push(parsed);
            }
        }
    }
    Ok(Scene { id, title, width, height, background, border, nodes, ephemeral, born: Instant::now() })
}

pub fn parse_scene_json(raw: &str) -> Result<Scene, String> {
    let v = Json::parse(raw)?;
    parse_scene_obj(&v)
}

fn parse_open_cmd(s: &str) -> Option<OpenCmd> {
    match s.to_ascii_lowercase().as_str() {
        "expand" => Some(OpenCmd::Expand),
        "pin" => Some(OpenCmd::Pin),
        "collapse" | "close" => Some(OpenCmd::Collapse),
        "toggle" => Some(OpenCmd::Toggle),
        "custom" => Some(OpenCmd::Custom),
        _ => None,
    }
}

fn parse_capsule_slot(v: Option<&Json>) -> Option<CapsuleSlot> {
    let v = v?;
    if let Some(s) = v.as_str() {
        return Some(CapsuleSlot::Text { text: s.to_string(), color: Color::from_d2d(color::TEXT) });
    }
    let col = parse_color_val(v.get("color")).unwrap_or_else(|| Color::from_d2d(color::ACCENT));
    if let Some(ring) = v.get("ring").and_then(Json::as_f32) {
        let show_pct = v.get("show_pct").and_then(Json::as_bool).unwrap_or(true);
        return Some(CapsuleSlot::Ring { value: ring.clamp(0.0, 1.0), color: col, show_pct });
    }
    if let Some(ic) = v.get("icon").and_then(Json::as_str) {
        let text = v.get("text").and_then(Json::as_str).map(str::to_string);
        return Some(CapsuleSlot::Icon { icon: icon_from_name(ic), color: col, text });
    }
    let text = v.get("text").and_then(Json::as_str)?.to_string();
    Some(CapsuleSlot::Text { text, color: col })
}

pub fn parse_command(line: &str) -> Result<Command, String> {
    let v = Json::parse(line)?;
    let kind = v.get("type").and_then(Json::as_str).unwrap_or(if v.get("nodes").is_some() { "scene" } else { "" });
    match kind.to_ascii_lowercase().as_str() {
        "ping" => Ok(Command::Ping),
        "scene" => {
            let scene = parse_scene_obj(&v)?;
            let open = v.get("open").and_then(|o| match o {
                Json::Bool(true) => Some(OpenCmd::Custom),
                Json::Str(s) => parse_open_cmd(s),
                _ => None,
            });
            Ok(Command::Scene { scene, open })
        }
        "capsule" => {
            let id = v.get("id").and_then(Json::as_str).unwrap_or("default").to_string();
            let clear = v.get("clear").and_then(Json::as_bool).unwrap_or(false);
            let left = parse_capsule_slot(v.get("left"));
            let right = parse_capsule_slot(v.get("right"));
            let badge = parse_capsule_slot(v.get("badge"));
            let width = v.get("width").and_then(Json::as_f32).map(|w| w.clamp(MIN_W, 280.0));
            let priority = match v.get("priority").and_then(Json::as_str) {
                Some(p) if p.eq_ignore_ascii_case("high") || p.eq_ignore_ascii_case("progress") => Priority::Progress,
                _ => Priority::Tray,
            };
            if clear || (left.is_none() && right.is_none() && badge.is_none()) {
                Ok(Command::Capsule { id, capsule: None })
            } else {
                Ok(Command::Capsule {
                    id: id.clone(),
                    capsule: Some(CapsuleSpec { id, left, right, badge, width, priority }),
                })
            }
        }
        "alert" => {
            let id = v.get("id").and_then(Json::as_str).unwrap_or("default").to_string();
            if v.get("clear").and_then(Json::as_bool).unwrap_or(false) {
                return Ok(Command::Alert { id, alert: None });
            }
            let title = v.get("title").and_then(Json::as_str).unwrap_or("Connector").to_string();
            let detail = v.get("detail").and_then(Json::as_str).unwrap_or("").to_string();
            let col = parse_color_val(v.get("color")).unwrap_or_else(|| Color::from_d2d(color::ACCENT));
            let value = v.get("value").and_then(Json::as_str).map(|s| {
                let vc = parse_color_val(v.get("value_color")).unwrap_or(col);
                (s.to_string(), vc)
            });
            let icon = v.get("icon").and_then(Json::as_str).map(icon_from_name).unwrap_or(Icon::Music);
            let dismiss_ms = match v.get("dismiss_ms") {
                Some(Json::Num(n)) if *n > 0.0 => Some((*n as u32).clamp(500, 60_000)),
                Some(Json::Null) => None,
                Some(Json::Num(_)) => None,
                _ => Some(3500),
            };
            let slim = v.get("slim").and_then(Json::as_bool).unwrap_or(false);
            let priority = match v.get("priority").and_then(Json::as_str) {
                Some("critical") => Priority::Critical,
                Some("progress") => Priority::Progress,
                _ => Priority::Transient,
            };
            Ok(Command::Alert {
                id: id.clone(),
                alert: Some(AlertSpec { id, title, detail, value, color: col, icon, dismiss_ms, slim, priority }),
            })
        }
        "remove" | "clear" => {
            let id = v.get("id").and_then(Json::as_str).unwrap_or("default").to_string();
            Ok(Command::Remove { id })
        }
        "control" => {
            let action = v.get("action").and_then(Json::as_str).and_then(parse_open_cmd).ok_or_else(|| "missing control action".to_string())?;
            Ok(Command::Control { action })
        }
        _ => Err(format!("unknown connector message type '{kind}'")),
    }
}

/// Built-in default Custom Canvas shown when no external connector is active
/// and `%APPDATA%\Islet\connectors\default.json` is not present.
pub fn builtin_default_scene() -> Scene {
    let accent = Color::from_d2d(color::ACCENT);
    let text = Color::from_d2d(color::TEXT);
    let muted = Color::from_d2d(color::TEXT_2);
    let surface = Color::from_d2d(color::SURFACE);
    let hairline = Color::from_d2d(color::HAIRLINE);
    Scene {
        id: "__default".into(),
        title: "Custom".into(),
        width: 420.0,
        height: 172.0,
        background: Some(Fill::Linear {
            x1: 0.0,
            y1: 0.0,
            x2: 420.0,
            y2: 172.0,
            stops: vec![(0.0, Color::rgba(0.08, 0.07, 0.10, 1.0)), (1.0, Color::rgba(0.03, 0.03, 0.04, 1.0))],
        }),
        border: Some((hairline, 1.0)),
        ephemeral: false,
        born: Instant::now(),
        nodes: vec![
            // Breathing orbital ring on the left.
            Node::Circle {
                cx: 56.0,
                cy: 64.0,
                r: 26.0,
                fill: Some(Fill::Solid(accent.with_alpha(0.14))),
                stroke: Some(accent.with_alpha(0.35)),
                stroke_width: 1.5,
                opacity: 1.0,
                anims: vec![AnimSpec {
                    prop: "r".into(),
                    from: Some(AnimVal::Num(22.0)),
                    to: AnimVal::Num(28.0),
                    duration_ms: 2200,
                    delay_ms: 0,
                    easing: Easing::EaseInOut,
                    repeat: LoopMode::PingPong,
                }],
            },
            Node::Arc {
                cx: 56.0,
                cy: 64.0,
                r: 17.0,
                start_deg: 0.0,
                sweep_deg: 250.0,
                stroke: accent,
                track: Some(text.with_alpha(0.12)),
                stroke_width: 3.2,
                opacity: 1.0,
                anims: vec![AnimSpec {
                    prop: "start_deg".into(),
                    from: Some(AnimVal::Num(0.0)),
                    to: AnimVal::Num(360.0),
                    duration_ms: 3600,
                    delay_ms: 0,
                    easing: Easing::Linear,
                    repeat: LoopMode::Loop,
                }],
            },
            Node::Text {
                x: 98.0,
                y: 26.0,
                w: 296.0,
                text: "Custom Canvas".into(),
                style: Style::Title,
                align: TextAlign::Left,
                color: text,
                opacity: 1.0,
                trim: true,
                anims: Vec::new(),
            },
            Node::Text {
                x: 98.0,
                y: 50.0,
                w: 296.0,
                text: r"Pipe: \\.\pipe\islet-v1".into(),
                style: Style::Mono,
                align: TextAlign::Left,
                color: accent,
                opacity: 1.0,
                trim: true,
                anims: Vec::new(),
            },
            Node::Text {
                x: 98.0,
                y: 70.0,
                w: 296.0,
                text: "Send scenes from any language or edit default.json".into(),
                style: Style::Caption,
                align: TextAlign::Left,
                color: muted,
                opacity: 1.0,
                trim: true,
                anims: Vec::new(),
            },
            Node::Button {
                id: "__open_dir".into(),
                x: 24.0,
                y: 112.0,
                w: 180.0,
                h: 32.0,
                label: "Open connectors folder".into(),
                fill: surface,
                hover_fill: Some(accent.with_alpha(0.24)),
                text_color: text,
                radius: 16.0,
                stroke: Some(hairline),
                opacity: 1.0,
                anims: Vec::new(),
            },
            Node::Button {
                id: "__reload_default".into(),
                x: 216.0,
                y: 112.0,
                w: 180.0,
                h: 32.0,
                label: "Reload default.json".into(),
                fill: surface,
                hover_fill: Some(accent.with_alpha(0.24)),
                text_color: text,
                radius: 16.0,
                stroke: Some(hairline),
                opacity: 1.0,
                anims: Vec::new(),
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_and_named_colors() {
        let c = Color::parse("#ff8000").unwrap();
        assert!((c.r - 1.0).abs() < 0.01);
        assert!((c.g - 0.502).abs() < 0.01);
        assert_eq!(c.b, 0.0);
        assert_eq!(c.a, 1.0);

        let short = Color::parse("#0f84").unwrap();
        assert_eq!(short.r, 0.0);
        assert_eq!(short.g, 1.0);
        assert!(Color::parse("accent").is_some());
        assert!(Color::parse("nope").is_none());
    }

    #[test]
    fn animation_interpolation_and_pingpong() {
        let a = AnimSpec {
            prop: "w".into(),
            from: Some(AnimVal::Num(10.0)),
            to: AnimVal::Num(110.0),
            duration_ms: 1000,
            delay_ms: 0,
            easing: Easing::Linear,
            repeat: LoopMode::PingPong,
        };
        assert!((eval_num(std::slice::from_ref(&a), "w", 0.0, 500.0) - 60.0).abs() < 0.01);
        assert!((eval_num(std::slice::from_ref(&a), "w", 0.0, 1000.0) - 110.0).abs() < 0.01);
        assert!((eval_num(&[a], "w", 0.0, 1500.0) - 60.0).abs() < 0.01);
        assert!((Easing::Spring.eval(0.0) - 0.0).abs() < 1e-4);
        assert!((Easing::Spring.eval(1.0) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn clamps_scene_dimensions_and_parses_gradient_scene() {
        let raw = r##"{
            "type": "scene",
            "id": "demo",
            "width": 999,
            "height": 20,
            "background": {"type":"linear","x1":0,"y1":0,"x2":580,"y2":48,"stops":[{"offset":0,"color":"#112233"},{"offset":1,"color":"#445566"}]},
            "open": "custom",
            "nodes": [
                {"type":"round_rect","x":10,"y":10,"w":80,"h":24,"radius":8,"fill":"#ff0088","animate":{"prop":"w","to":160,"duration_ms":400,"easing":"spring"}},
                {"type":"ring","cx":100,"cy":24,"r":14,"value":0.75,"stroke":"ok"},
                {"type":"button","id":"go","x":200,"y":10,"w":80,"h":24,"label":"Go"}
            ]
        }"##;
        let Command::Scene { scene, open } = parse_command(raw).unwrap() else {
            panic!("expected scene command");
        };
        assert_eq!(scene.width, MAX_W);
        assert_eq!(scene.height, MIN_H);
        assert_eq!(open, Some(OpenCmd::Custom));
        assert!(matches!(scene.background, Some(Fill::Linear { .. })));
        assert_eq!(scene.nodes.len(), 3);
    }

    #[test]
    fn parses_capsule_priority_badge_and_width_clamping() {
        let raw = r##"{
            "type": "capsule",
            "id": "skinsick",
            "width": 500,
            "priority": "high",
            "left": { "icon": "moon", "color": "#38BDF8", "text": "24:59" },
            "badge": { "icon": "moon", "color": "#38BDF8", "text": "24:59" }
        }"##;
        let Command::Capsule { capsule: Some(cap), .. } = parse_command(raw).unwrap() else {
            panic!("expected capsule");
        };
        assert_eq!(cap.width, Some(280.0));
        assert_eq!(cap.priority, Priority::Progress);
        assert!(cap.badge.is_some());

        let omitted = r#"{"type":"capsule","id":"t","left":{"text":"12:00"}}"#;
        let Command::Capsule { capsule: Some(cap2), .. } = parse_command(omitted).unwrap() else {
            panic!("expected capsule");
        };
        assert_eq!(cap2.width, None);
        assert_eq!(cap2.priority, Priority::Tray);
    }
}
