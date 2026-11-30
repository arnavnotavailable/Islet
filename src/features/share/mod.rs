//! Quick Share: receive files and text from Android (and Samsung) phones.
//!
//! `Share::start` listens on a TCP port and advertises it over mDNS so the
//! phone's share sheet lists this PC. Each connection runs on its own thread
//! (`session`), reports to the app as `Event`s through a window message, and
//! waits for the user's answer before any file is written.
//!
//! Everything here is Win32 + std; the protocol lives in `session`/`pb`,
//! the crypto in `crypto` (Windows CNG).

pub mod crypto;
pub mod mdns;
pub mod pb;
pub mod session;

pub use session::{Event, Offer};

use session::{Cmd, Host};
use std::collections::{HashMap, VecDeque};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_APP_SHARE: u32 = WM_APP + 60;

/// Sessions at once. Each is cheap, but strangers on the network shouldn't
/// be able to hold unlimited sockets open.
const MAX_SESSIONS: usize = 4;

struct Inner {
    hwnd: isize,
    queue: Mutex<VecDeque<Event>>,
    sessions: Mutex<HashMap<u64, Sender<Cmd>>>,
    next_id: AtomicU64,
    auto_accept: AtomicBool,
    dir: Mutex<PathBuf>,
    stop: AtomicBool,
}

impl Host for Inner {
    fn event(&self, ev: Event) {
        self.queue.lock().unwrap().push_back(ev);
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_APP_SHARE, WPARAM(0), LPARAM(0));
        }
    }

    fn auto_accept(&self) -> bool {
        self.auto_accept.load(Ordering::Relaxed)
    }

    fn dir(&self) -> PathBuf {
        self.dir.lock().unwrap().clone()
    }
}

pub struct Share {
    inner: Arc<Inner>,
    pub port: u16,
    _advert: mdns::Advert,
}

impl Share {
    /// Starts listening. `hwnd` receives `WM_APP_SHARE` whenever events are
    /// waiting in `take_events`.
    pub fn start(hwnd: HWND, dir: PathBuf, auto_accept: bool) -> std::io::Result<Share> {
        let listener = TcpListener::bind(("0.0.0.0", 0))?;
        let port = listener.local_addr()?.port();
        let inner = Arc::new(Inner {
            hwnd: hwnd.0 as isize,
            queue: Mutex::new(VecDeque::new()),
            sessions: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            auto_accept: AtomicBool::new(auto_accept),
            dir: Mutex::new(dir),
            stop: AtomicBool::new(false),
        });
        let acc = inner.clone();
        std::thread::Builder::new().name("share-accept".into()).spawn(move || accept_loop(listener, acc))?;
        let name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into());
        Ok(Share { inner, port, _advert: mdns::advertise(port, name) })
    }

    pub fn take_events(&self) -> Vec<Event> {
        self.inner.queue.lock().unwrap().drain(..).collect()
    }

    pub fn respond(&self, id: u64, accept: bool) {
        if let Some(tx) = self.inner.sessions.lock().unwrap().get(&id) {
            let _ = tx.send(Cmd::Decision(accept));
        }
    }

    pub fn cancel(&self, id: u64) {
        if let Some(tx) = self.inner.sessions.lock().unwrap().get(&id) {
            let _ = tx.send(Cmd::Cancel);
        }
    }

    pub fn set_options(&self, dir: PathBuf, auto_accept: bool) {
        *self.inner.dir.lock().unwrap() = dir;
        self.inner.auto_accept.store(auto_accept, Ordering::Relaxed);
    }
}

impl Drop for Share {
    /// Stops listening and hangs up on everything in flight (partial files are
    /// cleaned up by the sessions as they end).
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::Relaxed);
        for tx in self.inner.sessions.lock().unwrap().values() {
            let _ = tx.send(Cmd::Closed);
        }
        // Wake the blocked accept() so the thread sees the flag and exits.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn accept_loop(listener: TcpListener, inner: Arc<Inner>) {
    for conn in listener.incoming() {
        if inner.stop.load(Ordering::Relaxed) {
            return;
        }
        let Ok(stream) = conn else { continue };
        spawn_session(stream, &inner);
    }
}

fn spawn_session(stream: TcpStream, inner: &Arc<Inner>) {
    if inner.sessions.lock().unwrap().len() >= MAX_SESSIONS {
        return; // dropped: the phone sees a closed connection
    }
    let id = inner.next_id.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = channel();
    inner.sessions.lock().unwrap().insert(id, tx.clone());
    let inner = inner.clone();
    let spawned = std::thread::Builder::new().name(format!("share-{id}")).spawn({
        let inner = inner.clone();
        move || {
            session::run(id, stream, tx, rx, &*inner);
            inner.sessions.lock().unwrap().remove(&id);
        }
    });
    if spawned.is_err() {
        inner.sessions.lock().unwrap().remove(&id);
    }
}

#[cfg(test)]
mod tests;
