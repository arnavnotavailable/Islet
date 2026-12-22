//! Now-playing via Windows' System Media Transport Controls (SMTC).
//! Works with anything that integrates with SMTC: Spotify, browsers, Apple
//! Music, VLC, Groove, etc.
//!
//! One worker thread owns the session manager. It sleeps on a channel; WinRT
//! events (raised on system threads) and UI commands both just send into
//! that channel. After handling a burst, the worker publishes a `Snapshot`
//! and posts `WM_APP_MEDIA` to the window. No polling anywhere: between
//! events the thread is blocked and costs nothing.
//!
//! Album art is decoded here with WIC, center-cropped and scaled straight to
//! the size it is drawn at, then the source stream and decoder are dropped.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use windows::core::{Result, HSTRING};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::*;
use windows::Storage::Streams::IRandomAccessStreamReference;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::WinRT::CreateStreamOverRandomAccessStream;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_APP_MEDIA: u32 = WM_APP + 10;

/// Decoded album art, premultiplied BGRA, `w * 4` stride.
pub struct Art {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

impl std::fmt::Debug for Art {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Art").field("w", &self.w).field("h", &self.h).field("bytes", &self.px.len()).finish()
    }
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub active: bool,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// Seconds into the track at `stamp`.
    pub position: f64,
    pub duration: f64,
    pub rate: f64,
    /// FILETIME (100 ns ticks) at which `position` was valid.
    pub stamp: i64,
    pub can_prev: bool,
    pub can_next: bool,
    pub can_toggle: bool,
    pub can_seek: bool,
    pub session_index: usize,
    pub session_count: usize,
    pub art: Option<Arc<Art>>,
}

pub fn now_filetime() -> i64 {
    let ft = unsafe { GetSystemTimePreciseAsFileTime() };
    ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64
}

impl Snapshot {
    /// Position interpolated to now from the last timeline update.
    pub fn position_now(&self) -> f64 {
        let mut p = self.position;
        if self.playing && self.stamp > 0 {
            let dt = (now_filetime() - self.stamp) as f64 / 1e7;
            p += dt.max(0.0) * self.rate;
        }
        if self.duration > 0.0 {
            p.clamp(0.0, self.duration)
        } else {
            p.max(0.0)
        }
    }

    pub fn same_track(&self, o: &Snapshot) -> bool {
        self.title == o.title && self.artist == o.artist
    }
}

pub enum Cmd {
    /// Playback or timeline changed.
    Refresh,
    /// Track metadata changed: refresh and re-decode art.
    Props,
    /// The session list or current session changed.
    Sessions,
    Toggle,
    Next,
    Prev,
    Seek(f64),
    /// Show the next session (when several apps are playing).
    Cycle,
    /// Art pixel size changed (DPI change).
    ArtSize(u32),
    Quit,
}

pub struct Media {
    tx: Sender<Cmd>,
    shared: Arc<Mutex<Snapshot>>,
    thread: Option<JoinHandle<()>>,
}

impl Media {
    pub fn start(hwnd: HWND, art_px: u32) -> Media {
        let (tx, rx) = channel();
        let shared = Arc::new(Mutex::new(Snapshot::default()));
        let (t2, s2, h) = (tx.clone(), shared.clone(), hwnd.0 as isize);
        let thread = std::thread::Builder::new()
            .name("islet-media".into())
            .stack_size(256 * 1024)
            .spawn(move || worker(t2, rx, s2, h, art_px))
            .ok();
        Media { tx, shared, thread }
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }

    pub fn snapshot(&self) -> Snapshot {
        self.shared.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

type Session = GlobalSystemMediaTransportControlsSession;

struct Sub {
    session: Session,
    tokens: [i64; 3],
}

fn subscribe(s: &Session, tx: &Sender<Cmd>) -> Sub {
    let (a, b, c) = (tx.clone(), tx.clone(), tx.clone());
    let t0 = s
        .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = a.send(Cmd::Props);
            Ok(())
        }))
        .unwrap_or(0);
    let t1 = s
        .PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = b.send(Cmd::Refresh);
            Ok(())
        }))
        .unwrap_or(0);
    let t2 = s
        .TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = c.send(Cmd::Refresh);
            Ok(())
        }))
        .unwrap_or(0);
    Sub { session: s.clone(), tokens: [t0, t1, t2] }
}

fn unsubscribe(sub: &Sub) {
    let _ = sub.session.RemoveMediaPropertiesChanged(sub.tokens[0]);
    let _ = sub.session.RemovePlaybackInfoChanged(sub.tokens[1]);
    let _ = sub.session.RemoveTimelinePropertiesChanged(sub.tokens[2]);
}

fn sessions(mgr: &GlobalSystemMediaTransportControlsSessionManager) -> Vec<Session> {
    let Ok(v) = mgr.GetSessions() else { return Vec::new() };
    let n = v.Size().unwrap_or(0);
    (0..n).filter_map(|i| v.GetAt(i).ok()).collect()
}

fn is_playing(s: &Session) -> bool {
    s.GetPlaybackInfo()
        .and_then(|p| p.PlaybackStatus())
        .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false)
}

