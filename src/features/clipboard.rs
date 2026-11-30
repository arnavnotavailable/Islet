//! Clipboard history: in memory only, last 50 entries (pinned ones kept).
//!
//! Event-driven through `AddClipboardFormatListener` (`WM_CLIPBOARDUPDATE`),
//! and only registered while the feature is on. Content that password
//! managers mark as private is never recorded.

use crate::features::media::Art;
use std::sync::Arc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

pub const CAP: usize = 50;

#[derive(Clone)]
pub enum ClipData {
    Text(String),
    Image { png: Vec<u8>, w: u32, h: u32, thumb: Option<Arc<Art>> },
}

impl ClipData {
    fn same(&self, o: &ClipData) -> bool {
        match (self, o) {
            (ClipData::Text(a), ClipData::Text(b)) => a == b,
            (ClipData::Image { png: a, .. }, ClipData::Image { png: b, .. }) => a == b,
            _ => false,
        }
    }

    pub fn matches(&self, q: &str) -> bool {
        match self {
            ClipData::Text(s) => q.is_empty() || s.to_lowercase().contains(&q.to_lowercase()),
            ClipData::Image { .. } => q.is_empty() || "image".contains(&q.to_lowercase()),
        }
    }
}

#[derive(Clone)]
pub struct Clip {
    pub id: u64,
    pub data: ClipData,
    pub pinned: bool,
    /// When it was copied (ms, monotonic).
    pub at: u64,
}

#[derive(Default)]
pub struct History {
    items: Vec<Clip>, // newest first
    next: u64,
}

impl History {
    pub fn items(&self) -> &[Clip] {
        &self.items
    }

    pub fn get(&self, id: u64) -> Option<&Clip> {
        self.items.iter().find(|c| c.id == id)
    }

    /// Records a copy. A repeat of something already held moves it to the top.
    pub fn push(&mut self, data: ClipData, now: u64) {
        if let Some(n) = self.items.iter().position(|c| c.data.same(&data)) {
            let mut c = self.items.remove(n);
            c.at = now;
            self.items.insert(0, c);
            return;
        }
        self.next += 1;
        self.items.insert(0, Clip { id: self.next, data, pinned: false, at: now });
        // Drop the oldest unpinned entries beyond the cap.
        while self.items.len() > CAP {
            match self.items.iter().rposition(|c| !c.pinned) {
                Some(n) => {
                    self.items.remove(n);
                }
                None => break,
            }
        }
    }

    pub fn promote(&mut self, id: u64, now: u64) {
        if let Some(n) = self.items.iter().position(|c| c.id == id) {
            let mut c = self.items.remove(n);
            c.at = now;
            self.items.insert(0, c);
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.items.retain(|c| c.id != id);
    }

    pub fn toggle_pin(&mut self, id: u64) {
        if let Some(c) = self.items.iter_mut().find(|c| c.id == id) {
            c.pinned = !c.pinned;
        }
    }

    /// Clears everything except pinned entries.
    pub fn clear(&mut self) {
        self.items.retain(|c| c.pinned);
    }

    pub fn filtered(&self, q: &str) -> Vec<&Clip> {
        self.items.iter().filter(|c| c.data.matches(q)).collect()
    }
}

/// PNG dimensions from the IHDR chunk.
pub fn png_size(png: &[u8]) -> (u32, u32) {
    if png.len() < 24 {
        return (0, 0);
    }
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    (w, h)
}

pub fn listen(hwnd: HWND, on: bool) {
    unsafe {
        if on {
            let _ = AddClipboardFormatListener(hwnd);
        } else {
            let _ = RemoveClipboardFormatListener(hwnd);
        }
    }
}

fn format(name: &str) -> u32 {
    let w = crate::sys::wide(name);
    unsafe { RegisterClipboardFormatW(PCWSTR(w.as_ptr())) }
}

/// True if the current clipboard content asks not to be recorded
/// (password managers, private windows).
pub fn excluded() -> bool {
    unsafe {
        if IsClipboardFormatAvailable(format("ExcludeClipboardContentFromMonitorProcessing")).is_ok()
            || IsClipboardFormatAvailable(format("Clipboard Viewer Ignore")).is_ok()
        {
            return true;
        }
        let cf = format("CanIncludeInClipboardHistory");
        if IsClipboardFormatAvailable(cf).is_ok() && OpenClipboard(None).is_ok() {
            let mut deny = false;
            if let Ok(h) = GetClipboardData(cf) {
                let g = HGLOBAL(h.0);
                let p = GlobalLock(g) as *const u32;
                if !p.is_null() && GlobalSize(g) >= 4 {
                    deny = *p == 0;
                }
                let _ = GlobalUnlock(g);
            }
            let _ = CloseClipboard();
            return deny;
        }
        false
    }
}

/// Lower-case exe name of the app that put the current content on the clipboard.
pub fn owner_exe() -> Option<String> {
    unsafe {
        let owner = GetClipboardOwner().ok()?;
        let mut pid = 0u32;
        GetWindowThreadProcessId(owner, Some(&mut pid));
        exe_of(pid)
    }
}

pub fn exe_of(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        Some(path.rsplit('\\').next().unwrap_or(&path).to_lowercase())
    }
}

/// "now", "4 m", "2 h", "3 d".
pub fn ago(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..=59 => "now".into(),
        60..=3599 => format!("{} m", s / 60),
        3600..=86_399 => format!("{} h", s / 3600),
        _ => format!("{} d", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> ClipData {
        ClipData::Text(s.into())
    }

    #[test]
    fn newest_first_and_repeats_move_up() {
        let mut h = History::default();
        h.push(t("a"), 1);
        h.push(t("b"), 2);
        h.push(t("a"), 3);
        let v: Vec<_> = h.items().iter().map(|c| match &c.data { ClipData::Text(s) => s.clone(), _ => String::new() }).collect();
        assert_eq!(v, ["a", "b"]);
        assert_eq!(h.items()[0].at, 3);
    }

    #[test]
    fn cap_keeps_pinned() {
        let mut h = History::default();
        h.push(t("keep"), 0);
        let id = h.items()[0].id;
        h.toggle_pin(id);
        for i in 0..CAP + 10 {
            h.push(t(&i.to_string()), i as u64 + 1);
        }
        assert_eq!(h.items().len(), CAP);
        assert!(h.get(id).is_some());
        h.clear();
        assert_eq!(h.items().len(), 1);
    }

    #[test]
    fn search_is_case_insensitive() {
        let mut h = History::default();
        h.push(t("Hello World"), 0);
        h.push(t("other"), 1);
        assert_eq!(h.filtered("world").len(), 1);
        assert_eq!(h.filtered("").len(), 2);
    }

    #[test]
    fn helpers() {
        assert_eq!(ago(5_000), "now");
        assert_eq!(ago(4 * 60_000), "4 m");
        assert_eq!(ago(2 * 3_600_000 + 5), "2 h");
        let mut png = vec![0u8; 24];
        png[16..20].copy_from_slice(&640u32.to_be_bytes());
        png[20..24].copy_from_slice(&480u32.to_be_bytes());
        assert_eq!(png_size(&png), (640, 480));
    }
}
