//! Claude usage: the current 5-hour session and the last 7 days.
//!
//! Source 1 (default, local, no network): Claude Code's JSONL session logs
//! under `%USERPROFILE%\.claude\projects`. A worker thread waits on a
//! recursive change notification and reads only bytes appended since last
//! time, so between Claude Code messages it costs nothing.
//!
//! Source 2 (opt-in, experimental): `[claude] live_limits = true` reads Claude
//! Code's own OAuth token from `~/.claude/.credentials.json` and asks
//! `api.anthropic.com/api/oauth/usage` for the plan's real session and weekly
//! utilization. That endpoint is undocumented and may change or break; when it
//! fails the widget quietly falls back to the local numbers.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_APP_CLAUDE: u32 = WM_APP + 50;

const HOUR_MS: i64 = 3_600_000;
const SESSION_MS: i64 = 5 * HOUR_MS;
const WEEK_MS: i64 = 7 * 24 * HOUR_MS;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Meter {
    /// 0..1 when a limit is known.
    pub frac: Option<f32>,
    pub tokens: u64,
    /// Unix ms when it resets, if known.
    pub resets_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub session: Meter,
    pub week: Meter,
    /// The numbers came from the live endpoint.
    pub live: bool,
    pub found_logs: bool,
}

pub fn now_unix_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

// ---- log parsing ------------------------------------------------------------

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// "2026-10-24T22:14:03.123Z" → Unix ms. Offsets other than Z are ignored.
pub fn parse_iso(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let num = |a: usize, n: usize| -> Option<i64> { std::str::from_utf8(b.get(a..a + n)?).ok()?.parse().ok() };
    let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (h, mi, sec) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let mut ms = 0;
    if b.get(19) == Some(&b'.') {
        let frac: String = s[20..].chars().take_while(|c| c.is_ascii_digit()).take(3).collect();
        ms = format!("{frac:0<3}").parse().unwrap_or(0);
    }
    Some(((days_from_civil(y, mo, d) * 24 + h) * 60 + mi) * 60_000 + sec * 1000 + ms)
}

fn str_field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\":\"");
    let i = line.find(&pat)? + pat.len();
    let end = line[i..].find('"')?;
    Some(&line[i..i + end])
}

fn num_field(s: &str, key: &str) -> u64 {
    let pat = format!("\"{key}\":");
    let Some(i) = s.find(&pat) else { return 0 };
    s[i + pat.len()..].trim_start().chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0)
}

/// One assistant message with token usage: (time, tokens, message id).
pub fn parse_line(line: &str) -> Option<(i64, u64, String)> {
    if !line.contains("\"type\":\"assistant\"") {
        return None;
    }
    let ui = line.find("\"usage\":{")?;
    let usage = &line[ui..line[ui..].find('}').map(|e| ui + e + 1).unwrap_or(line.len())];
    // Input, output and cache writes; cache reads are cheap re-reads of context.
    let tokens = num_field(usage, "input_tokens") + num_field(usage, "output_tokens") + num_field(usage, "cache_creation_input_tokens");
    let ts = parse_iso(str_field(line, "timestamp")?)?;
    let id = str_field(line, "id").filter(|i| i.starts_with("msg")).unwrap_or("").to_string();
    Some((ts, tokens, id))
}

/// Claude's 5-hour windows start at the first message after the previous one
/// ended (rounded down to the hour). Returns (tokens, window end) for the
/// window containing `now`, if any.
pub fn session_window(entries: &[(i64, u64)], now: i64) -> Option<(u64, i64)> {
    let mut start: Option<i64> = None;
    let mut sum = 0u64;
    for &(ts, t) in entries {
        match start {
            Some(s) if ts < s + SESSION_MS => sum += t,
            _ => {
                start = Some(ts - ts.rem_euclid(HOUR_MS));
                sum = t;
            }
        }
    }
    let s = start?;
    (now < s + SESSION_MS).then_some((sum, s + SESSION_MS))
}

