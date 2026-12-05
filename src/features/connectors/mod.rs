//! Local Named Pipe (`\\.\pipe\islet-v1`) server and connector manager.
//!
//! Any app or script in any language (Python, PowerShell, Node.js, Rust, Go...)
//! can connect and stream newline-delimited JSON (NDJSON) commands to draw
//! custom Direct2D scenes, play declarative animations, update the resting
//! capsule, or post alert pills. Button clicks stream back over the same pipe.

pub mod json;
pub mod scene;

use json::quote;
use scene::{parse_command, parse_scene_json, Command, Scene};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, INFINITE};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_APP_CONNECTOR: u32 = WM_APP + 90;
pub const PIPE_NAME: &str = r"\\.\pipe\islet-v1";
const MAX_CLIENTS: usize = 16;
const BUF_SIZE: u32 = 64 * 1024;

#[derive(Clone, Debug)]
pub enum Event {
    Command { client_id: u64, cmd: Command },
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
    pub fn start(hwnd: HWND) -> Option<Self> {
        Self::start_on(hwnd.0 as isize, PIPE_NAME.to_string())
    }

    pub(crate) fn start_on(hwnd: isize, pipe_name: String) -> Option<Self> {
        let stop_event = unsafe { CreateEventW(None, true, false, PCWSTR::null()).ok()? };
        let shared = Arc::new(Shared {
            hwnd,
            queue: Mutex::new(VecDeque::new()),
            writers: Mutex::new(HashMap::new()),
            owners: Mutex::new(HashMap::new()),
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

    /// Sends a button click event back to the connector that owns `connector_id`.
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

fn accept_loop(shared: Arc<Shared>, pipe_name: &str) {
    let wname = crate::sys::wide(pipe_name);
    let conn_event = match unsafe { CreateEventW(None, true, false, PCWSTR::null()) } {
        Ok(e) => e,
        Err(_) => return,
    };
    let stop_h = HANDLE(shared.stop_event as *mut _);

    while !shared.stop.load(Ordering::Relaxed) {
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(wname.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                BUF_SIZE,
                BUF_SIZE,
                0,
                None,
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            std::thread::sleep(std::time::Duration::from_millis(200));
            continue;
        }

        unsafe {
            let _ = ResetEvent(conn_event);
        }
        let mut ov = OVERLAPPED { hEvent: conn_event, ..Default::default() };
        let res = unsafe { ConnectNamedPipe(pipe, Some(&mut ov)) };
        let connected = match res {
            Ok(()) => true,
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.into() => true,
            Err(e) if e.code() == ERROR_IO_PENDING.into() => {
                let handles = [conn_event, stop_h];
                let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                if wait == WAIT_OBJECT_0 {
                    let mut dummy = 0u32;
                    unsafe { GetOverlappedResult(pipe, &ov, &mut dummy, false).is_ok() }
                } else {
                    unsafe {
                        let _ = CancelIoEx(pipe, Some(&ov));
                        let _ = CloseHandle(pipe);
                    }
                    break;
                }
            }
            Err(_) => {
                unsafe {
                    let _ = CloseHandle(pipe);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
                continue;
            }
        };

        if !connected || shared.stop.load(Ordering::Relaxed) {
            unsafe {
                let _ = CloseHandle(pipe);
            }
            break;
        }

        if shared.writers.lock().unwrap().len() >= MAX_CLIENTS {
            unsafe {
                let _ = DisconnectNamedPipe(pipe);
                let _ = CloseHandle(pipe);
            }
            continue;
        }

        let client_id = shared.next_id.fetch_add(1, Ordering::Relaxed);
        let s2 = shared.clone();
        let p_raw = pipe.0 as isize;
        let _ = std::thread::Builder::new()
            .name(format!("islet-pipe-{client_id}"))
            .stack_size(256 * 1024)
            .spawn(move || client_loop(s2, client_id, HANDLE(p_raw as *mut _)));
    }

    unsafe {
        let _ = CloseHandle(conn_event);
    }
}

fn client_loop(shared: Arc<Shared>, client_id: u64, pipe: HANDLE) {
    let read_event = match unsafe { CreateEventW(None, true, false, PCWSTR::null()) } {
        Ok(e) => e,
        Err(_) => {
            unsafe {
                let _ = CloseHandle(pipe);
            }
            return;
        }
    };
    let write_event = match unsafe { CreateEventW(None, true, false, PCWSTR::null()) } {
        Ok(e) => e,
        Err(_) => {
            unsafe {
                let _ = CloseHandle(read_event);
                let _ = CloseHandle(pipe);
            }
            return;
        }
    };

    let writer = Arc::new(Mutex::new(ClientWriter { pipe: pipe.0 as isize, event: write_event.0 as isize }));
    shared.writers.lock().unwrap().insert(client_id, writer.clone());

    let stop_h = HANDLE(shared.stop_event as *mut _);
    let mut buf = [0u8; 8192];
    let mut acc = Vec::<u8>::new();

    while !shared.stop.load(Ordering::Relaxed) {
        unsafe {
            let _ = ResetEvent(read_event);
        }
        let mut ov = OVERLAPPED { hEvent: read_event, ..Default::default() };
        let mut read = 0u32;
        let r = unsafe { ReadFile(pipe, Some(&mut buf), Some(&mut read), Some(&mut ov)) };
        let ok = match r {
            Ok(()) => true,
            Err(e) if e.code() == ERROR_IO_PENDING.into() => {
                let handles = [read_event, stop_h];
                let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                if wait == WAIT_OBJECT_0 {
                    unsafe { GetOverlappedResult(pipe, &ov, &mut read, false).is_ok() }
                } else {
                    unsafe {
                        let _ = CancelIoEx(pipe, Some(&ov));
                    }
                    false
                }
            }
            Err(_) => false,
        };
        if !ok || read == 0 {
            break;
        }

        acc.extend_from_slice(&buf[..read as usize]);
        if acc.len() > json::MAX_JSON_BYTES {
            acc.clear();
            continue;
        }

        while let Some(pos) = acc.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = acc.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line_bytes);
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match parse_command(trimmed) {
                Ok(Command::Ping) => {
                    let pong = format!(r#"{{"type":"pong","version":1,"pipe":{}}}"#, quote(PIPE_NAME));
                    let guard = writer.lock().unwrap();
                    let _ = write_line(&guard, &pong);
                }
                Ok(cmd) => shared.push(Event::Command { client_id, cmd }),
                Err(_e) => {
                    let err = format!(r#"{{"type":"error","message":{}}}"#, quote(&_e));
                    let guard = writer.lock().unwrap();
                    let _ = write_line(&guard, &err);
                    crate::log!("connector parse error: {_e}");
                }
            }
        }
    }

    shared.writers.lock().unwrap().remove(&client_id);
    shared.owners.lock().unwrap().retain(|_, v| *v != client_id);
    shared.push(Event::Disconnected { client_id });

    unsafe {
        let _ = DisconnectNamedPipe(pipe);
        let _ = CloseHandle(read_event);
        let _ = CloseHandle(write_event);
        let _ = CloseHandle(pipe);
    }
}

fn write_line(w: &ClientWriter, line: &str) -> bool {
    let mut data = Vec::with_capacity(line.len() + 1);
    data.extend_from_slice(line.as_bytes());
    data.push(b'\n');

    let pipe = HANDLE(w.pipe as *mut _);
    let ev = HANDLE(w.event as *mut _);
    unsafe {
        let _ = ResetEvent(ev);
    }
    let mut ov = OVERLAPPED { hEvent: ev, ..Default::default() };
    let mut written = 0u32;
    let r = unsafe { WriteFile(pipe, Some(&data), Some(&mut written), Some(&mut ov)) };
    match r {
        Ok(()) => true,
        Err(e) if e.code() == ERROR_IO_PENDING.into() => unsafe { GetOverlappedResult(pipe, &ov, &mut written, true).is_ok() },
        Err(_) => false,
    }
}

pub fn connectors_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Islet").join("connectors"))
}

pub fn load_default_scene() -> Scene {
    load_default_scene_with_flag().0
}

pub fn load_default_scene_with_flag() -> (Scene, bool) {
    if let Some(dir) = connectors_dir() {
        let path = dir.join("default.json");
        if let Ok(raw) = std::fs::read_to_string(&path) {
            match parse_scene_json(&raw) {
                Ok(s) => return (s, true),
                Err(_e) => crate::log!("invalid {}: {_e}", path.display()),
            }
        }
    }
    (scene::builtin_default_scene(), false)
}

/// Sends one JSON/NDJSON payload to the running Islet instance over the pipe.
pub fn send_to_pipe(payload: &str) -> std::io::Result<()> {
    send_to_named_pipe(PIPE_NAME, payload)
}

pub(crate) fn send_to_named_pipe(pipe_name: &str, payload: &str) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new().read(true).write(true).open(pipe_name)?;
    f.write_all(payload.trim_end_matches(['\r', '\n']).as_bytes())?;
    f.write_all(b"\n")?;
    f.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    #[test]
    fn named_pipe_roundtrip() {
        static N: AtomicU64 = AtomicU64::new(0);
        let pipe = format!(r"\\.\pipe\islet-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
        let srv = Connectors::start_on(0, pipe.clone()).expect("start pipe server");

        let mut client = None;
        for _ in 0..40 {
            if let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(&pipe) {
                client = Some(f);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mut writer = client.expect("connect to test pipe");
        let mut reader = BufReader::new(writer.try_clone().unwrap());

        writeln!(writer, r#"{{"type":"ping"}}"#).unwrap();
        writer.flush().unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains(r#""type":"pong""#), "got {line}");

        writeln!(
            writer,
            r#"{{"type":"scene","id":"py","title":"Py","width":500,"nodes":[{{"type":"button","id":"ok","x":10,"y":10,"w":80,"h":30,"label":"OK"}}]}}"#
        )
        .unwrap();
        writer.flush().unwrap();

        let mut cmd_ev = None;
        for _ in 0..40 {
            let evs = srv.take_events();
            if let Some(ev) = evs.into_iter().find(|e| matches!(e, Event::Command { .. })) {
                cmd_ev = Some(ev);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let Some(Event::Command { client_id, cmd: Command::Scene { scene, .. } }) = cmd_ev else {
            panic!("missing scene event");
        };
        assert_eq!(scene.id, "py");
        assert_eq!(scene.width, 500.0);

        srv.set_owner("py", client_id);
        assert!(srv.send_action("py", "ok"));
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains(r#""action":"ok""#), "got {line}");
    }
}