fn app_id(s: &Session) -> HSTRING {
    s.SourceAppUserModelId().unwrap_or_default()
}

/// The session to show: the one the user cycled to, else whichever is
/// playing, else Windows' current session.
fn choose(mgr: &GlobalSystemMediaTransportControlsSessionManager, list: &[Session], pinned: &Option<HSTRING>) -> Option<usize> {
    if let Some(id) = pinned {
        if let Some(i) = list.iter().position(|s| &app_id(s) == id) {
            return Some(i);
        }
    }
    let current = mgr.GetCurrentSession().ok().map(|s| app_id(&s));
    if let Some(i) = list.iter().position(|s| is_playing(s) && Some(app_id(s)) == current) {
        return Some(i);
    }
    if let Some(i) = list.iter().position(is_playing) {
        return Some(i);
    }
    if let Some(cur) = current {
        if let Some(i) = list.iter().position(|s| app_id(s) == cur) {
            return Some(i);
        }
    }
    (!list.is_empty()).then_some(0)
}

fn worker(tx: Sender<Cmd>, rx: Receiver<Cmd>, shared: Arc<Mutex<Snapshot>>, hwnd: isize, mut art_px: u32) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let hwnd = HWND(hwnd as *mut _);
    let publish = |snap: Snapshot| {
        if let Ok(mut s) = shared.lock() {
            *s = snap;
        }
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_MEDIA, WPARAM(0), LPARAM(0));
        }
    };

    let Ok(mgr) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|op| op.join()) else {
        crate::log!("SMTC unavailable");
        return;
    };
    let (a, b) = (tx.clone(), tx.clone());
    let tok_cur = mgr
        .CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
            let _ = a.send(Cmd::Sessions);
            Ok(())
        }))
        .unwrap_or(0);
    let tok_list = mgr
        .SessionsChanged(&TypedEventHandler::new(move |_, _| {
            let _ = b.send(Cmd::Sessions);
            Ok(())
        }))
        .unwrap_or(0);

    let mut subs: Vec<Sub> = Vec::new();
    let mut list: Vec<Session> = Vec::new();
    let mut pinned: Option<HSTRING> = None;
    let mut art: Option<Arc<Art>> = None;
    let mut art_for: (HSTRING, String, String) = Default::default();
    let mut first = true;

    'outer: loop {
        let mut cmds = Vec::new();
        if first {
            cmds.push(Cmd::Sessions);
            first = false;
        } else {
            match rx.recv() {
                Ok(c) => cmds.push(c),
                Err(_) => break,
            }
        }
        // Coalesce bursts: apps often fire several events per change.
        while let Ok(c) = rx.try_recv() {
            cmds.push(c);
        }
        let (mut refresh, mut resub, mut props) = (false, false, false);
        let cur = choose(&mgr, &list, &pinned).map(|i| list[i].clone());
        for c in cmds {
            match c {
                Cmd::Quit => break 'outer,
                Cmd::Sessions => {
                    resub = true;
                    refresh = true;
                    props = true;
                }
                Cmd::Refresh => refresh = true,
                Cmd::Props => {
                    refresh = true;
                    props = true;
                }
                Cmd::ArtSize(px) => {
                    art_px = px;
                    props = true;
                    refresh = true;
                    art_for = Default::default();
                }
                Cmd::Cycle => {
                    if let Some(i) = choose(&mgr, &list, &pinned) {
                        if list.len() > 1 {
                            pinned = Some(app_id(&list[(i + 1) % list.len()]));
                            refresh = true;
                            props = true;
                        }
                    }
                }
                cmd => {
                    if let Some(s) = &cur {
                        // Fire and forget; the session reports the result through events.
                        let _ = match cmd {
                            Cmd::Toggle => s.TryTogglePlayPauseAsync().map(|_| ()),
                            Cmd::Next => s.TrySkipNextAsync().map(|_| ()),
                            Cmd::Prev => s.TrySkipPreviousAsync().map(|_| ()),
                            Cmd::Seek(sec) => s.TryChangePlaybackPositionAsync((sec * 1e7) as i64).map(|_| ()),
                            _ => Ok(()),
                        };
                    }
                }
            }
        }
        if resub {
            for s in &subs {
                unsubscribe(s);
            }
            list = sessions(&mgr);
            subs = list.iter().map(|s| subscribe(s, &tx)).collect();
            if let Some(p) = &pinned {
                if !list.iter().any(|s| &app_id(s) == p) {
                    pinned = None;
                }
            }
        }
        if !refresh {
            continue;
        }
        let Some(idx) = choose(&mgr, &list, &pinned) else {
            art = None;
            art_for = Default::default();
            publish(Snapshot::default());
            continue;
        };
        let s = &list[idx];
        let mut snap = read_session(s).unwrap_or_default();
        snap.session_index = idx;
        snap.session_count = list.len();
        let key = (app_id(s), snap.title.clone(), snap.artist.clone());
        if props || key != art_for {
            // Metadata often arrives before the new thumbnail does; the next
            // MediaPropertiesChanged event decodes again.
            art = s
                .TryGetMediaPropertiesAsync()
                .and_then(|op| op.join())
                .and_then(|p| p.Thumbnail())
                .ok()
                .and_then(|t| decode_art(&t, art_px).ok())
                .map(Arc::new);
            art_for = key;
        }
        snap.art = art.clone();
        publish(snap);
    }

    for s in &subs {
        unsubscribe(s);
    }
    let _ = mgr.RemoveCurrentSessionChanged(tok_cur);
    let _ = mgr.RemoveSessionsChanged(tok_list);
    drop(list);
    drop(mgr);
    unsafe { CoUninitialize() };
}