struct Logs {
    root: PathBuf,
    offsets: HashMap<PathBuf, u64>,
    entries: Vec<(i64, u64)>,
    seen: HashSet<String>,
}

impl Logs {
    fn scan(&mut self) {
        let horizon = now_unix_ms() - WEEK_MS - SESSION_MS;
        let mut files = Vec::new();
        collect(&self.root, &mut files, 0);
        let mut line_buf = String::with_capacity(4096);
        for (path, modified) in files {
            if modified < horizon {
                continue;
            }
            let mut off = self.offsets.get(&path).copied().unwrap_or(0);
            let Ok(mut f) = std::fs::File::open(&path) else { continue };
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            if len <= off {
                if len < off {
                    self.offsets.insert(path, 0); // truncated: reread next time
                }
                continue;
            }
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
                        if let Some((ts, tokens, id)) = parse_line(&line_buf) {
                            if ts < horizon || (!id.is_empty() && !self.seen.insert(id)) {
                                continue;
                            }
                            self.entries.push((ts, tokens));
                        }
                    }
                    Err(_) => break,
                }
            }
            self.offsets.insert(path, off);
        }
        self.entries.retain(|(ts, _)| *ts >= horizon);
        self.entries.sort_unstable_by_key(|(ts, _)| *ts);
        if self.seen.len() > 50_000 {
            self.seen.clear();
        }
    }

    fn usage(&self, session_limit: Option<u64>, weekly_limit: Option<u64>) -> Usage {
        let now = now_unix_ms();
        let frac = |t: u64, l: Option<u64>| l.filter(|l| *l > 0).map(|l| (t as f64 / l as f64).min(9.99) as f32);
        let (st, sr) = session_window(&self.entries, now).map(|(t, r)| (t, Some(r))).unwrap_or((0, None));
        let wt: u64 = self.entries.iter().filter(|(ts, _)| *ts >= now - WEEK_MS).map(|(_, t)| t).sum();
        let week_reset = self.entries.iter().find(|(ts, _)| *ts >= now - WEEK_MS).map(|(ts, _)| ts + WEEK_MS);
        Usage {
            session: Meter { frac: frac(st, session_limit), tokens: st, resets_at: sr },
            week: Meter { frac: frac(wt, weekly_limit), tokens: wt, resets_at: week_reset },
            live: false,
            found_logs: !self.offsets.is_empty(),
        }
    }
}

fn collect(dir: &Path, out: &mut Vec<(PathBuf, i64)>, depth: u32) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(md) = e.metadata() else { continue };
        if md.is_dir() {
            if depth < 4 {
                collect(&p, out, depth + 1);
            }
        } else if p.extension().is_some_and(|x| x == "jsonl") {
            let m = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
            out.push((p, m));
        }
    }
}

// ---- live connector (opt-in, experimental) ------------------------------------

fn json_obj<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let i = s.find(&format!("\"{key}\""))?;
    let rest = &s[i..];
    let open = rest.find('{')?;
    let close = rest[open..].find('}')?;
    Some(&rest[open..open + close + 1])
}

fn json_num(s: &str, key: &str) -> Option<f64> {
    let i = s.find(&format!("\"{key}\":"))? + key.len() + 3;
    let t: String = s[i..].trim_start().chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
    t.parse().ok()
}

/// Parses the usage response: `{"five_hour":{"utilization":42,"resets_at":"…"},"seven_day":{…}}`.
pub fn parse_live(body: &str) -> Option<(Meter, Meter)> {
    let meter = |key: &str| -> Option<Meter> {
        let o = json_obj(body, key)?;
        let u = json_num(o, "utilization")?;
        Some(Meter { frac: Some((u / 100.0) as f32), tokens: 0, resets_at: str_field(o, "resets_at").and_then(parse_iso) })
    };
    Some((meter("five_hour")?, meter("seven_day")?))
}

fn read_token() -> Option<String> {
    let home = std::env::var_os("USERPROFILE")?;
    let s = std::fs::read_to_string(PathBuf::from(home).join(".claude").join(".credentials.json")).ok()?;
    let o = json_obj(&s, "claudeAiOauth")?;
    str_field(o, "accessToken").map(str::to_string)
}

