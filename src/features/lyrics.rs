//! Live synced lyrics (LRCLIB `.lrc` fallback with local disk cache).
//! Event-driven: fetches only when the active track changes.

use crate::core::config::Config;
use crate::features::connectors::json::{parse as parse_json, Json};
use crate::features::http::{get as http_get, url_encode};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_APP_LYRICS: u32 = WM_APP + 82;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
}

#[derive(Clone, Debug, Default)]
pub struct LyricsTrack {
    pub key: String,
    pub synced: bool,
    pub lines: Vec<LyricLine>,
}

enum Req {
    Fetch { title: String, artist: String, duration_sec: u32 },
    Clear,
    Quit,
}

pub struct Lyrics {
    tx: Sender<Req>,
    shared: Arc<Mutex<LyricsTrack>>,
    thread: Option<JoinHandle<()>>,
}

impl Lyrics {
    pub fn start(hwnd: HWND) -> Self {
        let (tx, rx) = channel();
        let shared = Arc::new(Mutex::new(LyricsTrack::default()));
        let s2 = shared.clone();
        let h = hwnd.0 as isize;
        let thread = std::thread::Builder::new()
            .name("islet-lyrics".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                while let Ok(req) = rx.recv() {
                    match req {
                        Req::Quit => break,
                        Req::Clear => {
                            *s2.lock().unwrap() = LyricsTrack::default();
                            post(h);
                        }
                        Req::Fetch { title, artist, duration_sec } => {
                            let key = track_key(&title, &artist);
                            if s2.lock().unwrap().key == key {
                                continue;
                            }
                            let track = fetch_or_cache(&title, &artist, duration_sec)
                                .unwrap_or(LyricsTrack { key, synced: false, lines: Vec::new() });
                            *s2.lock().unwrap() = track;
                            post(h);
                        }
                    }
                }
            })
            .ok();
        Lyrics { tx, shared, thread }
    }

    pub fn request(&self, title: &str, artist: &str, duration_sec: f64) {
        if title.trim().is_empty() {
            let _ = self.tx.send(Req::Clear);
            return;
        }
        let _ = self.tx.send(Req::Fetch {
            title: title.trim().to_string(),
            artist: artist.trim().to_string(),
            duration_sec: duration_sec.max(0.0).round() as u32,
        });
    }

    pub fn clear(&self) {
        let _ = self.tx.send(Req::Clear);
    }

    pub fn snapshot(&self) -> LyricsTrack {
        self.shared.lock().unwrap().clone()
    }
}

impl Drop for Lyrics {
    fn drop(&mut self) {
        let _ = self.tx.send(Req::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn post(hwnd: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_LYRICS, WPARAM(0), LPARAM(0));
    }
}

pub fn track_key(title: &str, artist: &str) -> String {
    format!("{}::{}", title.trim().to_ascii_lowercase(), artist.trim().to_ascii_lowercase())
}

fn fnv1a64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn cache_path(key: &str) -> Option<PathBuf> {
    let dir = Config::local_dir()?.join("lyrics");
    Some(dir.join(format!("{:016x}.lrc", fnv1a64(key))))
}

fn fetch_or_cache(title: &str, artist: &str, duration_sec: u32) -> Option<LyricsTrack> {
    let key = track_key(title, artist);
    if let Some(path) = cache_path(&key) {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Some(rest) = raw.strip_prefix("#PLAIN\n") {
                let lines = parse_plain(rest);
                return Some(LyricsTrack { key, synced: false, lines });
            }
            let lines = parse_lrc(&raw);
            if !lines.is_empty() {
                return Some(LyricsTrack { key, synced: true, lines });
            }
        }
    }

    let mut path_q = format!(
        "/api/get?track_name={}&artist_name={}",
        url_encode(title),
        url_encode(artist)
    );
    if duration_sec > 0 {
        path_q.push_str(&format!("&duration={duration_sec}"));
    }
    let body = http_get("lrclib.net", &path_q, &[("User-Agent", "Islet/0.2")])?;
    let json = parse_json(&body).ok()?;
    let synced_str = json.get("syncedLyrics").and_then(Json::as_str).filter(|s| !s.trim().is_empty());
    let plain_str = json.get("plainLyrics").and_then(Json::as_str).filter(|s| !s.trim().is_empty());

