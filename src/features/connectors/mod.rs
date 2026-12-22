//! Local Named Pipe (`\\.\pipe\islet-v1`) server supporting both v1 NDJSON
//! (`scene`, `capsule`, `alert`, `remove`, `control`, `ping`) and v2 upgrades:
//! - `hello` / `welcome` capability handshake + `state_changed` broadcasts
//! - native structured `"type": "widget"` templates (`timer`, `progress`, `status`, `quota`)
//! - optional `ttl_ms` auto-cleanup
//! - explicit `"handoff": "collapse_and_focus"` action handoff

pub mod json;
pub mod scene;

use json::{parse as parse_json, quote, Json};
use scene::{parse_command, Command};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, INFINITE,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_APP_CONNECTOR: u32 = WM_APP + 90;
pub const PIPE_NAME: &str = r"\\.\pipe\islet-v1";
const MAX_CLIENTS: usize = 16;
const BUF_SIZE: u32 = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Handoff {
    None,
    CollapseAndFocus,
}

#[derive(Clone, Debug)]
pub struct WidgetAction {
    pub id: String,
    pub label: String,
    pub primary: bool,
    pub handoff: Handoff,
}

#[derive(Clone, Debug)]
pub struct WidgetSpec {
    pub id: String,
    pub template: String, // "timer" | "progress" | "status" | "quota"
    pub title: String,
    pub subtitle: String,
    pub value: String,
    pub progress: Option<f32>,
    pub actions: Vec<WidgetAction>,
    pub ttl_ms: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct IsletState {
    pub media_active: bool,
    pub glass: bool,
    pub bulk_mode: bool,
    pub available_capsule_width: u32,
    pub reduce_motion: bool,
}

impl IsletState {
    pub fn to_json(&self) -> String {
        format!(
            r#"{{"media_active":{},"glass":{},"bulk_mode":{},"available_capsule_width":{},"reduce_motion":{}}}"#,
            self.media_active, self.glass, self.bulk_mode, self.available_capsule_width, self.reduce_motion
        )
    }
}

#[derive(Clone, Debug)]
pub enum Event {
    Command { client_id: u64, cmd: Command },
    Hello { client_id: u64, app: String, protocol: u32 },
    Widget { client_id: u64, spec: WidgetSpec },
    Notification { client_id: u64, id: String, app: String, title: String, body: String },
    Disconnected { client_id: u64 },
}

struct ClientWriter {
    pipe: isize,
    event: isize,
}

struct Shared {
    hwnd: isize,
    queue: Mutex<VecDeque<Event>>,
    writers: Mutex<HashMap<u64, Arc<Mutex<ClientWriter>>>>,
    owners: Mutex<HashMap<String, u64>>,
    state: Mutex<IsletState>,
    stop: AtomicBool,
    stop_event: isize,
    next_id: AtomicU64,
}

impl Shared {
    fn push(&self, ev: Event) {
        self.queue.lock().unwrap().push_back(ev);
        if self.hwnd != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_APP_CONNECTOR, WPARAM(0), LPARAM(0));
            }
        }
    }
}

pub struct Connectors {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Connectors {
    pub fn start(hwnd: HWND, initial_state: IsletState) -> Option<Self> {
        Self::start_on(hwnd.0 as isize, PIPE_NAME.to_string(), initial_state)
    }

    pub(crate) fn start_on(hwnd: isize, pipe_name: String, initial_state: IsletState) -> Option<Self> {
        let stop_event = unsafe { CreateEventW(None, true, false, PCWSTR::null()).ok()? };
        let shared = Arc::new(Shared {
            hwnd,
            queue: Mutex::new(VecDeque::new()),
            writers: Mutex::new(HashMap::new()),
            owners: Mutex::new(HashMap::new()),
            state: Mutex::new(initial_state),
            stop: AtomicBool::new(false),
            stop_event: stop_event.0 as isize,
            next_id: AtomicU64::new(1),
        });
        let s2 = shared.clone();
        let thread = std::thread::Builder::new()
            .name("islet-pipe".into())
            .stack_size(256 * 1024)
            .spawn(move || accept_loop(s2, &pipe_name))
            .ok()?;
        Some(Connectors { shared, thread: Some(thread) })
    }

    pub fn take_events(&self) -> Vec<Event> {
        self.shared.queue.lock().unwrap().drain(..).collect()
    }

    pub fn set_owner(&self, connector_id: &str, client_id: u64) {
        self.shared.owners.lock().unwrap().insert(connector_id.to_string(), client_id);
    }

    pub fn clear_owner(&self, connector_id: &str) {
        self.shared.owners.lock().unwrap().remove(connector_id);
    }