fn read_session(s: &Session) -> Result<Snapshot> {
    let mut snap = Snapshot { active: true, rate: 1.0, ..Default::default() };
    if let Ok(p) = s.TryGetMediaPropertiesAsync().and_then(|op| op.join()) {
        snap.title = p.Title().map(|h| h.to_string()).unwrap_or_default();
        snap.artist = p.Artist().map(|h| h.to_string()).unwrap_or_default();
    }
    let pb = s.GetPlaybackInfo()?;
    snap.playing = pb.PlaybackStatus()? == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    if let Ok(r) = pb.PlaybackRate().and_then(|r| r.Value()) {
        if r > 0.0 {
            snap.rate = r;
        }
    }
    if let Ok(c) = pb.Controls() {
        snap.can_prev = c.IsPreviousEnabled().unwrap_or(false);
        snap.can_next = c.IsNextEnabled().unwrap_or(false);
        snap.can_toggle = c.IsPlayPauseToggleEnabled().unwrap_or(false)
            || c.IsPlayEnabled().unwrap_or(false)
            || c.IsPauseEnabled().unwrap_or(false);
        snap.can_seek = c.IsPlaybackPositionEnabled().unwrap_or(false);
    }
    if let Ok(t) = s.GetTimelineProperties() {
        let start = t.StartTime().map(|d| d.Duration).unwrap_or(0);
        let end = t.EndTime().map(|d| d.Duration).unwrap_or(0);
        snap.duration = (end - start).max(0) as f64 / 1e7;
        snap.position = (t.Position().map(|d| d.Duration).unwrap_or(0) - start) as f64 / 1e7;
        snap.stamp = t.LastUpdatedTime().map(|d| d.UniversalTime).unwrap_or(0);
        // Some apps never refresh the stamp; never extrapolate from the distant past.
        if snap.stamp <= 0 || now_filetime() - snap.stamp > 60 * 60 * 10_000_000 {
            snap.stamp = now_filetime();
        }
    }
    if snap.duration <= 0.0 {
        snap.can_seek = false;
    }
    Ok(snap)
}

pub(crate) fn decode_art(r: &IRandomAccessStreamReference, px: u32) -> Result<Art> {
    unsafe {
        let stream = r.OpenReadAsync()?.join()?;
        let istream: IStream = CreateStreamOverRandomAccessStream(&stream)?;
        decode_square(&istream, px)
    }
}

/// Decodes any WIC-readable image, center-crops it to a square and scales it
/// to `px`×`px` premultiplied BGRA.
pub fn decode_square(istream: &IStream, px: u32) -> Result<Art> {
    let px = px.clamp(16, 512);
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let dec = wic.CreateDecoderFromStream(istream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = dec.GetFrame(0)?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h)?;
        if w == 0 || h == 0 {
            return Err(E_FAIL.into());
        }
        // Center-crop to square (video thumbnails are usually 16:9).
        let side = w.min(h);
        let clip = wic.CreateBitmapClipper()?;
        let rect = WICRect { X: ((w - side) / 2) as i32, Y: ((h - side) / 2) as i32, Width: side as i32, Height: side as i32 };
        clip.Initialize(&frame, &rect)?;
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&clip, px, px, WICBitmapInterpolationModeHighQualityCubic)?;
        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut buf = vec![0u8; (px * px * 4) as usize];
        conv.CopyPixels(std::ptr::null(), px * 4, &mut buf)?;
        Ok(Art { w: px, h: px, px: buf })
    }
}
/// "3:07", or "1:02:09" past an hour.
pub fn fmt_time(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    let (h, m, s) = (t / 3600, (t / 60) % 60, t % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_format() {
        assert_eq!(fmt_time(0.0), "0:00");
        assert_eq!(fmt_time(187.9), "3:07");
        assert_eq!(fmt_time(3729.0), "1:02:09");
        assert_eq!(fmt_time(-5.0), "0:00");
    }

    #[test]
    fn position_is_clamped_and_static_when_paused() {
        let s = Snapshot { playing: false, position: 50.0, duration: 40.0, rate: 1.0, stamp: 1, ..Default::default() };
        assert_eq!(s.position_now(), 40.0);
        let s = Snapshot { playing: true, position: 10.0, duration: 100.0, rate: 1.0, stamp: now_filetime(), ..Default::default() };
        let p = s.position_now();
        assert!((10.0..10.5).contains(&p), "{p}");
    }
}
