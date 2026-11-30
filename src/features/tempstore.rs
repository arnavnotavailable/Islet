//! Tempstore: a short-lived holding area for files, text and images.
//!
//! This module is the pure model (no Win32): items, TTL expiry, pinning and
//! the in-memory cap. OLE drag and drop, clipboard and thumbnails live in
//! `features::dnd`.
//!
//! - Files and folders are held by reference (path only).
//! - Virtual files (browser drags, archive entries) are materialized to
//!   `%LOCALAPPDATA%\Islet\tray\<id>\` and deleted when the item goes.
//! - Text and images are held in memory, capped in total; the oldest
//!   unpinned in-memory items are evicted to make room.

use crate::features::media::Art;
use std::path::PathBuf;
use std::sync::Arc;

pub const MEM_CAP: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum Payload {
    /// A file or folder somewhere on disk, held by reference.
    File { path: PathBuf, dir: bool },
    /// A file we materialized; its parent directory is ours to delete.
    Owned { path: PathBuf },
    Text(String),
    /// PNG-encoded image.
    Image { png: Vec<u8> },
}

impl Payload {
    pub fn path(&self) -> Option<&PathBuf> {
        match self {
            Payload::File { path, .. } | Payload::Owned { path } => Some(path),
            _ => None,
        }
    }

    /// Bytes held in memory.
    pub fn mem(&self) -> usize {
        match self {
            Payload::Text(s) => s.len(),
            Payload::Image { png } => png.len(),
            _ => 0,
        }
    }
}

pub struct Item {
    pub id: u64,
    pub payload: Payload,
    pub name: String,
    pub added: u64,
    pub pinned: bool,
    pub missing: bool,
    pub thumb: Option<Arc<Art>>,
}

#[derive(Debug, PartialEq)]
pub enum Refused {
    TooLarge,
}

pub struct Store {
    items: Vec<Item>,
    /// `None` = keep until cleared.
    pub ttl_ms: Option<u64>,
    cap: usize,
    next: u64,
}

impl Store {
    pub fn new(ttl_ms: Option<u64>, cap: usize) -> Self {
        Store { items: Vec::new(), ttl_ms, cap, next: 1 }
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn get(&self, id: u64) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }
    pub fn get_mut(&mut self, id: u64) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.id == id)
    }

    pub fn mem_used(&self) -> usize {
        self.items.iter().map(|i| i.payload.mem()).sum()
    }

    /// Reserves an id for an item about to be added (used to name its folder).
    pub fn reserve_id(&mut self) -> u64 {
        let id = self.next;
        self.next += 1;
        id
    }

    /// Adds an item. Re-dropping a file already held refreshes its timer
    /// instead of adding a duplicate. Returns the item's id and any items
    /// evicted to stay under the memory cap (the caller cleans them up).
    pub fn add(
        &mut self,
        id: Option<u64>,
        payload: Payload,
        name: String,
        thumb: Option<Arc<Art>>,
        now: u64,
    ) -> Result<(u64, Vec<Item>), Refused> {
        if let Payload::File { path, .. } = &payload {
            if let Some(it) = self.items.iter_mut().find(|i| i.payload.path() == Some(path)) {
                it.added = now;
                it.missing = false;
                return Ok((it.id, Vec::new()));
            }
        }
        let size = payload.mem();
        if size > self.cap {
            return Err(Refused::TooLarge);
        }
        let mut evicted = Vec::new();
        while self.mem_used() + size > self.cap {
            // Oldest unpinned in-memory item first, then oldest pinned.
            let victim = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, i)| i.payload.mem() > 0)
                .min_by_key(|(_, i)| (i.pinned, i.added))
                .map(|(n, _)| n);
            match victim {
                Some(n) => evicted.push(self.items.remove(n)),
                None => return Err(Refused::TooLarge),
            }
        }
        let id = id.unwrap_or_else(|| self.reserve_id());
        self.items.push(Item { id, payload, name, added: now, pinned: false, missing: false, thumb });
        Ok((id, evicted))
    }

    pub fn remove(&mut self, id: u64) -> Option<Item> {
        let n = self.items.iter().position(|i| i.id == id)?;
        Some(self.items.remove(n))
    }

    pub fn clear(&mut self) -> Vec<Item> {
        std::mem::take(&mut self.items)
    }

    pub fn toggle_pin(&mut self, id: u64, now: u64) {
        if let Some(i) = self.get_mut(id) {
            i.pinned = !i.pinned;
            // Unpinning restarts the clock, so it doesn't vanish instantly.
            i.added = now;
        }
    }

    fn deadline(&self, i: &Item) -> Option<u64> {
        if i.pinned {
            return None;
        }
        self.ttl_ms.map(|t| i.added + t)
    }

    /// Removes and returns expired items.
    pub fn expire(&mut self, now: u64) -> Vec<Item> {
        let mut gone = Vec::new();
        let mut n = 0;
        while n < self.items.len() {
            if self.deadline(&self.items[n]).is_some_and(|d| d <= now) {
                gone.push(self.items.remove(n));
            } else {
                n += 1;
            }
        }
        gone
    }

    /// Milliseconds until the next item expires, if any will.
    pub fn next_deadline(&self, now: u64) -> Option<u64> {
        self.items.iter().filter_map(|i| self.deadline(i)).min().map(|d| d.saturating_sub(now))
    }

    /// Fraction of lifetime left (1.0 → 0.0). `None` for pinned / no TTL.
    pub fn remaining(&self, i: &Item, now: u64) -> Option<f32> {
        let d = self.deadline(i)?;
        let ttl = self.ttl_ms? as f32;
        Some((d.saturating_sub(now) as f32 / ttl).clamp(0.0, 1.0))
    }
}