fn fetch_live() -> Option<(Meter, Meter)> {
    let token = read_token()?;
    let body = crate::features::http::get(
        "api.anthropic.com",
        "/api/oauth/usage",
        &[("Authorization", &format!("Bearer {token}")), ("anthropic-beta", "oauth-2025-04-20")],
    )?;
    parse_live(&body)
}

// ---- worker -------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct Settings {
    pub session_limit: Option<u64>,
    pub weekly_limit: Option<u64>,
    pub live: bool,
}

pub enum Cmd {
    /// Re-read now (the view opened).
    Refresh,
    Quit,
}

pub struct ClaudeUsage {
    tx: Sender<Cmd>,
    shared: Arc<Mutex<Usage>>,
    thread: Option<std::thread::JoinHandle<()>>,
    stop: HANDLE,
}

impl ClaudeUsage {
    pub fn start(hwnd: HWND, settings: Settings) -> Option<ClaudeUsage> {
        let root = PathBuf::from(std::env::var_os("USERPROFILE")?).join(".claude").join("projects");
        let (tx, rx) = channel();
        let shared = Arc::new(Mutex::new(Usage::default()));
        let stop = unsafe { windows::Win32::System::Threading::CreateEventW(None, false, false, PCWSTR::null()).ok()? };
        let (s2, h, stop2) = (shared.clone(), hwnd.0 as isize, stop.0 as isize);
        let thread = std::thread::Builder::new()
            .name("islet-claude".into())
            .stack_size(256 * 1024)
            .spawn(move || worker(root, rx, s2, h, HANDLE(stop2 as *mut _), settings))
            .ok();
        Some(ClaudeUsage { tx, shared, thread, stop })
    }

    pub fn refresh(&self) {
        let _ = self.tx.send(Cmd::Refresh);
        unsafe {
            let _ = windows::Win32::System::Threading::SetEvent(self.stop);
        }
    }

    pub fn usage(&self) -> Usage {
        self.shared.lock().map(|u| *u).unwrap_or_default()
    }
}

impl Drop for ClaudeUsage {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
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

fn worker(root: PathBuf, rx: Receiver<Cmd>, shared: Arc<Mutex<Usage>>, hwnd: isize, stop: HANDLE, set: Settings) {
    let mut logs = Logs { root: root.clone(), offsets: HashMap::new(), entries: Vec::new(), seen: HashSet::new() };
    let wroot = crate::sys::wide(&root.to_string_lossy());
    let watch = unsafe {
        FindFirstChangeNotificationW(PCWSTR(wroot.as_ptr()), true, FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME).ok()
    };
    // Live connector state: when we last tried, when it last worked, and
    // the last good reading (kept through brief failures).
    let mut last_try = 0i64;
    let mut next_gap = 0i64;
    let mut good: Option<(i64, Meter, Meter)> = None;
    loop {
        logs.scan();
        let mut u = logs.usage(set.session_limit, set.weekly_limit);
        if set.live {
            // Every two minutes when healthy, 30 s after a failure; the
            // endpoint is someone else's service.
            let now = now_unix_ms();
            if now - last_try >= next_gap {
                last_try = now;
                match fetch_live() {
                    Some((s, w)) => {
                        good = Some((now, s, w));
                        next_gap = 110_000;
                    }
                    None => next_gap = 30_000,
                }
            }
            // Show the last good reading for up to 15 minutes.
            if let Some((at, s, w)) = good {
                if now - at < 15 * 60_000 {
                    u.session = Meter { tokens: u.session.tokens, ..s };
                    u.week = Meter { tokens: u.week.tokens, ..w };
                    u.live = true;
                }
            }
        }
        let changed = shared.lock().map(|mut s| std::mem::replace(&mut *s, u) != u).unwrap_or(false);
        if changed {
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_CLAUDE, WPARAM(0), LPARAM(0));
            }
        }
        // Sleep until the logs change, a refresh is asked for, or we quit.
        let handles: Vec<HANDLE> = watch.iter().copied().chain(std::iter::once(stop)).collect();
        unsafe {
            let _ = windows::Win32::System::Threading::WaitForMultipleObjects(&handles, false, if set.live { next_gap.clamp(5_000, 120_000) as u32 } else { u32::MAX });
        }
        if let Ok(Cmd::Quit) = rx.try_recv() {
            break;
        }
        if let Some(w) = watch {
            unsafe {
                let _ = FindNextChangeNotification(w);
            }
        }
        // Claude Code writes in bursts; let a message finish.
        std::thread::sleep(Duration::from_millis(800));
    }
    if let Some(w) = watch {
        unsafe {
            let _ = FindCloseChangeNotification(w);
        }
    }
}

