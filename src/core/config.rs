//! Zero-dependency TOML subset parser plus typed `Config` for Islet 0.2.
//! Preserves comments and formatting on `save_value` edits.

use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Array(Vec<Value>),
}

#[derive(Debug, PartialEq)]
pub struct ParseError {
    pub line: usize,
    pub msg: &'static str,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.msg)
    }
}

#[derive(Debug, Default)]
pub struct Table {
    entries: Vec<(String, Value)>,
}

impl Table {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn str(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(Value::Str(s)) => Some(s),
            _ => None,
        }
    }
    pub fn int(&self, key: &str) -> Option<i64> {
        match self.get(key) {
            Some(Value::Int(i)) => Some(*i),
            Some(Value::Float(f)) => Some(*f as i64),
            _ => None,
        }
    }
    pub fn float(&self, key: &str) -> Option<f64> {
        match self.get(key) {
            Some(Value::Float(f)) => Some(*f),
            Some(Value::Int(i)) => Some(*i as f64),
            _ => None,
        }
    }
    pub fn bool(&self, key: &str) -> Option<bool> {
        match self.get(key) {
            Some(Value::Bool(b)) => Some(*b),
            _ => None,
        }
    }
    pub fn str_array(&self, key: &str) -> Option<Vec<String>> {
        match self.get(key) {
            Some(Value::Array(items)) => Some(
                items
                    .iter()
                    .filter_map(|v| match v {
                        Value::Str(s) => Some(s.trim().to_string()),
                        _ => None,
                    })
                    .filter(|s| !s.is_empty())
                    .collect(),
            ),
            _ => None,
        }
    }
}

pub fn parse(src: &str) -> Result<Table, ParseError> {
    let mut table = Table::default();
    let mut section = String::new();
    for (i, raw) in src.lines().enumerate() {
        let line_no = i + 1;
        let err = |msg| ParseError { line: line_no, msg };
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let end = rest.find(']').ok_or(err("unclosed section header"))?;
            let name = rest[..end].trim();
            if name.is_empty() || !name.split('.').all(is_bare_key) {
                return Err(err("invalid section name"));
            }
            let tail = rest[end + 1..].trim();
            if !tail.is_empty() && !tail.starts_with('#') {
                return Err(err("unexpected text after section header"));
            }
            section = name.to_string();
            continue;
        }
        let eq = line.find('=').ok_or(err("expected key = value"))?;
        let key = line[..eq].trim();
        if !is_bare_key(key) {
            return Err(err("invalid key"));
        }
        let mut cur = Cursor { s: &line.as_bytes()[eq + 1..], i: 0 };
        cur.ws();
        let value = cur.value().map_err(err)?;
        cur.ws();
        if !(cur.done() || cur.peek() == Some(b'#')) {
            return Err(err("unexpected text after value"));
        }
        let full = if section.is_empty() { key.to_string() } else { format!("{section}.{key}") };
        table.entries.push((full, value));
    }
    Ok(table)
}