/// "report-final-v2.pdf" → "report-f…v2.pdf" when longer than `max` chars.
pub fn middle_ellipsis(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max || max < 5 {
        return s.to_string();
    }
    let tail = (max - 1) / 2;
    let head = max - 1 - tail;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// First non-empty line of `s`, trimmed.
pub fn first_line(s: &str) -> &str {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Payload {
        Payload::Text(s.into())
    }

    #[test]
    fn items_expire_after_ttl() {
        let mut s = Store::new(Some(1000), MEM_CAP);
        s.add(None, text("a"), "a".into(), None, 0).unwrap();
        s.add(None, text("b"), "b".into(), None, 500).unwrap();
        assert_eq!(s.next_deadline(0), Some(1000));
        assert!(s.expire(999).is_empty());
        let gone = s.expire(1000);
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].name, "a");
        assert_eq!(s.next_deadline(1000), Some(500));
        s.expire(1500);
        assert!(s.is_empty());
        assert_eq!(s.next_deadline(1500), None);
    }

    #[test]
    fn pinned_items_never_expire() {
        let mut s = Store::new(Some(1000), MEM_CAP);
        let (id, _) = s.add(None, text("a"), "a".into(), None, 0).unwrap();
        s.toggle_pin(id, 0);
        assert_eq!(s.next_deadline(0), None);
        assert!(s.expire(10_000).is_empty());
        assert_eq!(s.remaining(s.get(id).unwrap(), 10), None);
        s.toggle_pin(id, 10_000);
        assert_eq!(s.next_deadline(10_000), Some(1000));
    }

    #[test]
    fn keep_until_cleared() {
        let mut s = Store::new(None, MEM_CAP);
        s.add(None, text("a"), "a".into(), None, 0).unwrap();
        assert!(s.expire(u64::MAX / 2).is_empty());
        assert_eq!(s.clear().len(), 1);
    }

    #[test]
    fn remaining_fraction() {
        let s = {
            let mut s = Store::new(Some(1000), MEM_CAP);
            s.add(None, text("a"), "a".into(), None, 0).unwrap();
            s
        };
        let i = &s.items()[0];
        assert_eq!(s.remaining(i, 0), Some(1.0));
        assert_eq!(s.remaining(i, 250), Some(0.75));
        assert_eq!(s.remaining(i, 5000), Some(0.0));
    }

    #[test]
    fn duplicate_file_refreshes_timer() {
        let mut s = Store::new(Some(1000), MEM_CAP);
        let p = Payload::File { path: "C:\\x.txt".into(), dir: false };
        let (a, _) = s.add(None, p.clone(), "x".into(), None, 0).unwrap();
        let (b, _) = s.add(None, p, "x".into(), None, 900).unwrap();
        assert_eq!(a, b);
        assert_eq!(s.len(), 1);
        assert_eq!(s.next_deadline(900), Some(1000));
    }

    #[test]
    fn memory_cap_evicts_oldest_and_refuses_oversized() {
        let mut s = Store::new(Some(1000), 10);
        s.add(None, text("aaaa"), "1".into(), None, 0).unwrap();
        s.add(None, text("bbbb"), "2".into(), None, 1).unwrap();
        let (_, ev) = s.add(None, text("cccc"), "3".into(), None, 2).unwrap();
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].name, "1");
        assert!(s.mem_used() <= 10);
        assert!(matches!(s.add(None, text("way too long"), "x".into(), None, 3), Err(Refused::TooLarge)));
        // Files cost no memory and are never evicted for space.
        s.add(None, Payload::File { path: "C:\\f".into(), dir: false }, "f".into(), None, 4).unwrap();
        assert_eq!(s.len(), 3);
    }

    #[test]
    fn name_helpers() {
        assert_eq!(middle_ellipsis("short.txt", 12), "short.txt");
        assert_eq!(middle_ellipsis("report-final-version-2.pdf", 13), "report…-2.pdf");
        assert_eq!(middle_ellipsis("report-final-version-2.pdf", 13).chars().count(), 13);
        assert_eq!(first_line("\n  \n  hello world \nsecond"), "hello world");
    }
}
