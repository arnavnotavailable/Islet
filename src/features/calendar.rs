//! Calendar backend: RFC 5545 `.ics` subscription feeds, local user events
//! (`%APPDATA%\Islet\calendar_local.ics`), meeting URL extraction, and 6x7 month grid.

use crate::core::config::Config;
use crate::features::http::{get_with_headers, split_https};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_APP_CALENDAR: u32 = WM_APP + 83;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ymd {
    pub year: i32,
    pub month: u32, // 1..=12
    pub day: u32,   // 1..=31
}

impl Ymd {
    pub fn today() -> Self {
        let st = unsafe { GetLocalTime() };
        Ymd { year: st.wYear as i32, month: st.wMonth as u32, day: st.wDay as u32 }
    }
    pub fn days_in_month(year: i32, month: u32) -> u32 {
        match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
                if leap { 29 } else { 28 }
            }
            _ => 30,
        }
    }
    pub fn add_days(self, delta: i32) -> Self {
        let z = days_from_civil(self.year, self.month, self.day) + delta as i64;
        civil_from_days(z)
    }
    pub fn weekday_sun0(self) -> u32 {
        // 1970-01-01 was Thursday (4).
        let z = days_from_civil(self.year, self.month, self.day);
        (z + 4).rem_euclid(7) as u32
    }
    pub fn add_months(self, delta: i32) -> Self {
        let total = self.year * 12 + (self.month as i32 - 1) + delta;
        let y = total.div_euclid(12);
        let m = (total.rem_euclid(12) + 1) as u32;
        let d = self.day.min(Ymd::days_in_month(y, m));
        Ymd { year: y, month: m, day: d }
    }
}

/// Howard Hinnant's civil calendar algorithms (no chrono dependency needed).
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe as i64 - 719468
}

fn civil_from_days(z: i64) -> Ymd {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    Ymd { year: y as i32, month: m as u32, day: d as u32 }
}