fn is_bare_key(k: &str) -> bool {
    !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

struct Cursor<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn done(&self) -> bool {
        self.i >= self.s.len()
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.i += 1;
        }
    }
    fn value(&mut self) -> Result<Value, &'static str> {
        match self.peek() {
            Some(b'"') => self.basic_string().map(Value::Str),
            Some(b'\'') => self.literal_string().map(Value::Str),
            Some(b'[') => self.array(),
            Some(b't' | b'f') => self.boolean(),
            Some(_) => self.number(),
            None => Err("missing value"),
        }
    }
    fn basic_string(&mut self) -> Result<String, &'static str> {
        self.i += 1;
        let mut out = String::new();
        loop {
            let c = self.peek().ok_or("unterminated string")?;
            self.i += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    let e = self.peek().ok_or("unterminated escape")?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'n' => out.push('\n'),
                        b't' => out.push('\t'),
                        b'r' => out.push('\r'),
                        b'u' => {
                            let hex = self.s.get(self.i..self.i + 4).ok_or("bad \\u escape")?;
                            let hex = std::str::from_utf8(hex).map_err(|_| "bad \\u escape")?;
                            let cp = u32::from_str_radix(hex, 16).map_err(|_| "bad \\u escape")?;
                            out.push(char::from_u32(cp).ok_or("bad \\u escape")?);
                            self.i += 4;
                        }
                        _ => return Err("unknown escape"),
                    }
                }
                _ => {
                    let start = self.i - 1;
                    let len = match c {
                        0x00..=0x7F => 1,
                        0xC0..=0xDF => 2,
                        0xE0..=0xEF => 3,
                        _ => 4,
                    };
                    let bytes = self.s.get(start..start + len).ok_or("invalid utf-8")?;
                    out.push_str(std::str::from_utf8(bytes).map_err(|_| "invalid utf-8")?);
                    self.i = start + len;
                }
            }
        }
    }
    fn literal_string(&mut self) -> Result<String, &'static str> {
        self.i += 1;
        let start = self.i;
        while let Some(c) = self.peek() {
            if c == b'\'' {
                let s = std::str::from_utf8(&self.s[start..self.i]).map_err(|_| "invalid utf-8")?;
                self.i += 1;
                return Ok(s.to_string());
            }
            self.i += 1;
        }
        Err("unterminated string")
    }
    fn array(&mut self) -> Result<Value, &'static str> {
        self.i += 1;
        let mut items = Vec::new();
        loop {
            self.ws();
            if self.peek() == Some(b']') {
                self.i += 1;
                return Ok(Value::Array(items));
            }
            items.push(self.value()?);
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {}
                _ => return Err("expected , or ] in array"),
            }
        }
    }
    fn boolean(&mut self) -> Result<Value, &'static str> {
        let rest = &self.s[self.i..];
        if rest.starts_with(b"true") {
            self.i += 4;
            Ok(Value::Bool(true))
        } else if rest.starts_with(b"false") {
            self.i += 5;
            Ok(Value::Bool(false))
        } else {
            Err("invalid value")
        }
    }
    fn number(&mut self) -> Result<Value, &'static str> {
        let start = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.' | b'_')) {
            self.i += 1;
        }
        let text: String = std::str::from_utf8(&self.s[start..self.i])
            .map_err(|_| "invalid number")?
            .chars()
            .filter(|&c| c != '_')
            .collect();
        if text.is_empty() {
            return Err("invalid value");
        }
        if let Ok(i) = text.parse::<i64>() {
            return Ok(Value::Int(i));
        }
        text.parse::<f64>().map(Value::Float).map_err(|_| "invalid number")
    }
}

