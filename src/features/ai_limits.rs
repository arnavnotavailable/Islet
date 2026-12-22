//! Unified switchable AI quota hub showing **% left** in rings/bars plus a
//! dedicated **Tokens used** statistic:
//! - **Antigravity**: incremental streaming local scanner over
//!   `%USERPROFILE%\.gemini\antigravity\brain\<id>\.system_generated\logs\transcript.jsonl`
//!   (derives `% left` against configurable `[ai]` 5h/7d token budgets, and accepts
//!   exact `% left` overrides via `%APPDATA%\Islet\ai_quotas.json` or Connectors v2).
//! - **Claude**: local JSONL logs under `%USERPROFILE%\.claude\projects` + opt-in live OAuth.
//! - **Codex**: documented `%APPDATA%\Islet\ai_quotas.json` or Connectors v2 `"template": "quota"` feeds.

use crate::core::config::{AiPin, Config};
use crate::features::claude_usage::{
    fmt_reset_short, fmt_tokens, now_unix_ms, parse_iso, Meter, Usage,
};
use crate::features::connectors::json::{parse as parse_json, Json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const WM_APP_AG: u32 = WM_APP + 51;

const HOUR_MS: i64 = 3_600_000;
const SESSION_MS: i64 = 5 * HOUR_MS;
const WEEK_MS: i64 = 7 * 24 * HOUR_MS;

/// Realistic default 5h/7d token budgets for deriving `% left` from local transcripts
/// when explicit limits aren't set in `[ai]` of `config.toml` (overrideable anytime).
pub const DEFAULT_AG_SESSION_LIMIT: u64 = 25_000_000;
pub const DEFAULT_AG_WEEKLY_LIMIT: u64 = 150_000_000;
pub const DEFAULT_CLAUDE_SESSION_LIMIT: u64 = 25_000_000;
pub const DEFAULT_CLAUDE_WEEKLY_LIMIT: u64 = 150_000_000;

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderQuota {
    pub id: String,
    pub name: String,
    /// Remaining quota percentage `0.0 ..= 100.0` (`100%` = full quota left).
    pub session_left_pct: Option<f32>,
    pub weekly_left_pct: Option<f32>,
    pub session_tokens: u64,
    pub weekly_tokens: u64,
    pub session_reset: String,
    pub weekly_reset: String,
    pub status: String,
    pub source: String,
}

impl ProviderQuota {
    /// Lowest remaining percentage across session & weekly (used to prioritize `AiPin::Auto`).
    pub fn min_left_pct(&self) -> f32 {
        match (self.session_left_pct, self.weekly_left_pct) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => 100.0,
        }
    }

    pub fn has_data(&self) -> bool {
        self.session_left_pct.is_some() || self.weekly_left_pct.is_some()
    }

    /// Ring center label: always `% left` (e.g. `"70%"`) when data is available, else `"—"`.
    pub fn ring_label(&self, meter_t: f32) -> String {
        match self.session_left_pct.or(self.weekly_left_pct) {
            Some(v) => format!("{}%", (v * meter_t).round().clamp(0.0, 100.0) as i32),
            None => "—".into(),
        }
    }

    pub fn session_bar_frac(&self) -> f32 {
        self.session_left_pct.map(|v| (v / 100.0).clamp(0.0, 1.0)).unwrap_or(0.0)
    }

    pub fn weekly_bar_frac(&self) -> f32 {
        self.weekly_left_pct.map(|v| (v / 100.0).clamp(0.0, 1.0)).unwrap_or(0.0)
    }

    pub fn session_right_label(&self) -> String {
        match self.session_left_pct {
            Some(v) if self.session_reset != "—" => format!("{}% · {}", v.round() as i32, self.session_reset),
            Some(v) => format!("{}%", v.round() as i32),
            None => self.session_reset.clone(),
        }
    }

    pub fn weekly_right_label(&self) -> String {
        match self.weekly_left_pct {
            Some(v) if self.weekly_reset != "—" => format!("{}% · {}", v.round() as i32, self.weekly_reset),
            Some(v) => format!("{}%", v.round() as i32),
            None => self.weekly_reset.clone(),
        }
    }

    /// Dedicated "Tokens used" value shown as a separate statistic below the bars.
    pub fn tokens_used_value(&self) -> String {
        if self.session_tokens > 0 || self.weekly_tokens > 0 {
            format!("{} (5h) · {} (7d)", fmt_tokens(self.session_tokens), fmt_tokens(self.weekly_tokens))
        } else {
            self.status.clone()
        }
    }

    pub fn from_antigravity(u: &Usage, session_limit: Option<u64>, weekly_limit: Option<u64>) -> Self {
        let s_lim = session_limit.unwrap_or(DEFAULT_AG_SESSION_LIMIT).max(1);
        let w_lim = weekly_limit.unwrap_or(DEFAULT_AG_WEEKLY_LIMIT).max(1);
        // When `u.live` is true (from official `agy usage --json`), `Meter.frac` stores
        // the EXACT `remaining_fraction` (0.0..=1.0). Otherwise fall back to local token estimate.
        let session_left_pct = if u.live {
            u.session.frac.map(|f| (f * 100.0).clamp(0.0, 100.0))
        } else if u.found_logs {
            let s_used = (u.session.tokens as f64 / s_lim as f64) * 100.0;
            Some((100.0 - s_used).clamp(0.0, 100.0) as f32)
        } else {
            None
        };
        let weekly_left_pct = if u.live {
            u.week.frac.map(|f| (f * 100.0).clamp(0.0, 100.0))
        } else if u.found_logs {
            let w_used = (u.week.tokens as f64 / w_lim as f64) * 100.0;
            Some((100.0 - w_used).clamp(0.0, 100.0) as f32)
        } else {
            None
        };
        let session_reset = u
            .session
            .resets_at
            .map(fmt_reset_short)
            .unwrap_or_else(|| if u.live || u.found_logs { "5h".into() } else { "—".into() });
        let weekly_reset = u
            .week
            .resets_at
            .map(fmt_reset_short)
            .unwrap_or_else(|| if u.live || u.found_logs { "7d".into() } else { "—".into() });
        ProviderQuota {
            id: "antigravity".into(),
            name: "Antigravity".into(),
            session_left_pct,
            weekly_left_pct,
            session_tokens: u.session.tokens,
            weekly_tokens: u.week.tokens,
            session_reset,
            weekly_reset,
            status: if u.live {
                "Live · agy usage".into()
            } else if u.found_logs {
                "Local transcripts".into()
            } else {
                "No Antigravity data".into()
            },
            source: if u.live { "agy_cli".into() } else { "antigravity_logs".into() },
        }
    }

    pub fn from_claude(u: &Usage, session_limit: Option<u64>, weekly_limit: Option<u64>) -> Self {
        let s_lim = session_limit.unwrap_or(DEFAULT_CLAUDE_SESSION_LIMIT).max(1);
        let w_lim = weekly_limit.unwrap_or(DEFAULT_CLAUDE_WEEKLY_LIMIT).max(1);
        // Live OAuth `frac` is utilization (used 0..1) -> convert to `% left`.
        let session_left_pct = u
            .session
            .frac
            .map(|f| ((1.0 - f) * 100.0).clamp(0.0, 100.0))
            .or_else(|| {
                u.found_logs
                    .then(|| (100.0 - (u.session.tokens as f64 / s_lim as f64) * 100.0).clamp(0.0, 100.0) as f32)
            });
        let weekly_left_pct = u
            .week
            .frac
            .map(|f| ((1.0 - f) * 100.0).clamp(0.0, 100.0))
            .or_else(|| {
                u.found_logs
                    .then(|| (100.0 - (u.week.tokens as f64 / w_lim as f64) * 100.0).clamp(0.0, 100.0) as f32)
            });
        let session_reset = u
            .session
            .resets_at
            .map(fmt_reset_short)
            .unwrap_or_else(|| if u.found_logs { "5h".into() } else { "—".into() });
        let weekly_reset = u
            .week
            .resets_at
            .map(fmt_reset_short)
            .unwrap_or_else(|| if u.found_logs { "7d".into() } else { "—".into() });
        ProviderQuota {
            id: "claude".into(),
            name: "Claude".into(),
            session_left_pct,
            weekly_left_pct,
            session_tokens: u.session.tokens,
            weekly_tokens: u.week.tokens,
            session_reset,
            weekly_reset,
            status: if u.live {
                "Live OAuth".into()
            } else if u.found_logs {
                "Local Claude logs".into()
            } else {
                "No local Claude logs".into()
            },
            source: "claude_usage".into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Antigravity local transcript watcher (streaming 16 KB buffer — zero RAM spikes)
// ---------------------------------------------------------------------------

fn str_field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\":\"");
    let i = line.find(&pat)? + pat.len();
    let end = line[i..].find('"')?;
    Some(&line[i..i + end])
}

fn num_field(line: &str, key: &str) -> u64 {
    let pat = format!("\"{key}\":");
    let Some(i) = line.find(&pat) else { return 0 };
    line[i + pat.len()..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

/// Parses one Antigravity `transcript.jsonl` model step: `(unix_ms, tokens)`.
pub fn parse_antigravity_line(line: &str) -> Option<(i64, u64)> {
    if !line.contains("\"source\":\"MODEL\"") || !line.contains("\"PLANNER_RESPONSE\"") {
        return None;
    }
    if !line.contains("\"input_tokens\":") && !line.contains("\"output_tokens\":") {
        return None;
    }
    let ts = parse_iso(str_field(line, "created_at")?)?;
    let tokens = num_field(line, "input_tokens") + num_field(line, "output_tokens");
    if tokens == 0 {
        return None;
    }
    Some((ts, tokens))
}

struct AgLogs {
    root: PathBuf,
    offsets: HashMap<PathBuf, u64>,
    entries: Vec<(i64, u64)>,
}

impl AgLogs {
    fn scan(&mut self) {
        let horizon = now_unix_ms() - WEEK_MS - SESSION_MS;
        let Ok(rd) = std::fs::read_dir(&self.root) else { return };
        let mut line_buf = String::with_capacity(4096);
        for entry in rd.flatten() {
            let p = entry
                .path()
                .join(".system_generated")
                .join("logs")
                .join("transcript.jsonl");
            let Ok(md) = std::fs::metadata(&p) else { continue };
            let modified = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            if modified < horizon {
                continue;
            }
            let len = md.len();
            let mut off = self.offsets.get(&p).copied().unwrap_or(0);
            if len <= off {
                if len < off {
                    self.offsets.insert(p, 0);
                }
                continue;
            }
            let Ok(mut f) = std::fs::File::open(&p) else { continue };
            if f.seek(SeekFrom::Start(off)).is_err() {
                continue;
            }
            let mut reader = BufReader::with_capacity(16 * 1024, f);
            loop {
                line_buf.clear();
                match reader.read_line(&mut line_buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if !line_buf.ends_with('\n') {
                            break;
                        }
                        off += n as u64;
                        if let Some((ts, tokens)) = parse_antigravity_line(&line_buf) {
                            if ts >= horizon {
                                self.entries.push((ts, tokens));
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            self.offsets.insert(p, off);
        }
        self.entries.retain(|(ts, _)| *ts >= horizon);
        self.entries.sort_unstable_by_key(|(ts, _)| *ts);
    }

    fn usage(&self, session_limit: Option<u64>, weekly_limit: Option<u64>) -> Usage {
        let now = now_unix_ms();
        let frac = |t: u64, lim: Option<u64>| {
            lim.filter(|l| *l > 0).map(|l| (t as f64 / l as f64).min(9.99) as f32)
        };
        // Rolling 5-hour window matching Antigravity's actual rolling 5h window.
        let st: u64 = self
            .entries
            .iter()
            .filter(|(ts, _)| *ts >= now - SESSION_MS)
            .map(|(_, t)| t)
            .sum();
        let sr = self
            .entries
            .iter()
            .find(|(ts, _)| *ts >= now - SESSION_MS)
            .map(|(ts, _)| ts + SESSION_MS);
        let wt: u64 = self
            .entries
            .iter()
            .filter(|(ts, _)| *ts >= now - WEEK_MS)
            .map(|(_, t)| t)
            .sum();
        let week_reset = self
            .entries
            .iter()
            .find(|(ts, _)| *ts >= now - WEEK_MS)
            .map(|(ts, _)| ts + WEEK_MS);
        Usage {
            session: Meter { frac: frac(st, session_limit), tokens: st, resets_at: sr },
            week: Meter { frac: frac(wt, weekly_limit), tokens: wt, resets_at: week_reset },
            live: false,
            found_logs: !self.offsets.is_empty(),
        }
    }
}

/// Parses the official `agy usage --json` output into `(session_5h_meter, weekly_meter)`
/// where `Meter.frac` holds the exact `remaining_fraction` (`0.0..=1.0`).
pub fn parse_agy_usage_json(raw: &str) -> Option<(Meter, Meter)> {
    let json = parse_json(raw).ok()?;
    let groups = json
        .get("command")?
        .get("data")?
        .get("groups")?
        .as_array()?;
    let group = groups
        .iter()
        .find(|g| {
            g.get("name")
                .and_then(Json::as_str)
                .is_some_and(|n| n.to_ascii_lowercase().contains("gemini"))
        })
        .or_else(|| groups.first())?;
    let buckets = group.get("buckets")?.as_array()?;
    let mut s5 = Meter::default();
    let mut wk = Meter::default();
    let mut got_any = false;
    for b in buckets {
        let win = b.get("window").and_then(Json::as_str).unwrap_or("");
        let disabled = b.get("disabled").and_then(Json::as_bool).unwrap_or(false);
        let rem = b
            .get("remaining_fraction")
            .and_then(Json::as_f64)
            .map(|f| (f as f32).clamp(0.0, 1.0));
        let reset = b
            .get("reset_time")
            .and_then(Json::as_str)
            .and_then(parse_iso);
        if win.eq_ignore_ascii_case("5h") {
            s5 = Meter { frac: if disabled { Some(0.0) } else { rem }, tokens: 0, resets_at: reset };
            got_any = true;
        } else if win.eq_ignore_ascii_case("weekly") {
            wk = Meter { frac: rem, tokens: 0, resets_at: reset };
            got_any = true;
        }
    }
    got_any.then_some((s5, wk))
}

fn find_agy_bin() -> PathBuf {
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let p = PathBuf::from(home).join(".gemini").join("antigravity").join("bin").join("agy.exe");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("agy")
}

/// Runs the official `agy usage --json` CLI silently (`CREATE_NO_WINDOW`) on the worker thread.
fn fetch_agy_live() -> Option<(Meter, Meter)> {
    let bin = find_agy_bin();
    let out = Command::new(&bin)
        .args(["usage", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    parse_agy_usage_json(&text)
}

enum AgCmd {
    Refresh,
    Quit,
}

pub struct AntigravityUsage {
    tx: Sender<AgCmd>,
    shared: Arc<Mutex<Usage>>,
    thread: Option<std::thread::JoinHandle<()>>,
    stop: HANDLE,
}

impl AntigravityUsage {
    pub fn start(
        hwnd: HWND,
        session_limit: Option<u64>,
        weekly_limit: Option<u64>,
    ) -> Option<Self> {
        let root = PathBuf::from(std::env::var_os("USERPROFILE")?)
            .join(".gemini")
            .join("antigravity")
            .join("brain");
        if !root.exists() {
            return None;
        }
        let (tx, rx) = channel();
        let shared = Arc::new(Mutex::new(Usage::default()));
        let stop = unsafe {
            windows::Win32::System::Threading::CreateEventW(None, false, false, PCWSTR::null()).ok()?
        };
        let (s2, h, stop2) = (shared.clone(), hwnd.0 as isize, stop.0 as isize);
        let thread = std::thread::Builder::new()
            .name("islet-ag".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                ag_worker(root, rx, s2, h, HANDLE(stop2 as *mut _), session_limit, weekly_limit)
            })
            .ok();
        Some(AntigravityUsage { tx, shared, thread, stop })
    }

    pub fn refresh(&self) {
        let _ = self.tx.send(AgCmd::Refresh);
        unsafe {
            let _ = windows::Win32::System::Threading::SetEvent(self.stop);
        }
    }

    pub fn usage(&self) -> Usage {
        self.shared.lock().map(|u| *u).unwrap_or_default()
    }
}

impl Drop for AntigravityUsage {
    fn drop(&mut self) {
        let _ = self.tx.send(AgCmd::Quit);
        unsafe {
            let _ = windows::Win32::System::Threading::SetEvent(self.stop);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        unsafe {
            let _ = CloseHandle(self.stop);
        }
    }
}

fn ag_worker(
    root: PathBuf,
    rx: Receiver<AgCmd>,
    shared: Arc<Mutex<Usage>>,
    hwnd: isize,
    stop: HANDLE,
    session_limit: Option<u64>,
    weekly_limit: Option<u64>,
) {
    let mut logs = AgLogs { root: root.clone(), offsets: HashMap::new(), entries: Vec::new() };
    let wroot = crate::sys::wide(&root.to_string_lossy());
    let watch = unsafe {
        FindFirstChangeNotificationW(
            PCWSTR(wroot.as_ptr()),
            true,
            FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME,
        )
        .ok()
    };
    let mut last_live_try = 0i64;
    let mut live_good: Option<(i64, Meter, Meter)> = None;
    let mut force_live = true;
    loop {
        logs.scan();
        let mut u = logs.usage(session_limit, weekly_limit);
        let now = now_unix_ms();
        let live_age = now - last_live_try;
        if force_live || live_age >= 120_000 {
            force_live = false;
            last_live_try = now;
            if let Some((s, w)) = fetch_agy_live() {
                live_good = Some((now, s, w));
            }
        }
        if let Some((at, s, w)) = live_good {
            if now - at < 20 * 60_000 {
                u.session = Meter { tokens: u.session.tokens, ..s };
                u.week = Meter { tokens: u.week.tokens, ..w };
                u.live = true;
            }
        }
        let changed = shared
            .lock()
            .map(|mut s| std::mem::replace(&mut *s, u) != u)
            .unwrap_or(false);
        if changed {
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_AG, WPARAM(0), LPARAM(0));
            }
        }
        let handles: Vec<HANDLE> = watch.iter().copied().chain(std::iter::once(stop)).collect();
        unsafe {
            let _ = windows::Win32::System::Threading::WaitForMultipleObjects(
                &handles,
                false,
                60_000,
            );
        }
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                AgCmd::Quit => {
                    if let Some(w) = watch {
                        unsafe { let _ = FindCloseChangeNotification(w); }
                    }
                    return;
                }
                AgCmd::Refresh => {
                    if now_unix_ms() - last_live_try >= 20_000 {
                        force_live = true;
                    }
                }
            }
        }
        if let Some(w) = watch {
            unsafe {
                let _ = FindNextChangeNotification(w);
            }
        }
        std::thread::sleep(Duration::from_millis(900));
    }
}

// ---------------------------------------------------------------------------
// Documented local JSON & provider merge
// ---------------------------------------------------------------------------

/// Loads optional documented provider quotas from `%APPDATA%\Islet\ai_quotas.json`.
pub fn load_local_quotas() -> Vec<ProviderQuota> {
    let Some(path) = Config::dir().map(|d| d.join("ai_quotas.json")) else {
        return Vec::new();
    };
    let Ok(src) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_quotas_json(&src)
}

pub fn parse_quotas_json(src: &str) -> Vec<ProviderQuota> {
    let Ok(root) = parse_json(src) else { return Vec::new() };
    let Some(arr) = root.get("providers").and_then(Json::as_array) else { return Vec::new() };
    arr.iter()
        .filter_map(|v| {
            let id = v.get("id")?.as_str()?.trim().to_ascii_lowercase();
            let name = v.get("name").and_then(Json::as_str).unwrap_or(&id).to_string();
            let session_left_pct = v
                .get("session_left_pct")
                .and_then(Json::as_f64)
                .map(|f| (f as f32).clamp(0.0, 100.0))
                .or_else(|| {
                    v.get("session_pct")
                        .and_then(Json::as_f64)
                        .map(|used| (100.0 - used as f32).clamp(0.0, 100.0))
                });
            let weekly_left_pct = v
                .get("weekly_left_pct")
                .and_then(Json::as_f64)
                .map(|f| (f as f32).clamp(0.0, 100.0))
                .or_else(|| {
                    v.get("weekly_pct")
                        .and_then(Json::as_f64)
                        .map(|used| (100.0 - used as f32).clamp(0.0, 100.0))
                });
            Some(ProviderQuota {
                id,
                name,
                session_left_pct,
                weekly_left_pct,
                session_tokens: v.get("session_tokens").and_then(Json::as_f64).map(|f| f.max(0.0) as u64).unwrap_or(0),
                weekly_tokens: v.get("weekly_tokens").and_then(Json::as_f64).map(|f| f.max(0.0) as u64).unwrap_or(0),
                session_reset: v
                    .get("session_reset")
                    .and_then(Json::as_str)
                    .unwrap_or("—")
                    .to_string(),
                weekly_reset: v
                    .get("weekly_reset")
                    .and_then(Json::as_str)
                    .unwrap_or("—")
                    .to_string(),
                status: v.get("status").and_then(Json::as_str).unwrap_or("Feed").to_string(),
                source: "local_json".into(),
            })
        })
        .collect()
}

/// Builds the full provider list (Antigravity, Claude, Codex + any custom pushed feeds).
#[allow(clippy::too_many_arguments)]
pub fn merge_providers(
    antigravity: &Usage,
    ag_limits: (Option<u64>, Option<u64>),
    claude: &Usage,
    claude_limits: (Option<u64>, Option<u64>),
    local_json: &[ProviderQuota],
    connector_feeds: &[ProviderQuota],
) -> Vec<ProviderQuota> {
    let mut list = vec![
        ProviderQuota::from_antigravity(antigravity, ag_limits.0, ag_limits.1),
        ProviderQuota::from_claude(claude, claude_limits.0, claude_limits.1),
        ProviderQuota {
            id: "codex".into(),
            name: "Codex".into(),
            session_left_pct: None,
            weekly_left_pct: None,
            session_tokens: 0,
            weekly_tokens: 0,
            session_reset: "—".into(),
            weekly_reset: "—".into(),
            status: "Waiting for feed".into(),
            source: "default".into(),
        },
    ];
    for q in local_json.iter().chain(connector_feeds.iter()) {
        if let Some(slot) = list.iter_mut().find(|p| p.id == q.id) {
            // Preserve local token stats when a quota feed overrides percentages without token fields.
            let mut merged = q.clone();
            if merged.session_tokens == 0 && slot.session_tokens > 0 {
                merged.session_tokens = slot.session_tokens;
            }
            if merged.weekly_tokens == 0 && slot.weekly_tokens > 0 {
                merged.weekly_tokens = slot.weekly_tokens;
            }
            *slot = merged;
        } else {
            list.push(q.clone());
        }
    }
    list
}

pub fn select_capsule_pin(providers: &[ProviderQuota], pin: AiPin) -> Option<&ProviderQuota> {
    match pin {
        AiPin::None => None,
        AiPin::Antigravity => providers.iter().find(|p| p.id == "antigravity" && p.has_data()),
        AiPin::Claude => providers.iter().find(|p| p.id == "claude" && p.has_data()),
        AiPin::Codex => providers.iter().find(|p| p.id == "codex" && p.has_data()),
        AiPin::Auto => providers
            .iter()
            .filter(|p| p.has_data())
            // Pick the provider with the least quota remaining (most urgent).
            .min_by(|a, b| {
                a.min_left_pct()
                    .partial_cmp(&b.min_left_pct())
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_antigravity_transcript_line() {
        let line = r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-11-26T17:34:56Z","model":"gemini-4","input_tokens":16255,"cache_read_tokens":500,"output_tokens":728}"#;
        let (ts, tok) = parse_antigravity_line(line).unwrap();
        assert!(ts > 0);
        assert_eq!(tok, 16255 + 728);
        assert!(parse_antigravity_line(r#"{"source":"USER","created_at":"2026-11-26T17:34:56Z","input_tokens":99}"#).is_none());
    }

    #[test]
    fn computes_percent_left_and_tokens_used_separately() {
        let u = Usage {
            session: Meter { frac: None, tokens: 7_500_000, resets_at: None },
            week: Meter { frac: None, tokens: 30_000_000, resets_at: None },
            live: false,
            found_logs: true,
        };
        let q = ProviderQuota::from_antigravity(&u, Some(25_000_000), Some(150_000_000));
        assert_eq!(q.session_left_pct.map(|v| v.round() as i32), Some(70));
        assert_eq!(q.weekly_left_pct.map(|v| v.round() as i32), Some(80));
        assert_eq!(q.ring_label(1.0), "70%");
        assert!(q.tokens_used_value().contains("7.5M"));
        assert!(q.tokens_used_value().contains("30.0M"));
    }

    #[test]
    fn parses_json_and_picks_lowest_remaining_on_auto() {
        let json = r#"{"providers":[
            {"id":"antigravity","name":"Antigravity","session_left_pct":58,"weekly_left_pct":72,"session_reset":"2h 14m","status":"Connected"},
            {"id":"codex","name":"Codex","session_pct":78,"weekly_pct":35,"session_reset":"1h 05m"}
        ]}"#;
        let parsed = parse_quotas_json(json);
        assert_eq!(parsed.len(), 2);
        let merged = merge_providers(
            &Usage::default(),
            (None, None),
            &Usage::default(),
            (None, None),
            &parsed,
            &[],
        );
        // Codex has 22% left (100 - 78) vs Antigravity 58% left -> Auto picks Codex!
        let auto = select_capsule_pin(&merged, AiPin::Auto).unwrap();
        assert_eq!(auto.id, "codex");
        assert_eq!(auto.session_left_pct, Some(22.0));
        let ag = select_capsule_pin(&merged, AiPin::Antigravity).unwrap();
        assert_eq!(ag.session_left_pct, Some(58.0));
        assert!(select_capsule_pin(&merged, AiPin::None).is_none());
    }

    #[test]
    fn parses_live_agy_usage_json() {
        let raw = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0.56998497,"reset_time":"2026-12-27T11:06:25Z"},{"id":"gemini-5h","window":"5h","remaining_fraction":0.74423784,"reset_time":"2026-12-21T16:42:44Z"}]}]}}}"#;
        let (s, w) = parse_agy_usage_json(raw).unwrap();
        let u = Usage {
            session: Meter { tokens: 1_520_000, ..s },
            week: Meter { tokens: 30_800_000, ..w },
            live: true,
            found_logs: true,
        };
        let q = ProviderQuota::from_antigravity(&u, None, None);
        assert_eq!(q.session_left_pct.map(|v| v.round() as i32), Some(74));
        assert_eq!(q.weekly_left_pct.map(|v| v.round() as i32), Some(57));
        assert_eq!(q.ring_label(1.0), "74%");
        assert_eq!(q.source, "agy_cli");
        assert!(q.tokens_used_value().contains("1.5M"));
    }
}
