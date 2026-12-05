//! Config: a tiny TOML subset parser plus the typed `Config` the app uses.
//!
//! Supported syntax: `[section]` / `[a.b]` headers, `key = value`, `#` comments,
//! basic strings ("..." with \" \\ \n \t \uXXXX escapes), literal strings ('...'),
//! integers (with `_` separators), floats, booleans and single-line arrays.
//! That covers everything `config.example.toml` uses without pulling in a crate.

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

/// Flat list of `section.key` → value, in file order. Later keys win.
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
                    // Copy one full UTF-8 sequence.
                    let start = self.i - 1;
                    let len = utf8_len(c);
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

fn utf8_len(first: u8) -> usize {
    match first {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

// ---------------------------------------------------------------------------
// Typed config
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MonitorChoice {
    Primary,
    /// 1-based index in system enumeration order.
    Index(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TopTaskbar {
    Overlay,
    Below,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trigger {
    Hover,
    Click,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ReduceMotion {
    System,
    On,
    Off,
}

/// Modifier bits match Win32 `MOD_*` values so they can be passed straight to RegisterHotKey.
#[derive(Clone, Copy, Debug, PartialEq)]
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
            return None; // A bare key would swallow normal typing.
        }
        Some(Hotkey { mods, vk })
    }
}

/// Which system changes get a pill. Each one is its own subscription, made
/// only while it's on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Alerts {
    /// Volume level and mute.
    pub volume: bool,
    /// The built-in display's brightness.
    pub brightness: bool,
    pub caps_lock: bool,
    /// The default sound output changed (headphones connected, etc.).
    pub output_device: bool,
    /// Lost or regained internet access.
    pub network: bool,
    /// Hide Windows' built-in volume & brightness popups so only Islet shows them.
    pub hide_system_osd: bool,
}

impl Default for Alerts {
    fn default() -> Self {
        Alerts {
            volume: true,
            brightness: true,
            caps_lock: true,
            output_device: true,
            network: true,
            hide_system_osd: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub monitor: MonitorChoice,
    pub top_taskbar: TopTaskbar,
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
    /// Now-playing (SMTC). Off = no worker thread, no subscriptions.
    pub media: bool,
    /// Tempstore tray (drop target, holding area).
    pub tray: bool,
    /// Minutes items stay in the tray; `None` keeps them until cleared.
    pub tray_ttl_min: Option<u32>,
    /// Battery pills and low-battery alerts.
    pub battery: bool,
    pub battery_low: u8,
    pub battery_critical: u8,
    /// Camera / microphone dots.
    pub privacy: bool,
    /// Pills for system changes (`[alerts]`).
    pub alerts: Alerts,
    /// Hide while a fullscreen app (game, video, slides) covers the monitor.
    pub hide_fullscreen: bool,
    /// Tuck the resting notch out of sight until the pointer reaches the top middle.
    pub auto_hide: bool,
    /// Claude usage widget (local Claude Code logs by default).
    pub claude: bool,
    pub claude_session_limit: Option<u64>,
    pub claude_weekly_limit: Option<u64>,
    /// Opt-in, experimental: live plan limits from Anthropic's usage endpoint.
    pub claude_live: bool,
    /// Show the session gauge in the resting capsule.
    pub claude_pin: bool,
    /// Frosted glass instead of a pitch-black notch.
    pub glass: bool,
    /// While music plays, tint the notch toward the album art's colour.
    pub album_tint: bool,
    /// A pair of googly eyes on the resting capsule that follow the pointer.
    pub googly_eyes: bool,
    /// Quick Share receiver: this PC appears in Android phones' share sheets.
    pub share: bool,
    /// Accept incoming transfers without asking. Off by default: anyone on the
    /// network could otherwise put files in your Downloads.
    pub share_auto_accept: bool,
    /// Where received files go; `None` = the Downloads folder.
    pub share_dir: Option<String>,
    /// Custom canvas & local Named Pipe connectors (`\\.\pipe\islet-v1`).
    pub connectors: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            monitor: MonitorChoice::Primary,
            top_taskbar: TopTaskbar::Overlay,
            idle_width: 170.0,
            idle_height: 32.0,
            hover_zone_width: 320.0,
            hover_zone_height: 36.0,
            expand_trigger: Trigger::Hover,
            hover_delay_ms: 120,
            collapse_delay_ms: 500,
            reduce_motion: ReduceMotion::System,
            hotkey: Hotkey::parse("Win+Alt+N"),
            autostart: false,
            media: true,
            tray: true,
            tray_ttl_min: Some(5),
            battery: true,
            battery_low: 20,
            battery_critical: 10,
            privacy: true,
            alerts: Alerts::default(),
            hide_fullscreen: true,
            auto_hide: false,
            claude: true,
            claude_session_limit: None,
            claude_weekly_limit: None,
            claude_live: false,
            claude_pin: true,
            glass: false,
            album_tint: false,
            googly_eyes: false,
            share: true,
            share_auto_accept: false,
            share_dir: None,
            connectors: true,
        }
    }
}

impl Config {
    /// Builds a config from parsed TOML. Unknown keys and out-of-range values
    /// fall back to defaults so a typo never stops the app from starting.
    pub fn from_table(t: &Table) -> Config {
        let d = Config::default();
        let clampf = |key: &str, def: f32, lo: f32, hi: f32| {
            t.float(key).map(|v| (v as f32).clamp(lo, hi)).unwrap_or(def)
        };
        let clampu = |key: &str, def: u32, lo: u32, hi: u32| {
            t.int(key).map(|v| v.clamp(lo as i64, hi as i64) as u32).unwrap_or(def)
        };
        let monitor = match t.get("display.monitor") {
            Some(Value::Int(i)) if *i >= 1 => MonitorChoice::Index(*i as u32),
            _ => d.monitor,
        };
        let top_taskbar = match t.str("display.top_taskbar") {
            Some("below") => TopTaskbar::Below,
            Some("overlay") => TopTaskbar::Overlay,
            _ => d.top_taskbar,
        };
        let expand_trigger = match t.str("behavior.expand_trigger") {
            Some("click") => Trigger::Click,
            Some("hover") => Trigger::Hover,
            _ => d.expand_trigger,
        };
        let reduce_motion = match t.get("behavior.reduce_motion") {
            Some(Value::Str(s)) if s == "on" => ReduceMotion::On,
            Some(Value::Str(s)) if s == "off" => ReduceMotion::Off,
            Some(Value::Bool(true)) => ReduceMotion::On,
            Some(Value::Bool(false)) => ReduceMotion::Off,
            _ => d.reduce_motion,
        };
        let hotkey = match t.str("behavior.hotkey") {
            Some("") | Some("none") => None,
            Some(s) => Hotkey::parse(s).or(d.hotkey),
            None => d.hotkey,
        };
        Config {
            monitor,
            top_taskbar,
            idle_width: clampf("notch.idle_width", d.idle_width, 80.0, 400.0),
            idle_height: clampf("notch.idle_height", d.idle_height, 16.0, 60.0),
            hover_zone_width: clampf("notch.hover_zone_width", d.hover_zone_width, 80.0, 600.0),
            hover_zone_height: clampf("notch.hover_zone_height", d.hover_zone_height, 16.0, 80.0),
            expand_trigger,
            hover_delay_ms: clampu("behavior.hover_delay_ms", d.hover_delay_ms, 0, 2000),
            collapse_delay_ms: clampu("behavior.collapse_delay_ms", d.collapse_delay_ms, 200, 60_000),
            reduce_motion,
            hotkey,
            autostart: t.bool("startup.autostart").unwrap_or(d.autostart),
            media: t.bool("features.media").unwrap_or(d.media),
            tray: t.bool("features.tray").unwrap_or(d.tray),
            tray_ttl_min: match t.int("tray.ttl_minutes") {
                Some(0) => None,
                Some(m) => Some(m.clamp(1, 30) as u32),
                None => d.tray_ttl_min,
            },
            battery: t.bool("features.battery").unwrap_or(d.battery),
            battery_low: clampu("battery.low_percent", d.battery_low as u32, 0, 99) as u8,
            battery_critical: clampu("battery.critical_percent", d.battery_critical as u32, 0, 99) as u8,
            privacy: t.bool("features.privacy").unwrap_or(d.privacy),
            alerts: Alerts {
                volume: t.bool("alerts.volume").unwrap_or(d.alerts.volume),
                brightness: t.bool("alerts.brightness").unwrap_or(d.alerts.brightness),
                caps_lock: t.bool("alerts.caps_lock").unwrap_or(d.alerts.caps_lock),
                output_device: t.bool("alerts.output_device").unwrap_or(d.alerts.output_device),
                network: t.bool("alerts.network").unwrap_or(d.alerts.network),
                hide_system_osd: t.bool("alerts.hide_system_osd").unwrap_or(d.alerts.hide_system_osd),
            },
            hide_fullscreen: t.bool("behavior.hide_in_fullscreen").unwrap_or(d.hide_fullscreen),
            auto_hide: t.bool("behavior.auto_hide").unwrap_or(d.auto_hide),
            claude: t.bool("features.claude").unwrap_or(d.claude),
            claude_session_limit: t.int("claude.session_limit_tokens").filter(|v| *v > 0).map(|v| v as u64),
            claude_weekly_limit: t.int("claude.weekly_limit_tokens").filter(|v| *v > 0).map(|v| v as u64),
            claude_live: t.bool("claude.live_limits").unwrap_or(d.claude_live),
            claude_pin: t.bool("claude.pin").unwrap_or(d.claude_pin),
            glass: t.bool("appearance.glass").unwrap_or(d.glass),
            album_tint: t.bool("appearance.album_tint").unwrap_or(d.album_tint),
            googly_eyes: t.bool("appearance.googly_eyes").unwrap_or(d.googly_eyes),
            share: t.bool("features.share").unwrap_or(d.share),
            share_auto_accept: t.bool("share.auto_accept").unwrap_or(d.share_auto_accept),
            share_dir: t.str("share.save_dir").map(str::trim).filter(|s| !s.is_empty()).map(str::to_string),
            connectors: t.bool("features.connectors").unwrap_or(d.connectors),
        }
    }

    pub fn from_str(src: &str) -> Result<Config, ParseError> {
        parse(src).map(|t| Config::from_table(&t))
    }

    pub fn dir() -> Option<std::path::PathBuf> {
        std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("Islet"))
    }

    /// Loads `%APPDATA%\Islet\config.toml`. Missing file → defaults.
    /// A file that fails to parse returns `Err` so the caller can keep the previous config.
    pub fn load() -> Result<Config, ParseError> {
        let Some(path) = Config::dir().map(|d| d.join("config.toml")) else {
            return Ok(Config::default());
        };
        match std::fs::read_to_string(&path) {
            Ok(src) => Config::from_str(src.trim_start_matches('\u{feff}')),
            Err(_) => Ok(Config::default()),
        }
    }

    /// Writes one `key = value` into `[section]` of config.toml, keeping
    /// everything else (comments included) as it is.
    pub fn save_value(section: &str, key: &str, value: &str) {
        let Some(dir) = Config::dir() else { return };
        let path = dir.join("config.toml");
        let src = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&path, set_value(&src, section, key, value));
    }
}