// ---------------------------------------------------------------------------
// Typed config
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonitorChoice {
    Primary,
    Index(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopTaskbar {
    Overlay,
    Below,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Hover,
    Click,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReduceMotion {
    System,
    On,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderBackend {
    Auto,
    Hardware,
    Warp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccentMode {
    Off,
    Gold,
    Liquid,
}

impl AccentMode {
    pub fn as_str(self) -> &'static str {
        match self {
            AccentMode::Off => "off",
            AccentMode::Gold => "gold",
            AccentMode::Liquid => "liquid",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "white" | "mono" => Some(AccentMode::Off),
            "gold" | "static" => Some(AccentMode::Gold),
            "liquid" | "liquid_gold" => Some(AccentMode::Liquid),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiPin {
    Auto,
    Antigravity,
    Claude,
    Codex,
    None,
}

impl AiPin {
    pub fn as_str(self) -> &'static str {
        match self {
            AiPin::Auto => "auto",
            AiPin::Antigravity => "antigravity",
            AiPin::Claude => "claude",
            AiPin::Codex => "codex",
            AiPin::None => "none",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(AiPin::Auto),
            "antigravity" => Some(AiPin::Antigravity),
            "claude" => Some(AiPin::Claude),
            "codex" => Some(AiPin::Codex),
            "none" | "off" | "" => Some(AiPin::None),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub mods: u32,
    pub vk: u32,
}

pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;

impl Hotkey {
    pub fn parse(s: &str) -> Option<Hotkey> {
        let mut mods = 0;
        let mut vk = None;
        for part in s.split('+').map(str::trim) {
            match part.to_ascii_lowercase().as_str() {
                "win" | "super" | "meta" => mods |= MOD_WIN,
                "alt" => mods |= MOD_ALT,
                "ctrl" | "control" => mods |= MOD_CONTROL,
                "shift" => mods |= MOD_SHIFT,
                "space" => vk = Some(0x20),
                key => {
                    if vk.is_some() {
                        return None;
                    }
                    let b = key.as_bytes();
                    vk = Some(match b {
                        [c] if c.is_ascii_alphanumeric() => c.to_ascii_uppercase() as u32,
                        [b'f', rest @ ..] if !rest.is_empty() => {
                            let n: u32 = std::str::from_utf8(rest).ok()?.parse().ok()?;
                            if !(1..=24).contains(&n) {
                                return None;
                            }
                            0x70 + n - 1
                        }
                        _ => return None,
                    });
                }
            }
        }
        let vk = vk?;
        if mods == 0 {
            return None;
        }
        Some(Hotkey { mods, vk })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hooks {
    pub volume: bool,
    pub brightness: bool,
    pub keyboard_light: bool,
    pub lock_keys: bool,
    pub output_device: bool,
    pub network: bool,
    pub notifications: bool,
    pub hide_system_osd: bool,
}

impl Default for Hooks {
    fn default() -> Self {
        Hooks {
            volume: true,
            brightness: true,
            keyboard_light: true,
            lock_keys: true,
            output_device: true,
            network: true,
            notifications: true,
            hide_system_osd: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub monitor: MonitorChoice,
    pub top_taskbar: TopTaskbar,
    pub render_backend: RenderBackend,
    pub bulk_mode: bool,
    pub accent_mode: AccentMode,
    pub glass: bool,
    pub album_tint: bool,
    pub googly_eyes: bool,
    pub idle_clock: bool,
    pub idle_width: f32,
    pub idle_height: f32,
    pub hover_zone_width: f32,
    pub hover_zone_height: f32,
    pub expand_trigger: Trigger,
    pub hover_delay_ms: u32,
    pub collapse_delay_ms: u32,
    pub reduce_motion: ReduceMotion,
    pub hotkey: Option<Hotkey>,
    pub autostart: bool,
    pub auto_hide: bool,
    pub hide_fullscreen: bool,
    pub media: bool,
    pub lyrics_enabled: bool,
    pub calendar_feeds: Vec<String>,
    pub tray: bool,
    pub tray_ttl_min: Option<u32>,
    pub battery: bool,
    pub battery_low: u8,
    pub battery_critical: u8,
    pub privacy: bool,
    pub hooks: Hooks,
    pub ai_enabled: bool,
    pub ai_pin: AiPin,
    pub antigravity_session_limit: Option<u64>,
    pub antigravity_weekly_limit: Option<u64>,
    pub claude_session_limit: Option<u64>,
    pub claude_weekly_limit: Option<u64>,
    pub claude_oauth: bool,
    pub share: bool,
    pub share_auto_accept: bool,
    pub share_dir: Option<String>,
    pub connectors: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            monitor: MonitorChoice::Primary,
            top_taskbar: TopTaskbar::Below,
            render_backend: RenderBackend::Auto,
            bulk_mode: false,
            accent_mode: AccentMode::Liquid,
            glass: false,
            album_tint: false,
            googly_eyes: true,
            idle_clock: false,
            idle_width: 180.0,
            idle_height: 34.0,
            hover_zone_width: 300.0,
            hover_zone_height: 38.0,
            expand_trigger: Trigger::Hover,
            hover_delay_ms: 35,
            collapse_delay_ms: 240,
            reduce_motion: ReduceMotion::System,
            hotkey: Hotkey::parse("Win+Alt+N"),
            autostart: false,
            auto_hide: false,
            hide_fullscreen: true,
            media: true,
            lyrics_enabled: true,
            calendar_feeds: Vec::new(),
            tray: true,
            tray_ttl_min: Some(60),
            battery: true,
            battery_low: 20,
            battery_critical: 10,
            privacy: true,
            hooks: Hooks::default(),
            ai_enabled: true,
            ai_pin: AiPin::None,
            antigravity_session_limit: None,
            antigravity_weekly_limit: None,
            claude_session_limit: None,
            claude_weekly_limit: None,
            claude_oauth: false,
            share: true,
            share_auto_accept: false,
            share_dir: None,
            connectors: true,
        }
    }
}

impl Config {
    pub fn from_table(t: &Table) -> Config {
        let d = Config::default();
        let clampf = |key: &str, def: f32, lo: f32, hi: f32| {
            t.float(key).map(|v| (v as f32).clamp(lo, hi)).unwrap_or(def)
        };
        let clampu = |key: &str, def: u32, lo: u32, hi: u32| {
            t.int(key).map(|v| v.clamp(lo as i64, hi as i64) as u32).unwrap_or(def)
        };
        let opt_bool = |keys: &[&str], def: bool| -> bool {
            for k in keys {
                if let Some(b) = t.bool(k) {
                    return b;
                }
            }
            def
        };

        let monitor = match t.get("general.monitor").or_else(|| t.get("display.monitor")) {
            Some(Value::Int(i)) if *i >= 1 => MonitorChoice::Index(*i as u32),
            _ => d.monitor,
        };
        let top_taskbar = match t.str("general.top_taskbar").or_else(|| t.str("display.top_taskbar")) {
            Some("below") => TopTaskbar::Below,
            Some("overlay") => TopTaskbar::Overlay,
            _ => d.top_taskbar,
        };
        let render_backend = match t.str("render.backend").map(str::to_ascii_lowercase).as_deref() {
            Some("hardware") | Some("hw") | Some("igpu") => RenderBackend::Hardware,
            Some("warp") | Some("software") => RenderBackend::Warp,
            Some("auto") => RenderBackend::Auto,
            _ => d.render_backend,
        };
        let accent_mode = t.str("style.accent").and_then(AccentMode::parse).unwrap_or(d.accent_mode);
        let ai_pin = t.str("ai.pin").and_then(AiPin::parse).unwrap_or(d.ai_pin);
        let expand_trigger = match t.str("behavior.expand_trigger") {
            Some("click") => Trigger::Click,
            Some("hover") => Trigger::Hover,
            _ => match t.bool("feel.hover_expands") {
                Some(false) => Trigger::Click,
                Some(true) => Trigger::Hover,
                None => d.expand_trigger,
            },
        };
        let reduce_motion = match t.get("feel.reduce_motion").or_else(|| t.get("behavior.reduce_motion")) {
            Some(Value::Str(s)) if s == "on" => ReduceMotion::On,
            Some(Value::Str(s)) if s == "off" => ReduceMotion::Off,
            Some(Value::Bool(true)) => ReduceMotion::On,
            Some(Value::Bool(false)) => ReduceMotion::Off,
            _ => d.reduce_motion,
        };
        let hotkey = match t.str("general.hotkey").or_else(|| t.str("behavior.hotkey")) {
            Some("") | Some("none") => None,
            Some(s) => Hotkey::parse(s).or(d.hotkey),
            None => d.hotkey,
        };

        Config {
            monitor,
            top_taskbar,
            render_backend,
            bulk_mode: opt_bool(&["layout.bulk_mode", "style.bulk_mode"], d.bulk_mode),
            accent_mode,
            glass: opt_bool(&["style.glass", "appearance.glass"], d.glass),
            album_tint: opt_bool(&["style.album_tint", "appearance.album_tint"], d.album_tint),
            googly_eyes: opt_bool(&["style.googly_eyes", "appearance.googly_eyes"], d.googly_eyes),
            idle_clock: opt_bool(&["style.idle_clock", "appearance.idle_clock"], d.idle_clock),
            idle_width: clampf("notch.idle_width", d.idle_width, 120.0, 360.0),
            idle_height: clampf("notch.idle_height", d.idle_height, 24.0, 48.0),
            hover_zone_width: clampf("notch.hover_zone_width", d.hover_zone_width, 120.0, 600.0),
            hover_zone_height: clampf("notch.hover_zone_height", d.hover_zone_height, 24.0, 80.0),
            expand_trigger,
            hover_delay_ms: t
                .int("feel.hover_delay_ms")
                .or_else(|| t.int("behavior.hover_delay_ms"))
                .map(|v| v.clamp(0, 2000) as u32)
                .unwrap_or(d.hover_delay_ms),
            collapse_delay_ms: t
                .int("feel.collapse_delay_ms")
                .or_else(|| t.int("behavior.collapse_delay_ms"))
                .map(|v| v.clamp(150, 60_000) as u32)
                .unwrap_or(d.collapse_delay_ms),
            reduce_motion,
            hotkey,
            autostart: opt_bool(&["general.autostart", "startup.autostart"], d.autostart),
            auto_hide: opt_bool(&["feel.auto_hide", "behavior.auto_hide"], d.auto_hide),
            hide_fullscreen: opt_bool(&["feel.hide_fullscreen", "behavior.hide_in_fullscreen"], d.hide_fullscreen),
            media: opt_bool(&["features.media"], d.media),
            lyrics_enabled: opt_bool(&["lyrics.enabled"], d.lyrics_enabled),
            calendar_feeds: t.str_array("calendar.feeds").unwrap_or(d.calendar_feeds),
            tray: opt_bool(&["features.tray"], d.tray),
            tray_ttl_min: match t.int("tray.ttl_minutes") {
                Some(0) => None,
                Some(m) => Some(m.clamp(1, 240) as u32),
                None => d.tray_ttl_min,
            },
            battery: opt_bool(&["battery.alerts", "features.battery"], d.battery),
            battery_low: clampu("battery.low_pct", t.int("battery.low_percent").unwrap_or(d.battery_low as i64) as u32, 0, 99) as u8,
            battery_critical: clampu("battery.critical_pct", t.int("battery.critical_percent").unwrap_or(d.battery_critical as i64) as u32, 0, 99) as u8,
            privacy: opt_bool(&["privacy.dots", "features.privacy"], d.privacy),
            hooks: Hooks {
                volume: opt_bool(&["hooks.volume", "alerts.volume"], d.hooks.volume),
                brightness: opt_bool(&["hooks.brightness", "alerts.brightness"], d.hooks.brightness),
                keyboard_light: opt_bool(&["hooks.keyboard_light"], d.hooks.keyboard_light),
                lock_keys: opt_bool(&["hooks.lock_keys", "alerts.caps_lock"], d.hooks.lock_keys),
                output_device: opt_bool(&["hooks.output_device", "alerts.output_device"], d.hooks.output_device),
                network: opt_bool(&["hooks.network", "alerts.network"], d.hooks.network),
                notifications: opt_bool(&["hooks.notifications"], d.hooks.notifications),
                hide_system_osd: opt_bool(&["hooks.hide_system_osd", "alerts.hide_system_osd"], d.hooks.hide_system_osd),
            },
            ai_enabled: opt_bool(&["ai.enabled", "features.claude"], d.ai_enabled),
            ai_pin,
            antigravity_session_limit: t.int("ai.antigravity_session_limit").filter(|v| *v > 0).map(|v| v as u64),
            antigravity_weekly_limit: t.int("ai.antigravity_weekly_limit").filter(|v| *v > 0).map(|v| v as u64),
            claude_session_limit: t.int("ai.claude_session_limit").or_else(|| t.int("claude.session_limit_tokens")).filter(|v| *v > 0).map(|v| v as u64),
            claude_weekly_limit: t.int("ai.claude_weekly_limit").or_else(|| t.int("claude.weekly_limit_tokens")).filter(|v| *v > 0).map(|v| v as u64),
            claude_oauth: opt_bool(&["ai.claude_oauth", "claude.live_limits"], d.claude_oauth),
            share: opt_bool(&["share.enabled", "features.share"], d.share),
            share_auto_accept: opt_bool(&["share.auto_accept"], d.share_auto_accept),
            share_dir: t.str("share.folder").or_else(|| t.str("share.save_dir")).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string),
            connectors: opt_bool(&["features.connectors"], d.connectors),
        }
    }

    pub fn from_str(src: &str) -> Result<Config, ParseError> {
        parse(src).map(|t| Config::from_table(&t))
    }

    pub fn dir() -> Option<std::path::PathBuf> {
        std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("Islet"))
    }

    pub fn local_dir() -> Option<std::path::PathBuf> {
        std::env::var_os("LOCALAPPDATA").map(|a| std::path::PathBuf::from(a).join("Islet"))
    }

    pub fn load() -> Result<Config, ParseError> {
        let Some(path) = Config::dir().map(|d| d.join("config.toml")) else {
            return Ok(Config::default());
        };
        match std::fs::read_to_string(&path) {
            Ok(src) => Config::from_str(src.trim_start_matches('\u{feff}')),
            Err(_) => Ok(Config::default()),
        }
    }

    pub fn save_value(section: &str, key: &str, value: &str) {
        let Some(dir) = Config::dir() else { return };
        let path = dir.join("config.toml");
        let src = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&path, set_value(&src, section, key, value));
    }

    pub fn effective_reduce_motion(&self) -> bool {
        match self.reduce_motion {
            ReduceMotion::On => true,
            ReduceMotion::Off => false,
            ReduceMotion::System => !crate::sys::system_animations_enabled(),
        }
    }
}

pub fn set_value(src: &str, section: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = src.lines().map(str::to_string).collect();
    let header = format!("[{section}]");
    let line = format!("{key} = {value}");
    let Some(start) = lines.iter().position(|l| l.trim() == header) else {
        if !lines.is_empty() && !lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(header);
        lines.push(line);
        return lines.join("\n") + "\n";
    };
    let end = lines[start + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .map(|i| start + 1 + i)
        .unwrap_or(lines.len());
    let existing = (start + 1..end).find(|&i| {
        let t = lines[i].trim_start();
        t.starts_with(key) && t[key.len()..].trim_start().starts_with('=')
    });
    match existing {
        Some(i) => lines[i] = line,
        None => lines.insert(start + 1, line),
    }
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_new_sections_and_defaults() {
        let d = Config::from_str("").unwrap();
        assert_eq!(d.accent_mode, AccentMode::Liquid);
        assert!(!d.bulk_mode);
        assert!(d.hooks.lock_keys);
        assert_eq!(d.render_backend, RenderBackend::Auto);

        let c = Config::from_str(
            r#"
            [render]
            backend = "warp"
            [layout]
            bulk_mode = true
            [style]
            accent = "gold"
            glass = true
            [hooks]
            hide_system_osd = true
            notifications = false
            [calendar]
            feeds = ["https://example.com/cal.ics", 'C:\Users\me\work.ics']
            [ai]
            pin = "claude"
            "#,
        )
        .unwrap();
        assert_eq!(c.render_backend, RenderBackend::Warp);
        assert!(c.bulk_mode);
        assert_eq!(c.accent_mode, AccentMode::Gold);
        assert!(c.glass);
        assert!(c.hooks.hide_system_osd);
        assert!(!c.hooks.notifications);
        assert_eq!(c.calendar_feeds.len(), 2);
        assert_eq!(c.ai_pin, AiPin::Claude);
    }

    #[test]
    fn backward_compat_with_v01_keys() {
        let c = Config::from_str(
            "[appearance]\nglass = true\nalbum_tint = true\n[alerts]\nhide_system_osd = true\n[behavior]\nexpand_trigger = \"click\"\n",
        )
        .unwrap();
        assert!(c.glass);
        assert!(c.album_tint);
        assert!(c.hooks.hide_system_osd);
        assert_eq!(c.expand_trigger, Trigger::Click);
    }

    #[test]
    fn set_value_preserves_comments() {
        let src = "# header\n[style]\n# keep\naccent = \"liquid\"\n[layout]\nbulk_mode = false\n";
        let out = set_value(src, "style", "accent", "\"gold\"");
        assert!(out.contains("# keep\naccent = \"gold\""));
        let out2 = set_value(&out, "style", "glass", "true");
        assert!(out2.contains("glass = true"));
    }

    #[test]
    fn hotkeys_parse() {
        assert_eq!(Hotkey::parse("Win+Alt+N"), Some(Hotkey { mods: MOD_WIN | MOD_ALT, vk: b'N' as u32 }));
        assert_eq!(Hotkey::parse("ctrl + shift + f12"), Some(Hotkey { mods: MOD_CONTROL | MOD_SHIFT, vk: 0x7B }));
        assert_eq!(Hotkey::parse("N"), None);
    }
}