/// "1.2M", "84K", "512".
pub fn fmt_tokens(t: u64) -> String {
    match t {
        0..=999 => t.to_string(),
        1000..=999_999 => format!("{:.0}K", t as f64 / 1000.0),
        _ => format!("{:.1}M", t as f64 / 1_000_000.0),
    }
}

/// "resets in 2h 14m" from a Unix ms deadline.
pub fn fmt_reset(at: i64) -> String {
    format!("resets in {}", fmt_reset_short(at))
}

/// Compact "2h 14m", "3d 6h", "18m" from a Unix ms deadline.
pub fn fmt_reset_short(at: i64) -> String {
    let m = ((at - now_unix_ms()).max(0) / 60_000) as u64;
    if m >= 24 * 60 {
        format!("{}d {}h", m / 1440, (m % 1440) / 60)
    } else if m >= 60 {
        format!("{}h {}m", m / 60, m % 60)
    } else {
        format!("{m}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_times() {
        assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso("2026-10-24T22:14:03.123Z"), Some(1_792_880_043_123));
        assert_eq!(parse_iso("garbage"), None);
    }

    #[test]
    fn parses_assistant_lines_only() {
        let line = r#"{"type":"assistant","timestamp":"1970-01-01T01:00:00.000Z","message":{"id":"msg_01","usage":{"input_tokens":10,"cache_creation_input_tokens":5,"cache_read_input_tokens":999,"output_tokens":20}}}"#;
        assert_eq!(parse_line(line), Some((3_600_000, 35, "msg_01".into())));
        assert_eq!(parse_line(r#"{"type":"user","timestamp":"1970-01-01T01:00:00Z"}"#), None);
    }

    #[test]
    fn five_hour_windows() {
        let h = HOUR_MS;
        // Window starts at 10:00 (first message 10:20), runs to 15:00.
        let e = [(10 * h + 20 * 60_000, 5), (12 * h, 7), (14 * h + 59 * 60_000, 1)];
        assert_eq!(session_window(&e, 14 * h + 30 * 60_000), Some((13, 15 * h)));
        // After 15:00 with no new message: no active window.
        assert_eq!(session_window(&e, 15 * h + 1), None);
        // A message at 16:10 opens a new window 16:00-21:00.
        let e2 = [(10 * h, 5), (16 * h + 10 * 60_000, 3)];
        assert_eq!(session_window(&e2, 17 * h), Some((3, 21 * h)));
    }

    #[test]
    fn live_response() {
        let body = r#"{"five_hour":{"utilization":42.0,"resets_at":"1970-01-01T05:00:00Z"},"seven_day":{"utilization":7,"resets_at":null}}"#;
        let (s, w) = parse_live(body).unwrap();
        assert_eq!(s.frac, Some(0.42));
        assert_eq!(s.resets_at, Some(5 * HOUR_MS));
        assert_eq!(w.frac, Some(0.07));
        assert_eq!(w.resets_at, None);
    }

    #[test]
    fn token_format() {
        assert_eq!(fmt_tokens(512), "512");
        assert_eq!(fmt_tokens(84_300), "84K");
        assert_eq!(fmt_tokens(1_234_567), "1.2M");
    }
}