pub fn month_name(m: u32) -> &'static str {
    match m {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "Month",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DayCell {
    pub date: Ymd,
    pub in_month: bool,
}

/// Builds a Sunday-first 6x7 calendar grid for `(year, month)`.
pub fn month_grid(year: i32, month: u32) -> [DayCell; 42] {
    let first = Ymd { year, month, day: 1 };
    let lead = first.weekday_sun0() as i32;
    let start = first.add_days(-lead);
    let mut out = [DayCell { date: first, in_month: true }; 42];
    for (i, cell) in out.iter_mut().enumerate() {
        let d = start.add_days(i as i32);
        *cell = DayCell { date: d, in_month: d.month == month && d.year == year };
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalEvent {
    pub date: Ymd,
    pub start_min: Option<u16>, // None = all-day
    pub end_min: Option<u16>,
    pub title: String,
    pub calendar: String,
    pub color_idx: u8,
    pub join_url: Option<String>,
}

impl CalEvent {
    pub fn time_label(&self) -> String {
        match self.start_min {
            None => "All day".into(),
            Some(m) => format!("{:02}:{:02}", m / 60, m % 60),
        }
    }
}

enum Cmd {
    Reload(Vec<String>),
    Quit,
}

pub struct Calendar {
    tx: Sender<Cmd>,
    events: Arc<Mutex<Vec<CalEvent>>>,
    thread: Option<JoinHandle<()>>,
}

impl Calendar {
    pub fn start(hwnd: HWND, feeds: Vec<String>) -> Self {
        let (tx, rx) = channel();
        // Fast local-only load on startup; remote HTTP feeds load asynchronously on the worker thread!
        let mut initial = Vec::new();
        if let Some(p) = local_path() {
            if let Ok(src) = std::fs::read_to_string(p) {
                initial.extend(parse_ics(&src, "Local", 0));
            }
        }
        sort_events(&mut initial);
        let events = Arc::new(Mutex::new(initial));
        let thread = if feeds.is_empty() {
            None
        } else {
            let e2 = events.clone();
            let h = hwnd.0 as isize;
            std::thread::Builder::new()
                .name("islet-cal".into())
                .stack_size(256 * 1024)
                .spawn(move || {
                    let mut cur_feeds = feeds;
                    let mut etags: HashMap<String, String> = HashMap::new();
                    loop {
                        let list = load_all(&cur_feeds, &mut etags);
                        *e2.lock().unwrap() = list;
                        unsafe {
                            let _ = PostMessageW(Some(HWND(h as *mut _)), WM_APP_CALENDAR, WPARAM(0), LPARAM(0));
                        }
                        match rx.recv_timeout(Duration::from_secs(900)) {
                            Ok(Cmd::Quit) => break,
                            Ok(Cmd::Reload(f)) => {
                                cur_feeds = f;
                                etags.clear();
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                })
                .ok()
        };
        Calendar { tx, events, thread }
    }

    pub fn reload(&self, feeds: Vec<String>) {
        let _ = self.tx.send(Cmd::Reload(feeds));
    }

    pub fn snapshot(&self) -> Vec<CalEvent> {
        self.events.lock().unwrap().clone()
    }

    pub fn add_local_event(&self, date: Ymd, start_min: Option<u16>, title: &str) {
        let title = title.trim();
        if title.is_empty() {
            return;
        }
        let path = local_path();
        if let Some(p) = path {
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let existing = std::fs::read_to_string(&p).unwrap_or_else(|_| "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n".into());
            let dt = match start_min {
                Some(m) => format!(
                    "DTSTART:{:04}{:02}{:02}T{:02}{:02}00\r\n",
                    date.year, date.month, date.day, m / 60, m % 60
                ),
                None => format!("DTSTART;VALUE=DATE:{:04}{:02}{:02}\r\n", date.year, date.month, date.day),
            };
            let ev = format!("BEGIN:VEVENT\r\nSUMMARY:{title}\r\n{dt}END:VEVENT\r\n");
            let updated = if let Some(pos) = existing.rfind("END:VCALENDAR") {
                format!("{}{ev}END:VCALENDAR\r\n", &existing[..pos])
            } else {
                format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{ev}END:VCALENDAR\r\n")
            };
            let _ = std::fs::write(&p, updated);
        }
        let mut guard = self.events.lock().unwrap();
        guard.push(CalEvent {
            date,
            start_min,
            end_min: start_min.map(|m| (m + 30).min(1439)),
            title: title.to_string(),
            calendar: "Local".into(),
            color_idx: 0,
            join_url: extract_meeting_url(title),
        });
        sort_events(&mut guard);
    }
}

impl Drop for Calendar {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn local_path() -> Option<PathBuf> {
    Config::dir().map(|d| d.join("calendar_local.ics"))
}

fn load_all(feeds: &[String], etags: &mut HashMap<String, String>) -> Vec<CalEvent> {
    let mut all = Vec::new();
    if let Some(p) = local_path() {
        if let Ok(src) = std::fs::read_to_string(p) {
            all.extend(parse_ics(&src, "Local", 0));
        }
    }
    for (i, feed) in feeds.iter().enumerate() {
        let color_idx = ((i + 1) % 4) as u8;
        if let Some((host, path)) = split_https(feed) {
            let mut hdrs = Vec::new();
            if let Some(e) = etags.get(feed) {
                hdrs.push(("If-None-Match", e.as_str()));
            }
            if let Some(resp) = get_with_headers(host, path, &hdrs) {
                if let Some(et) = resp.etag {
                    etags.insert(feed.clone(), et);
                }
                if let Some(body) = resp.body {
                    all.extend(parse_ics(&body, host, color_idx));
                }
            }
        } else if let Ok(src) = std::fs::read_to_string(feed) {
            let label = std::path::Path::new(feed)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Calendar");
            all.extend(parse_ics(&src, label, color_idx));
        }
    }
    sort_events(&mut all);
    all
}

fn sort_events(v: &mut [CalEvent]) {
    v.sort_by_key(|e| (e.date, e.start_min.unwrap_or(0)));
}

/// Finds the next meeting starting today (or currently in progress within 15 min)
/// returning `(event, minutes_until)`.
pub fn next_upcoming(events: &[CalEvent]) -> Option<(CalEvent, i32)> {
    let st = unsafe { GetLocalTime() };
    let today = Ymd { year: st.wYear as i32, month: st.wMonth as u32, day: st.wDay as u32 };
    let now_min = (st.wHour as i32) * 60 + (st.wMinute as i32);
    events
        .iter()
        .filter(|e| e.date == today && e.start_min.is_some())
        .filter_map(|e| {
            let s = e.start_min.unwrap() as i32;
            let diff = s - now_min;
            (-15..=120).contains(&diff).then(|| (e.clone(), diff))
        })
        .min_by_key(|(_, d)| *d)
}

/// Parses RFC 5545 `.ics` text into `CalEvent` items with simple `RRULE` expansion.
pub fn parse_ics(src: &str, calendar: &str, color_idx: u8) -> Vec<CalEvent> {
    let unfolded = unfold_lines(src);
    let mut out = Vec::new();
    let mut in_ev = false;
    let mut summary = String::new();
    let mut location = String::new();
    let mut desc = String::new();
    let mut dtstart: Option<(Ymd, Option<u16>)> = None;
    let mut dtend: Option<u16> = None;
    let mut rrule = String::new();

    for line in unfolded {
        let t = line.trim();
        if t.eq_ignore_ascii_case("BEGIN:VEVENT") {
            in_ev = true;
            summary.clear();
            location.clear();
            desc.clear();
            dtstart = None;
            dtend = None;
            rrule.clear();
            continue;
        }
        if t.eq_ignore_ascii_case("END:VEVENT") {
            if in_ev {
                if let Some((start_date, start_min)) = dtstart {
                    let title = if summary.is_empty() { "Untitled".into() } else { summary.clone() };
                    let join_url = extract_meeting_url(&location).or_else(|| extract_meeting_url(&desc));
                    let dates = expand_rrule(start_date, &rrule, 16);
                    for d in dates {
                        out.push(CalEvent {
                            date: d,
                            start_min,
                            end_min: dtend,
                            title: title.clone(),
                            calendar: calendar.to_string(),
                            color_idx,
                            join_url: join_url.clone(),
                        });
                    }
                }
            }
            in_ev = false;
            continue;
        }
        if !in_ev {
            continue;
        }
        let Some((key_raw, val)) = t.split_once(':') else { continue };
        let key_upper = key_raw.split(';').next().unwrap_or("").to_ascii_uppercase();
        match key_upper.as_str() {
            "SUMMARY" => summary = unescape_ics(val),
            "LOCATION" => location = unescape_ics(val),
            "DESCRIPTION" => desc = unescape_ics(val),
            "DTSTART" => dtstart = parse_dt(val),
            "DTEND" => dtend = parse_dt(val).and_then(|(_, m)| m),
            "RRULE" => rrule = val.to_string(),
            _ => {}
        }
    }
    out
}

fn unfold_lines(src: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in src.lines() {
        let line = raw.trim_end_matches('\r');
        if (line.starts_with(' ') || line.starts_with('\t')) && !out.is_empty() {
            if let Some(last) = out.last_mut() {
                last.push_str(&line[1..]);
            }
        } else {
            out.push(line.to_string());
        }
    }
    out
}

fn unescape_ics(s: &str) -> String {
    s.replace("\\n", " ").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
}

fn parse_dt(v: &str) -> Option<(Ymd, Option<u16>)> {
    let s = v.trim();
    if s.len() < 8 {
        return None;
    }
    let year: i32 = s[0..4].parse().ok()?;
    let month: u32 = s[4..6].parse().ok()?;
    let day: u32 = s[6..8].parse().ok()?;
    let date = Ymd { year, month: month.clamp(1, 12), day: day.clamp(1, 31) };
    if s.len() >= 13 && s.as_bytes()[8] == b'T' {
        let hh: u16 = s[9..11].parse().ok()?;
        let mm: u16 = s[11..13].parse().ok()?;
        Some((date, Some((hh.min(23)) * 60 + mm.min(59))))
    } else {
        Some((date, None))
    }
}

fn expand_rrule(start: Ymd, rule: &str, max_count: usize) -> Vec<Ymd> {
    if rule.trim().is_empty() {
        return vec![start];
    }
    let mut freq = "";
    let mut count = max_count;
    let mut until: Option<Ymd> = None;
    for part in rule.split(';') {
        if let Some((k, v)) = part.split_once('=') {
            match k.to_ascii_uppercase().as_str() {
                "FREQ" => freq = v,
                "COUNT" => {
                    if let Ok(c) = v.parse::<usize>() {
                        count = c.clamp(1, max_count);
                    }
                }
                "UNTIL" => until = parse_dt(v).map(|(d, _)| d),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for i in 0..count {
        let d = match freq.to_ascii_uppercase().as_str() {
            "DAILY" => start.add_days(i as i32),
            "WEEKLY" => start.add_days((i as i32) * 7),
            "MONTHLY" => start.add_months(i as i32),
            _ => {
                if i > 0 { break; }
                start
            }
        };
        if let Some(u) = until {
            if d > u { break; }
        }
        out.push(d);
    }
    out
}

pub fn extract_meeting_url(text: &str) -> Option<String> {
    for tok in text.split_whitespace() {
        let cleaned = tok.trim_matches(|c: char| matches!(c, '(' | ')' | '<' | '>' | ',' | ';' | '"'));
        let lower = cleaned.to_ascii_lowercase();
        if lower.starts_with("https://meet.google.com/")
            || (lower.starts_with("https://") && lower.contains("zoom.us/j/"))
            || lower.starts_with("https://teams.microsoft.com/")
        {
            return Some(cleaned.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ics_meeting_url_and_rrule() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Design sync\r\nDTSTART:20261221T103000\r\nDTEND:20261221T110000\r\nLOCATION:https://meet.google.com/abc-defg-hij\r\nRRULE:FREQ=WEEKLY;COUNT=3\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let evs = parse_ics(ics, "Work", 1);
        assert_eq!(evs.len(), 3);
        assert_eq!(evs[0].title, "Design sync");
        assert_eq!(evs[0].date, Ymd { year: 2026, month: 12, day: 21 });
        assert_eq!(evs[1].date, Ymd { year: 2026, month: 12, day: 28 });
        assert_eq!(evs[0].time_label(), "10:30");
        assert_eq!(evs[0].join_url.as_deref(), Some("https://meet.google.com/abc-defg-hij"));
    }

    #[test]
    fn builds_42_cell_month_grid_with_leap_year() {
        let g = month_grid(2024, 2);
        assert_eq!(g.len(), 42);
        let feb_days = g.iter().filter(|c| c.in_month).count();
        assert_eq!(feb_days, 29);
        assert_eq!(g[0].date.weekday_sun0(), 0);
    }
}