    pub fn is_owned_by(&self, connector_id: &str, client_id: u64) -> bool {
        self.shared.owners.lock().unwrap().get(connector_id).copied() == Some(client_id)
    }

    pub fn update_state(&self, st: IsletState) {
        let msg = format!(r#"{{"type":"state_changed","state":{}}}"#, st.to_json());
        *self.shared.state.lock().unwrap() = st;
        let writers: Vec<_> = self.shared.writers.lock().unwrap().values().cloned().collect();
        for w in writers {
            let guard = w.lock().unwrap();
            let _ = write_line(&guard, &msg);
        }
    }

    pub fn send_action(&self, connector_id: &str, action_id: &str) -> bool {
        let client_id = match self.shared.owners.lock().unwrap().get(connector_id).copied() {
            Some(id) => id,
            None => return false,
        };
        let writer = match self.shared.writers.lock().unwrap().get(&client_id).cloned() {
            Some(w) => w,
            None => return false,
        };
        let msg = format!(r#"{{"type":"action","id":{},"action":{}}}"#, quote(connector_id), quote(action_id));
        let guard = writer.lock().unwrap();
        write_line(&guard, &msg)
    }

    pub fn send_welcome(&self, client_id: u64) {
        let writer = match self.shared.writers.lock().unwrap().get(&client_id).cloned() {
            Some(w) => w,
            None => return,
        };
        let st = self.shared.state.lock().unwrap().to_json();
        let msg = format!(r#"{{"type":"welcome","protocol":2,"state":{st}}}"#);
        let guard = writer.lock().unwrap();
        let _ = write_line(&guard, &msg);
    }
}

impl Drop for Connectors {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        unsafe {
            let _ = SetEvent(HANDLE(self.shared.stop_event as *mut _));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        unsafe {
            let _ = CloseHandle(HANDLE(self.shared.stop_event as *mut _));
        }
    }
}

pub fn is_open_handoff_action(action_id: &str, label: &str) -> bool {
    let a = action_id.trim().to_ascii_lowercase();
    matches!(a.as_str(), "open" | "open_app" | "open_window" | "restore" | "show" | "focus")
        || label.trim().eq_ignore_ascii_case("open")
}

fn looks_like_timer_value(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty() && t.len() <= 16 && t.contains(':') && t.chars().any(|c| c.is_ascii_digit())
}

/// Converts a legacy v1 `Command::Scene` (such as Skinsick's Timer/Pomodoro/Stopwatch)
/// into Islet 0.2's native `WidgetSpec`, preserving exact button IDs for pipe callbacks
/// and automatically applying `CollapseAndFocus` handoff on `Open` buttons.
pub fn widget_from_v1_scene(
    s: &scene::Scene,
    fallback_value: Option<&str>,
    fallback_progress: Option<f32>,
) -> WidgetSpec {
    use crate::render::text::Style;
    let mut progress: Option<f32> = None;
    let mut texts: Vec<(Style, String)> = Vec::new();
    let mut actions: Vec<WidgetAction> = Vec::new();

    for node in &s.nodes {
        match node {
            scene::Node::Arc { sweep_deg, .. } if progress.is_none() => {
                progress = Some((sweep_deg.abs() / 360.0).clamp(0.0, 1.0));
            }
            scene::Node::Progress { value, .. } if progress.is_none() => {
                progress = Some(value.clamp(0.0, 1.0));
            }
            scene::Node::Text { text, style, .. } => {
                let t = text.trim();
                if !t.is_empty() {
                    texts.push((*style, t.to_string()));
                }
            }
            scene::Node::Button { id, label, .. } => {
                let handoff = if is_open_handoff_action(id, label) {
                    Handoff::CollapseAndFocus
                } else {
                    Handoff::None
                };
                actions.push(WidgetAction {
                    id: id.clone(),
                    label: label.clone(),
                    primary: handoff == Handoff::CollapseAndFocus,
                    handoff,
                });
            }
            _ => {}
        }
    }

    // Extract prominent countdown / value string
    let value_idx = texts
        .iter()
        .position(|(st, t)| matches!(st, Style::MonoHero | Style::MonoMid) || looks_like_timer_value(t))
        .or_else(|| texts.iter().position(|(st, _)| *st == Style::Mono));
    let value = value_idx
        .map(|i| texts[i].1.clone())
        .or_else(|| fallback_value.map(str::to_string))
        .unwrap_or_default();

    // Extract title (prefer explicit scene.title unless generic "Custom")
    let mut title_idx: Option<usize> = None;
    let title = if !s.title.trim().is_empty() && !s.title.trim().eq_ignore_ascii_case("custom") {
        s.title.trim().to_string()
    } else if let Some(i) = texts
        .iter()
        .enumerate()
        .find(|(i, _)| Some(*i) != value_idx)
        .map(|(i, _)| i)
    {
        title_idx = Some(i);
        texts[i].1.clone()
    } else {
        "Timer".into()
    };

    // Extract subtitle from remaining descriptive text nodes
    let subs: Vec<&str> = texts
        .iter()
        .enumerate()
        .filter(|(i, (_, t))| {
            Some(*i) != value_idx && Some(*i) != title_idx && !t.eq_ignore_ascii_case(&title)
        })
        .map(|(_, (_, t))| t.as_str())
        .take(2)
        .collect();
    let subtitle = subs.join(" · ");

    WidgetSpec {
        id: s.id.clone(),
        template: "timer".into(),
        title,
        subtitle,
        value,
        progress: progress.or(fallback_progress),
        actions,
        ttl_ms: None,
    }
}

/// Extracts `(text_label, progress_ring)` from a v1 `CapsuleSpec`.
pub fn capsule_summary(spec: &scene::CapsuleSpec) -> (Option<String>, Option<f32>) {
    let mut text = None;
    let mut ring = None;
    for slot in [spec.left.as_ref(), spec.right.as_ref(), spec.badge.as_ref()].into_iter().flatten() {
        match slot {
            scene::CapsuleSlot::Text { text: t, .. } if !t.trim().is_empty() && text.is_none() => {
                text = Some(t.trim().to_string());
            }
            scene::CapsuleSlot::Icon { text: Some(t), .. } if !t.trim().is_empty() && text.is_none() => {
                text = Some(t.trim().to_string());
            }
            scene::CapsuleSlot::Ring { value, show_pct, .. } => {
                if ring.is_none() {
                    ring = Some(value.clamp(0.0, 1.0));
                }
                if *show_pct && text.is_none() {
                    text = Some(format!("{}%", (value.clamp(0.0, 1.0) * 100.0).round() as i32));
                }
            }
            _ => {}
        }
    }
    (text, ring)
}

pub fn parse_v2_line(client_id: u64, line: &str) -> Option<Event> {
    if let Ok(json) = parse_json(line) {
        match json.get("type").and_then(Json::as_str) {
            Some("hello") => {
                let app = json.get("app").and_then(Json::as_str).unwrap_or("app").to_string();
                let protocol = json.get("protocol").and_then(Json::as_i64).unwrap_or(2) as u32;
                return Some(Event::Hello { client_id, app, protocol });
            }
            Some("widget") => {
                let id = json.get("id").and_then(Json::as_str).unwrap_or("widget").to_string();
                let template = json.get("template").and_then(Json::as_str).unwrap_or("status").to_string();
                let title = json.get("title").and_then(Json::as_str).unwrap_or("").to_string();
                let subtitle = json.get("subtitle").and_then(Json::as_str).unwrap_or("").to_string();
                let value = json.get("value").and_then(Json::as_str).unwrap_or("").to_string();
                let progress = json.get("progress").and_then(Json::as_f64).map(|f| (f as f32).clamp(0.0, 1.0));
                let ttl_ms = json.get("ttl_ms").and_then(Json::as_i64).filter(|&v| v > 0).map(|v| v as u64);
                let actions = json
                    .get("actions")
                    .and_then(Json::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|a| {
                                let aid = a.get("id")?.as_str()?.to_string();
                                let label = a.get("label").and_then(Json::as_str).unwrap_or(&aid).to_string();
                                let primary = a.get("role").and_then(Json::as_str) == Some("primary");
                                let explicit = a.get("handoff").and_then(Json::as_str);
                                let handoff = if explicit == Some("collapse_and_focus")
                                    || (explicit.is_none() && aid.eq_ignore_ascii_case("open"))
                                {
                                    Handoff::CollapseAndFocus
                                } else {
                                    Handoff::None
                                };
                                Some(WidgetAction { id: aid, label, primary, handoff })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                return Some(Event::Widget {
                    client_id,
                    spec: WidgetSpec { id, template, title, subtitle, value, progress, actions, ttl_ms },
                });
            }
            Some("notification") => {
                let id = json.get("id").and_then(Json::as_str).unwrap_or("notif").to_string();
                let app = json.get("app").and_then(Json::as_str).unwrap_or("App").to_string();
                let title = json.get("title").and_then(Json::as_str).unwrap_or("").to_string();
                let body = json.get("body").and_then(Json::as_str).unwrap_or("").to_string();
                return Some(Event::Notification { client_id, id, app, title, body });
            }
            _ => {}
        }
    }
    let cmd = parse_command(line).ok()?;
    Some(Event::Command { client_id, cmd })
}

fn accept_loop(shared: Arc<Shared>, pipe_name: &str) {
    let wname = crate::sys::wide(pipe_name);
    let stop_h = HANDLE(shared.stop_event as *mut _);
    while !shared.stop.load(Ordering::SeqCst) {
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(wname.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                MAX_CLIENTS as u32,
                BUF_SIZE,
                BUF_SIZE,
                0,
                None,
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            std::thread::sleep(std::time::Duration::from_millis(250));
            continue;
        }
        let Ok(conn_ev) = (unsafe { CreateEventW(None, true, false, PCWSTR::null()) }) else {
            unsafe { let _ = CloseHandle(pipe); }
            break;
        };
        let mut ov = OVERLAPPED { hEvent: conn_ev, ..Default::default() };
        let connected = unsafe {
            match ConnectNamedPipe(pipe, Some(&mut ov)) {
                Ok(()) => true,
                Err(e) => {
                    let code = WIN32_ERROR::from_error(&e);
                    if code == Some(ERROR_PIPE_CONNECTED) {
                        true
                    } else if code == Some(ERROR_IO_PENDING) {
                        let wait = WaitForMultipleObjects(&[stop_h, conn_ev], false, INFINITE);
                        if wait == WAIT_OBJECT_0 {
                            let _ = CancelIoEx(pipe, Some(&ov));
                            false
                        } else {
                            let mut tr = 0u32;
                            GetOverlappedResult(pipe, &ov, &mut tr, false).is_ok()
                        }
                    } else {
                        false
                    }
                }
            }
        };
        unsafe { let _ = CloseHandle(conn_ev); }
        if !connected || shared.stop.load(Ordering::SeqCst) {
            unsafe {
                let _ = DisconnectNamedPipe(pipe);
                let _ = CloseHandle(pipe);
            }
            continue;
        }
        let client_id = shared.next_id.fetch_add(1, Ordering::Relaxed);
        let pipe_raw = pipe.0 as isize;
        let s2 = shared.clone();
        let _ = std::thread::Builder::new()
            .name("islet-pipe-cli".into())
            .stack_size(256 * 1024)
            .spawn(move || client_loop(s2, client_id, HANDLE(pipe_raw as *mut _)));
    }
}

fn client_loop(shared: Arc<Shared>, client_id: u64, pipe: HANDLE) {
    let Ok(read_ev) = (unsafe { CreateEventW(None, true, false, PCWSTR::null()) }) else {
        unsafe { let _ = CloseHandle(pipe); }
        return;
    };
    let Ok(write_ev) = (unsafe { CreateEventW(None, true, false, PCWSTR::null()) }) else {
        unsafe {
            let _ = CloseHandle(read_ev);
            let _ = CloseHandle(pipe);
        }
        return;
    };
    let writer = Arc::new(Mutex::new(ClientWriter { pipe: pipe.0 as isize, event: write_ev.0 as isize }));
    shared.writers.lock().unwrap().insert(client_id, writer.clone());

    let stop_h = HANDLE(shared.stop_event as *mut _);
    let mut pending = Vec::<u8>::new();
    let mut chunk = [0u8; 4096];

    while !shared.stop.load(Ordering::SeqCst) {
        unsafe { let _ = ResetEvent(read_ev); }
        let mut ov = OVERLAPPED { hEvent: read_ev, ..Default::default() };
        let mut read = 0u32;
        let ok = unsafe {
            match ReadFile(pipe, Some(&mut chunk), Some(&mut read), Some(&mut ov)) {
                Ok(()) => true,
                Err(e) => {
                    if WIN32_ERROR::from_error(&e) == Some(ERROR_IO_PENDING) {
                        let w = WaitForMultipleObjects(&[stop_h, read_ev], false, INFINITE);
                        if w == WAIT_OBJECT_0 {
                            let _ = CancelIoEx(pipe, Some(&ov));
                            false
                        } else {
                            GetOverlappedResult(pipe, &ov, &mut read, false).is_ok()
                        }
                    } else {
                        false
                    }
                }
            }
        };
        if !ok || read == 0 {
            break;
        }
        pending.extend_from_slice(&chunk[..read as usize]);
        while let Some(pos) = pending.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = pending.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&raw).trim().to_string();
            if line.is_empty() {
                continue;
            }
            if let Some(ev) = parse_v2_line(client_id, &line) {
                shared.push(ev);
            }
        }
    }

    shared.writers.lock().unwrap().remove(&client_id);
    shared.owners.lock().unwrap().retain(|_, v| *v != client_id);
    shared.push(Event::Disconnected { client_id });
    unsafe {
        let _ = DisconnectNamedPipe(pipe);
        let _ = CloseHandle(read_ev);
        let _ = CloseHandle(write_ev);
        let _ = CloseHandle(pipe);
    }
}

fn write_line(w: &ClientWriter, line: &str) -> bool {
    let mut buf = Vec::with_capacity(line.len() + 1);
    let _ = writeln!(&mut buf, "{line}");
    let pipe = HANDLE(w.pipe as *mut _);
    let ev = HANDLE(w.event as *mut _);
    unsafe {
        let _ = ResetEvent(ev);
        let mut ov = OVERLAPPED { hEvent: ev, ..Default::default() };
        let mut written = 0u32;
        match WriteFile(pipe, Some(&buf), Some(&mut written), Some(&mut ov)) {
            Ok(()) => true,
            Err(e) => {
                if WIN32_ERROR::from_error(&e) == Some(ERROR_IO_PENDING) {
                    GetOverlappedResult(pipe, &ov, &mut written, true).is_ok()
                } else {
                    false
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v2_hello_widget_and_handoff() {
        let h = parse_v2_line(1, r#"{"type":"hello","protocol":2,"app":"Skinsick"}"#).unwrap();
        assert!(matches!(h, Event::Hello { client_id: 1, protocol: 2, .. }));

        let w = parse_v2_line(
            2,
            r#"{"type":"widget","id":"timer","template":"timer","title":"Focus","value":"18:42","progress":0.62,"ttl_ms":5000,"actions":[{"id":"open","label":"Open","role":"primary","handoff":"collapse_and_focus"}]}"#,
        )
        .unwrap();
        match w {
            Event::Widget { spec, .. } => {
                assert_eq!(spec.id, "timer");
                assert_eq!(spec.ttl_ms, Some(5000));
                assert_eq!(spec.actions[0].handoff, Handoff::CollapseAndFocus);
            }
            _ => panic!("expected widget"),
        }
    }

    #[test]
    fn parses_v1_ping_and_state_json() {
        let c = parse_v2_line(3, r#"{"type":"ping"}"#).unwrap();
        assert!(matches!(c, Event::Command { client_id: 3, .. }));
        let st = IsletState {
            media_active: true,
            glass: true,
            bulk_mode: false,
            available_capsule_width: 112,
            reduce_motion: false,
        };
        assert!(st.to_json().contains(r#""available_capsule_width":112"#));
    }

    #[test]
    fn converts_v1_timer_scene_and_capsule_to_native_widget() {
        let raw_scene = r#"{"type":"scene","id":"skinsick-timer","title":"Focus Timer","nodes":[{"type":"arc","cx":50,"cy":50,"r":34,"sweep_deg":180},{"type":"text","text":"02:30","style":"mono_large"},{"type":"text","text":"05:00","style":"caption"},{"type":"button","id":"pause","label":"Pause"},{"type":"button","id":"open","label":"Open"}]}"#;
        let ev = parse_v2_line(9, raw_scene).unwrap();
        let scene = match ev {
            Event::Command { cmd: Command::Scene { scene, .. }, .. } => scene,
            _ => panic!("expected v1 scene"),
        };
        let w = widget_from_v1_scene(&scene, None, None);
        assert_eq!(w.id, "skinsick-timer");
        assert_eq!(w.title, "Focus Timer");
        assert_eq!(w.value, "02:30");
        assert_eq!(w.subtitle, "05:00");
        assert!((w.progress.unwrap() - 0.5).abs() < 0.01);
        assert_eq!(w.actions.len(), 2);
        assert_eq!(w.actions[0].id, "pause");
        assert_eq!(w.actions[0].handoff, Handoff::None);
        assert_eq!(w.actions[1].id, "open");
        assert!(w.actions[1].primary);
        assert_eq!(w.actions[1].handoff, Handoff::CollapseAndFocus);

        let raw_cap = r#"{"type":"capsule","id":"skinsick-timer","left":{"icon":"moon","text":"02:30"},"right":{"ring":0.5,"show_pct":false}}"#;
        let cap_ev = parse_v2_line(9, raw_cap).unwrap();
        let cap = match cap_ev {
            Event::Command { cmd: Command::Capsule { capsule: Some(c), .. }, .. } => c,
            _ => panic!("expected v1 capsule"),
        };
        let (txt, ring) = capsule_summary(&cap);
        assert_eq!(txt.as_deref(), Some("02:30"));
        assert!((ring.unwrap() - 0.5).abs() < 0.01);
    }
}