/// Text-level edit used by `Config::save_value`.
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
    let end = lines[start + 1..].iter().position(|l| l.trim_start().starts_with('[')).map(|i| start + 1 + i).unwrap_or(lines.len());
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
    fn parses_scalars_sections_and_comments() {
        let t = parse(
            r#"
            # comment
            top = 1
            [notch]
            idle_width = 180      # trailing comment
            ratio = 1.5
            name = "Is\"let\u00e9"
            raw = 'C:\path\here'
            on = true
            big = 1_000
            [a.b-c]
            list = [1, "two", false, ]
            "#,
        )
        .unwrap();
        assert_eq!(t.int("top"), Some(1));
        assert_eq!(t.int("notch.idle_width"), Some(180));
        assert_eq!(t.float("notch.ratio"), Some(1.5));
        assert_eq!(t.str("notch.name"), Some("Is\"leté"));
        assert_eq!(t.str("notch.raw"), Some(r"C:\path\here"));
        assert_eq!(t.bool("notch.on"), Some(true));
        assert_eq!(t.int("notch.big"), Some(1000));
        assert_eq!(
            t.get("a.b-c.list"),
            Some(&Value::Array(vec![Value::Int(1), Value::Str("two".into()), Value::Bool(false)]))
        );
    }

    #[test]
    fn hash_inside_string_is_not_a_comment() {
        let t = parse(r##"k = "a # b" # real comment"##).unwrap();
        assert_eq!(t.str("k"), Some("a # b"));
    }

    #[test]
    fn reports_errors_with_line_numbers() {
        assert_eq!(parse("a = 1\nb = \"open").unwrap_err().line, 2);
        assert_eq!(parse("[bad").unwrap_err().line, 1);
        assert!(parse("just text").is_err());
        assert!(parse("k = 1 2").is_err());
        assert!(parse("k = ").is_err());
    }

    #[test]
    fn later_keys_win() {
        let t = parse("a = 1\na = 2").unwrap();
        assert_eq!(t.int("a"), Some(2));
    }

    #[test]
    fn typed_config_defaults_and_clamping() {
        let c = Config::from_str("").unwrap();
        assert_eq!(c, Config::default());
        let c = Config::from_str(
            "[notch]\nidle_width = 5000\n[behavior]\ncollapse_delay_ms = 1\nexpand_trigger = \"click\"\nreduce_motion = true\n[display]\nmonitor = 2\ntop_taskbar = \"below\"",
        )
        .unwrap();
        assert_eq!(c.idle_width, 400.0);
        assert_eq!(c.collapse_delay_ms, 200);
        assert_eq!(c.expand_trigger, Trigger::Click);
        assert_eq!(c.reduce_motion, ReduceMotion::On);
        assert_eq!(c.monitor, MonitorChoice::Index(2));
        assert_eq!(c.top_taskbar, TopTaskbar::Below);
        let c = Config::from_str("[tray]\nttl_minutes = 0").unwrap();
        assert_eq!(c.tray_ttl_min, None);
        let c = Config::from_str("[tray]\nttl_minutes = 99").unwrap();
        assert_eq!(c.tray_ttl_min, Some(30));
    }

    #[test]
    fn unknown_enum_values_fall_back() {
        let c = Config::from_str("[behavior]\nexpand_trigger = \"wiggle\"\nhotkey = \"Nope+Q+W\"").unwrap();
        assert_eq!(c.expand_trigger, Trigger::Hover);
        assert_eq!(c.hotkey, Config::default().hotkey);
    }

    #[test]
    fn set_value_edits_in_place() {
        let src = "# top\n[claude]\n# keep me\npin = false\n[tray]\nttl_minutes = 5\n";
        assert_eq!(set_value(src, "claude", "pin", "true"), "# top\n[claude]\n# keep me\npin = true\n[tray]\nttl_minutes = 5\n");
        assert_eq!(set_value(src, "claude", "live_limits", "true"), "# top\n[claude]\nlive_limits = true\n# keep me\npin = false\n[tray]\nttl_minutes = 5\n");
        assert_eq!(set_value("", "claude", "pin", "true"), "[claude]\npin = true\n");
        assert_eq!(set_value("a = 1", "claude", "pin", "true"), "a = 1\n\n[claude]\npin = true\n");
    }

    #[test]
    fn hotkeys() {
        assert_eq!(Hotkey::parse("Win+Alt+N"), Some(Hotkey { mods: MOD_WIN | MOD_ALT, vk: b'N' as u32 }));
        assert_eq!(Hotkey::parse("ctrl + shift + f12"), Some(Hotkey { mods: MOD_CONTROL | MOD_SHIFT, vk: 0x7B }));
        assert_eq!(Hotkey::parse("Alt+Space").map(|h| h.vk), Some(0x20));
        assert_eq!(Hotkey::parse("N"), None);
        assert_eq!(Hotkey::parse("Alt+F25"), None);
        assert_eq!(Hotkey::parse("Alt+A+B"), None);
        let c = Config::from_str("[behavior]\nhotkey = \"none\"").unwrap();
        assert_eq!(c.hotkey, None);
    }

    #[test]
    fn hide_system_osd_flag() {
        assert!(!Config::default().alerts.hide_system_osd);
        let c = Config::from_str("[alerts]\nhide_system_osd = true").unwrap();
        assert!(c.alerts.hide_system_osd);
    }
}