    let (synced, raw_to_save, lines) = if let Some(s) = synced_str {
        (true, s.to_string(), parse_lrc(s))
    } else {
        let p = plain_str?;
        (false, format!("#PLAIN\n{p}"), parse_plain(p))
    };

    if let Some(cp) = cache_path(&key) {
        if let Some(parent) = cp.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(cp, raw_to_save);
    }
    Some(LyricsTrack { key, synced, lines })
}

pub fn parse_plain(src: &str) -> Vec<LyricLine> {
    src.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .enumerate()
        .map(|(i, l)| LyricLine { time_ms: (i as u64) * 4000, text: l.to_string() })
        .collect()
}

/// Parses `.lrc` timestamps (`[mm:ss.xx]` or `[mm:ss.xxx]`), supporting
/// multi-timestamp lines and sorting chronologically.
pub fn parse_lrc(src: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for raw in src.lines() {
        let mut rest = raw.trim();
        let mut stamps = Vec::new();
        while let Some(after_open) = rest.strip_prefix('[') {
            let Some(close) = after_open.find(']') else { break };
            let tag = &after_open[..close];
            if let Some(ms) = parse_timestamp(tag) {
                stamps.push(ms);
                rest = &after_open[close + 1..];
            } else {
                rest = "";
                break;
            }
        }
        let text = rest.trim();
        if stamps.is_empty() || text.is_empty() {
            continue;
        }
        for time_ms in stamps {
            out.push(LyricLine { time_ms, text: text.to_string() });
        }
    }
    out.sort_by_key(|l| l.time_ms);
    out
}

fn parse_timestamp(tag: &str) -> Option<u64> {
    let (m_str, sec_part) = tag.split_once(':')?;
    let mins: u64 = m_str.trim().parse().ok()?;
    let (s_str, frac_str) = match sec_part.split_once('.') {
        Some((s, f)) => (s, f),
        None => (sec_part, "0"),
    };
    let secs: u64 = s_str.trim().parse().ok()?;
    let frac_ms: u64 = match frac_str.trim().len() {
        0 => 0,
        1 => frac_str.parse::<u64>().ok()? * 100,
        2 => frac_str.parse::<u64>().ok()? * 10,
        _ => frac_str[..3].parse::<u64>().ok()?,
    };
    Some(mins * 60_000 + secs * 1_000 + frac_ms)
}

/// Returns `(active_index, progress_0_to_1)` for karaoke liquid-gold sweep.
pub fn active_line(lines: &[LyricLine], pos_ms: u64) -> (usize, f32) {
    if lines.is_empty() {
        return (0, 0.0);
    }
    let idx = match lines.binary_search_by_key(&pos_ms, |l| l.time_ms) {
        Ok(i) => i,
        Err(0) => return (0, 0.0),
        Err(i) => i - 1,
    };
    let start = lines[idx].time_ms;
    let end = lines.get(idx + 1).map(|l| l.time_ms).unwrap_or(start + 4000);
    let span = end.saturating_sub(start).max(1) as f32;
    let p = (pos_ms.saturating_sub(start) as f32 / span).clamp(0.0, 1.0);
    (idx, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc_multi_stamp_and_sorts() {
        let lrc = r#"
        [ar:Test]
        [00:12.50][00:40.125]Hold the golden line
        [00:05.20]First light fades
        "#;
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].time_ms, 5200);
        assert_eq!(lines[0].text, "First light fades");
        assert_eq!(lines[1].time_ms, 12500);
        assert_eq!(lines[2].time_ms, 40125);
    }

    #[test]
    fn computes_active_line_and_karaoke_progress() {
        let lines = vec![
            LyricLine { time_ms: 1000, text: "a".into() },
            LyricLine { time_ms: 5000, text: "b".into() },
            LyricLine { time_ms: 9000, text: "c".into() },
        ];
        assert_eq!(active_line(&lines, 500), (0, 0.0));
        let (idx, p) = active_line(&lines, 3000);
        assert_eq!(idx, 0);
        assert!((p - 0.5).abs() < 0.01);
        let (idx2, p2) = active_line(&lines, 6000);
        assert_eq!(idx2, 1);
        assert!((p2 - 0.25).abs() < 0.01);
    }
}
