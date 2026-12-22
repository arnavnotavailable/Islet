//! One inbound Quick Share connection, start to finish.
//!
//! The phone connects over TCP and the exchange goes:
//!   1. ConnectionRequest            (plain; carries the phone's name)
//!   2. UKEY2 ClientInit / ServerInit / ClientFinish
//!      (P-256 ECDH, commitment = SHA-512 of the ClientFinish message)
//!   3. ConnectionResponse both ways (plain), keys derived
//!   4. everything after is AES-256-CBC + HMAC-SHA256 "SecureMessage"s:
//!      PairedKeyEncryption/Result, Introduction (what is being sent),
//!      our Accept/Reject, then the payload chunks themselves.
//!
//! A reader thread turns the socket into `Cmd::Frame`s so this loop can also
//! wait on the user's decision without ever blocking the socket.

use super::crypto::{self, AesKey, EcKey};
use super::pb::{off, secure, share, ukey};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Frames bigger than this are refused outright (allocation guard). Real
/// chunks are a few hundred KiB at most.
const MAX_FRAME: usize = 5 * 1024 * 1024;
const MAX_BYTES_PAYLOAD: usize = 1024 * 1024;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const CONSENT_TIMEOUT: Duration = Duration::from_secs(60);
const PROGRESS_EVERY: Duration = Duration::from_millis(60);

pub enum Cmd {
    Frame(Vec<u8>),
    Closed,
    /// The user's answer to an offer.
    Decision(bool),
    /// The user cancelled a running transfer.
    Cancel,
}

#[derive(Clone, Debug)]
pub struct Offer {
    pub id: u64,
    pub from: String,
    /// The four digits both screens show so the user can spot a mix-up.
    pub pin: String,
    pub files: Vec<(String, i64)>,
    pub texts: Vec<(u64, String)>, // (kind, title)
}

#[derive(Clone, Debug)]
pub enum Event {
    Offer(Offer),
    Started { id: u64 },
    Progress { id: u64, done: i64, total: i64 },
    Finished { id: u64, files: Vec<PathBuf>, texts: Vec<(u64, String)> },
    Failed { id: u64, reason: String },
}

pub trait Host: Send + Sync {
    fn event(&self, ev: Event);
    fn auto_accept(&self) -> bool;
    fn dir(&self) -> PathBuf;
}

pub fn spawn_reader(mut s: TcpStream, tx: Sender<Cmd>) {
    std::thread::spawn(move || loop {
        let mut len = [0u8; 4];
        if s.read_exact(&mut len).is_err() {
            let _ = tx.send(Cmd::Closed);
            return;
        }
        let n = u32::from_be_bytes(len) as usize;
        if n > MAX_FRAME {
            let _ = tx.send(Cmd::Closed);
            return;
        }
        let mut buf = vec![0u8; n];
        if s.read_exact(&mut buf).is_err() || tx.send(Cmd::Frame(buf)).is_err() {
            let _ = tx.send(Cmd::Closed);
            return;
        }
    });
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum Phase {
    Request,
    ClientInit,
    ClientFinish,
    ConnResponse,
    Secure,
}

struct Keys {
    dec: AesKey,
    enc: AesKey,
    recv_mac: [u8; 32],
    send_mac: [u8; 32],
}

struct FileState {
    name: String,
    size: i64,
    path: PathBuf,
    file: Option<File>,
    written: i64,
    done: bool,
}

struct Conn<'h> {
    id: u64,
    stream: TcpStream,
    host: &'h dyn Host,
    phase: Phase,
    from: String,
    ec: Option<EcKey>,
    commitment: Vec<u8>,
    client_init: Vec<u8>,
    server_init: Vec<u8>,
    keys: Option<Keys>,
    pin: String,
    seq_in: i32,
    seq_out: i32,
    // transfer
    offered: bool,
    accepted: bool,
    files: HashMap<i64, FileState>,
    texts: HashMap<i64, (u64, Vec<u8>, bool)>, // payload id -> (kind, bytes, done)
    frames: HashMap<i64, Vec<u8>>,             // sharing-layer BYTES payloads
    total: i64,
    done_bytes: i64,
    last_progress: Instant,
    finished: bool,
}

type Res<T> = Result<T, String>;

/// Runs one connection to completion and reports the outcome to the host.
pub fn run(id: u64, stream: TcpStream, tx: Sender<Cmd>, rx: Receiver<Cmd>, host: &dyn Host) {
    let _ = stream.set_nodelay(true);
    match stream.try_clone() {
        Ok(r) => spawn_reader(r, tx),
        Err(_) => return,
    }
    let mut c = Conn {
        id,
        stream,
        host,
        phase: Phase::Request,
        from: String::new(),
        ec: None,
        commitment: Vec::new(),
        client_init: Vec::new(),
        server_init: Vec::new(),
        keys: None,
        pin: String::new(),
        seq_in: 0,
        seq_out: 0,
        offered: false,
        accepted: false,
        files: HashMap::new(),
        texts: HashMap::new(),
        frames: HashMap::new(),
        total: 0,
        done_bytes: 0,
        last_progress: Instant::now(),
        finished: false,
    };
    let result = c.drive(&rx);
    c.cleanup(result.is_err() || !c.finished);
    match result {
        Ok(()) if c.finished => {}
        Ok(()) => {
            if c.offered {
                host.event(Event::Failed { id, reason: "The sender disconnected".into() });
            }
        }
        Err(e) => {
            crate::log!("share #{id}: {e}");
            if c.offered || c.accepted {
                host.event(Event::Failed { id, reason: e });
            }
        }
    }
    let _ = c.stream.shutdown(Shutdown::Both);
}

impl<'h> Conn<'h> {
    fn drive(&mut self, rx: &Receiver<Cmd>) -> Res<()> {
        let started = Instant::now();
        let mut last_rx = Instant::now();
        let mut consent_since: Option<Instant> = None;
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Cmd::Frame(f)) => {
                    last_rx = Instant::now();
                    self.on_frame(f)?;
                    if self.finished {
                        return Ok(());
                    }
                    if self.offered && !self.accepted && consent_since.is_none() {
                        consent_since = Some(Instant::now());
                    }
                }
                Ok(Cmd::Closed) => return Ok(()),
                Ok(Cmd::Decision(yes)) => self.decide(yes)?,
                Ok(Cmd::Cancel) => {
                    let _ = self.send_secure(&off::disconnection());
                    return Err("Cancelled".into());
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            if self.phase != Phase::Secure && started.elapsed() > HANDSHAKE_TIMEOUT {
                return Err("handshake timed out".into());
            }
            if self.offered && !self.accepted {
                // Waiting on the user. Keep-alives from the phone keep arriving
                // and are answered above; only the consent clock matters here.
                if consent_since.is_some_and(|t| t.elapsed() > CONSENT_TIMEOUT) {
                    let _ = self.send_share(&share::response(5));
                    return Err("No answer in time".into());
                }
            } else if self.phase == Phase::Secure && last_rx.elapsed() > IDLE_TIMEOUT {
                return Err("The sender went quiet".into());
            }
        }
    }

    // ----- framing -----

    fn send_frame(&mut self, data: &[u8]) -> Res<()> {
        let mut out = Vec::with_capacity(data.len() + 4);
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(data);
        self.stream.write_all(&out).map_err(|e| format!("write: {e}"))
    }

    fn send_secure(&mut self, offline: &[u8]) -> Res<()> {
        let k = self.keys.as_ref().ok_or("no keys")?;
        self.seq_out += 1;
        let d2d = secure::d2d(offline, self.seq_out);
        let mut iv = [0u8; 16];
        crypto::random(&mut iv);
        let ct = k.enc.encrypt(&iv, &d2d)?;
        let hab = secure::header_and_body(&iv, &ct);
        let sig = crypto::hmac_sha256(&k.send_mac, &hab);
        let msg = secure::secure_message(&hab, &sig);
        self.send_frame(&msg)
    }

    /// A sharing-layer frame travels as a BYTES payload: the data, then an
    /// empty final chunk.
    fn send_share(&mut self, frame: &[u8]) -> Res<()> {
        let mut idb = [0u8; 8];
        crypto::random(&mut idb);
        let id = i64::from_le_bytes(idb);
        let n = frame.len() as i64;
        self.send_secure(&off::bytes_payload_chunk(id, n, 0, false, frame))?;
        self.send_secure(&off::bytes_payload_chunk(id, n, n, true, &[]))
    }

    // ----- inbound dispatch -----

    fn on_frame(&mut self, f: Vec<u8>) -> Res<()> {
        match self.phase {
            Phase::Request => {
                let fr = off::decode(&f).ok_or("bad frame")?;
                if fr.kind != off::CONNECTION_REQUEST {
                    return Err(format!("expected ConnectionRequest, got type {}", fr.kind));
                }
                let (name, _kind) = off::parse_connection_request(fr.body).ok_or("bad endpoint info")?;
                self.from = name;
                self.phase = Phase::ClientInit;
            }
            Phase::ClientInit => self.on_client_init(f)?,
            Phase::ClientFinish => self.on_client_finish(f)?,
            Phase::ConnResponse => {
                let fr = off::decode(&f).ok_or("bad frame")?;
                if fr.kind != off::CONNECTION_RESPONSE {
                    return Err(format!("expected ConnectionResponse, got type {}", fr.kind));
                }
                if off::connection_response_rejected(fr.body) {
                    return Err("The sender refused the connection".into());
                }
                self.send_frame(&off::connection_response_accept())?;
                // Both sides open with PairedKeyEncryption; ours is random
                // filler since we hold no contact certificates.
                let mut signed = [0u8; 72];
                let mut hash = [0u8; 6];
                crypto::random(&mut signed);
                crypto::random(&mut hash);
                self.phase = Phase::Secure;
                self.send_share(&share::paired_key_encryption(&signed, &hash))?;
            }
            Phase::Secure => self.on_secure(&f)?,
        }
        Ok(())
    }

    fn on_client_init(&mut self, f: Vec<u8>) -> Res<()> {
        let m = ukey::decode(&f);
        if m.kind != ukey::CLIENT_INIT {
            return Err("UKEY2: expected ClientInit".into());
        }
        let ci = ukey::parse_client_init(m.data);
        if ci.version != 1 || ci.random_len != 32 {
            return Err("UKEY2: bad version or random".into());
        }
        if ci.next_protocol != "AES_256_CBC-HMAC_SHA256" {
            return Err(format!("UKEY2: unsupported next protocol {}", ci.next_protocol));
        }
        self.commitment = ci.p256_commitment.ok_or("UKEY2: no P-256 commitment")?.to_vec();

        let ec = EcKey::generate()?;
        let (x, y) = ec.public()?;
        let mut random = [0u8; 32];
        crypto::random(&mut random);
        let init = ukey::server_init(&random, &ukey::encode_public_key(&x, &y));
        self.send_frame(&init)?;
        self.ec = Some(ec);
        self.client_init = f;
        self.server_init = init;
        self.phase = Phase::ClientFinish;
        Ok(())
    }

    fn on_client_finish(&mut self, f: Vec<u8>) -> Res<()> {
        let m = ukey::decode(&f);
        if m.kind != ukey::CLIENT_FINISH {
            return Err("UKEY2: expected ClientFinish".into());
        }
        // The commitment the phone made up front must match what it now sends.
        if !crypto::ct_eq(&crypto::sha512(&f), &self.commitment) {
            return Err("UKEY2: commitment mismatch".into());
        }
        let pk = ukey::parse_client_finished(m.data).ok_or("UKEY2: no public key")?;
        let (px, py) = ukey::decode_public_key(pk).ok_or("UKEY2: bad public key")?;
        let shared = self.ec.as_ref().ok_or("no key")?.agree(&px, &py)?;
        self.derive(&shared)?;
        self.phase = Phase::ConnResponse;
        Ok(())
    }

    fn derive(&mut self, shared: &[u8; 32]) -> Res<()> {
        let dhs = crypto::sha256(shared);
        let mut info = self.client_init.clone();
        info.extend_from_slice(&self.server_init);
        let auth = crypto::hkdf(b"UKEY2 v1 auth", &dhs, &info, 32);
        let next = crypto::hkdf(b"UKEY2 v1 next", &dhs, &info, 32);
        let d2d_client = crypto::hkdf(&D2D_SALT, &next, b"client", 32);
        let d2d_server = crypto::hkdf(&D2D_SALT, &next, b"server", 32);
        let enc_client = crypto::hkdf(&KEY_SALT, &d2d_client, b"ENC:2", 32);
        let mac_client = crypto::hkdf(&KEY_SALT, &d2d_client, b"SIG:1", 32);
        let enc_server = crypto::hkdf(&KEY_SALT, &d2d_server, b"ENC:2", 32);
        let mac_server = crypto::hkdf(&KEY_SALT, &d2d_server, b"SIG:1", 32);
        self.keys = Some(Keys {
            dec: AesKey::new(&enc_client)?,
            enc: AesKey::new(&enc_server)?,
            recv_mac: mac_client.try_into().unwrap(),
            send_mac: mac_server.try_into().unwrap(),
        });
        self.pin = pin_from(&auth);
        Ok(())
    }

    fn on_secure(&mut self, f: &[u8]) -> Res<()> {
        let k = self.keys.as_ref().ok_or("no keys")?;
        let p = secure::parse(f).ok_or("bad SecureMessage")?;
        if !crypto::ct_eq(&crypto::hmac_sha256(&k.recv_mac, p.header_and_body), p.signature) {
            return Err("bad signature".into());
        }
        let plain = k.dec.decrypt(p.iv, p.body)?;
        let (inner, seq) = secure::parse_d2d(&plain).ok_or("bad D2D message")?;
        self.seq_in += 1;
        if seq != self.seq_in {
            return Err(format!("sequence {seq}, expected {}", self.seq_in));
        }
        let fr = off::decode(inner).ok_or("bad inner frame")?;
        match fr.kind {
            off::PAYLOAD_TRANSFER => self.on_payload(fr.body),
            off::KEEP_ALIVE => {
                if !off::keep_alive_is_ack(fr.body) {
                    self.send_secure(&off::keep_alive(true))?;
                }
                Ok(())
            }
            off::DISCONNECTION => {
                if !self.finished {
                    return Err("The sender disconnected".into());
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn on_payload(&mut self, body: &[u8]) -> Res<()> {
        let t = off::parse_payload_transfer(body).ok_or("bad payload frame")?;
        let Some(chunk) = t.chunk else { return Ok(()) };
        let id = t.header.id;
        let last = chunk.flags & 1 == 1;

        if t.header.kind == 2 {
            // FILE
            let fs = self.files.get_mut(&id).ok_or("unexpected file payload")?;
            if !self.accepted {
                return Err("file data before accept".into());
            }
            if chunk.offset != fs.written {
                return Err(format!("file offset {}, expected {}", chunk.offset, fs.written));
            }
            if fs.written + chunk.body.len() as i64 > fs.size {
                return Err("file longer than announced".into());
            }
            if !chunk.body.is_empty() {
                fs.file.as_mut().ok_or("file not open")?.write_all(chunk.body).map_err(|e| format!("disk write: {e}"))?;
                fs.written += chunk.body.len() as i64;
                self.done_bytes += chunk.body.len() as i64;
            }
            if last {
                if fs.written != fs.size {
                    return Err("file shorter than announced".into());
                }
                fs.done = true;
                fs.file = None; // close
                mark_downloaded(&fs.path);
            }
            self.progress(last);
        } else if t.header.kind == 1 {
            // BYTES: either the text we were told about, or a sharing frame.
            if let Some((_, buf, done)) = self.texts.get_mut(&id) {
                if buf.len() + chunk.body.len() > MAX_BYTES_PAYLOAD {
                    return Err("text too large".into());
                }
                buf.extend_from_slice(chunk.body);
                if last {
                    *done = true;
                }
            } else {
                let buf = self.frames.entry(id).or_default();
                if buf.len() + chunk.body.len() > MAX_BYTES_PAYLOAD {
                    return Err("frame too large".into());
                }
                buf.extend_from_slice(chunk.body);
                if last {
                    let frame = self.frames.remove(&id).unwrap_or_default();
                    self.on_share_frame(&frame)?;
                }
            }
        }
        self.check_finished()
    }

    fn on_share_frame(&mut self, buf: &[u8]) -> Res<()> {
        let fr = share::decode(buf).ok_or("bad sharing frame")?;
        match fr.kind {
            share::PAIRED_KEY_ENCRYPTION => self.send_share(&share::paired_key_result_unable()),
            share::INTRODUCTION if !self.offered => {
                let intro = share::parse_introduction(fr.v1).ok_or("bad Introduction")?;
                self.on_introduction(intro)
            }
            share::CANCEL => Err("The sender cancelled".into()),
            _ => Ok(()),
        }
    }

    fn on_introduction(&mut self, intro: share::Introduction) -> Res<()> {
        if intro.files.is_empty() && intro.texts.is_empty() {
            // Wi-Fi credentials, apps and the like.
            return self.send_share(&share::response(share::UNSUPPORTED_ATTACHMENT));
        }
        let dir = self.host.dir();
        let mut taken: Vec<PathBuf> = Vec::new();
        for f in &intro.files {
            if f.size < 0 {
                return Err("negative file size".into());
            }
            let path = unique_path(&dir, &sanitize(&f.name), &taken);
            taken.push(path.clone());
            self.total += f.size;
            self.files.insert(f.payload_id, FileState { name: f.name.clone(), size: f.size, path, file: None, written: 0, done: false });
        }
        for t in &intro.texts {
            self.texts.insert(t.payload_id, (t.kind, Vec::new(), false));
        }
        if let Some(free) = free_space(&dir) {
            if self.total as u64 > free {
                self.files.clear();
                self.texts.clear();
                return self.send_share(&share::response(share::NOT_ENOUGH_SPACE));
            }
        }
        self.offered = true;
        let offer = Offer {
            id: self.id,
            from: self.from.clone(),
            pin: self.pin.clone(),
            files: intro.files.iter().map(|f| (f.name.clone(), f.size)).collect(),
            texts: intro.texts.iter().map(|t| (t.kind, t.title.clone())).collect(),
        };
        self.host.event(Event::Offer(offer));
        if self.host.auto_accept() {
            self.decide(true)?;
        }
        Ok(())
    }

    fn decide(&mut self, yes: bool) -> Res<()> {
        if !self.offered || self.accepted {
            return Ok(());
        }
        if !yes {
            self.send_share(&share::response(share::REJECT))?;
            self.offered = false; // nothing to report as a failure
            return Err("Declined".into());
        }
        for fs in self.files.values_mut() {
            fs.file = Some(File::create(&fs.path).map_err(|e| format!("cannot create {}: {e}", fs.name))?);
        }
        self.accepted = true;
        self.send_share(&share::response(share::ACCEPT))?;
        self.host.event(Event::Started { id: self.id });
        self.last_progress = Instant::now() - PROGRESS_EVERY;
        self.check_finished()
    }

    fn progress(&mut self, force: bool) {
        if force || self.last_progress.elapsed() >= PROGRESS_EVERY {
            self.last_progress = Instant::now();
            self.host.event(Event::Progress { id: self.id, done: self.done_bytes, total: self.total });
        }
    }

    fn check_finished(&mut self) -> Res<()> {
        if !self.accepted || self.finished {
            return Ok(());
        }
        if self.files.values().all(|f| f.done) && self.texts.values().all(|t| t.2) {
            self.finished = true;
            let mut files: Vec<_> = self.files.values().map(|f| f.path.clone()).collect();
            files.sort();
            let texts = self.texts.values().map(|(k, b, _)| (*k, String::from_utf8_lossy(b).trim_end_matches(['\u{10}', '\0']).to_string())).collect();
            let _ = self.send_secure(&off::disconnection());
            self.host.event(Event::Finished { id: self.id, files, texts });
        }
        Ok(())
    }

    /// Removes half-written files after a failure.
    fn cleanup(&mut self, failed: bool) {
        if !failed {
            return;
        }
        for fs in self.files.values_mut() {
            if !fs.done {
                fs.file = None;
                if fs.written > 0 || fs.path.exists() && self.accepted {
                    let _ = std::fs::remove_file(&fs.path);
                }
            }
        }
    }
}

// Salts from the UKEY2/D2D key schedule: SHA-256("D2D") and
// SHA-256("SecureMessage"). Checked against the hash in tests.
pub(super) const D2D_SALT: [u8; 32] = [
    0x82, 0xAA, 0x55, 0xA0, 0xD3, 0x97, 0xF8, 0x83, 0x46, 0xCA, 0x1C, 0xEE, 0x8D, 0x39, 0x09, 0xB9, 0x5F, 0x13, 0xFA, 0x7D, 0xEB, 0x1D, 0x4A, 0xB3, 0x83, 0x76, 0xB8, 0x25, 0x6D, 0xA8, 0x55, 0x10,
];
pub(super) const KEY_SALT: [u8; 32] = [
    0xBF, 0x9D, 0x2A, 0x53, 0xC6, 0x36, 0x16, 0xD7, 0x5D, 0xB0, 0xA7, 0x16, 0x5B, 0x91, 0xC1, 0xEF, 0x73, 0xE5, 0x37, 0xF2, 0x42, 0x74, 0x05, 0xFA, 0x23, 0x61, 0x0A, 0x4B, 0xE6, 0x57, 0x64, 0x2E,
];

/// The four-digit code derived from the UKEY2 auth string, as Android shows it.
pub fn pin_from(auth: &[u8]) -> String {
    let mut hash: i32 = 0;
    let mut mult: i32 = 1;
    for &b in auth {
        hash = (hash + (b as i8 as i32) * mult) % 9973;
        mult = (mult * 31) % 9973;
    }
    format!("{:04}", hash.abs())
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

/// A file name that is safe to create in the download folder.
pub fn sanitize(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut s: String = base.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    s = s.trim_end_matches(['.', ' ']).trim_start().to_string();
    if s.chars().count() > 150 {
        // Keep the extension when cutting.
        let ext: String = Path::new(&s).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        let ext = if ext.chars().count() <= 12 { ext } else { String::new() };
        let stem: String = s.chars().take(150 - ext.chars().count()).collect();
        s = format!("{stem}{ext}");
    }
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    if s.is_empty() {
        s = "file".into();
    } else if reserved {
        s = format!("_{s}");
    }
    s
}

/// `name`, or `name (1).ext`, `name (2).ext`... that does not exist yet and
/// is not already claimed by another file in the same transfer.
pub fn unique_path(dir: &Path, name: &str, taken: &[PathBuf]) -> PathBuf {
    let free = |p: &PathBuf| !p.exists() && !taken.contains(p);
    let first = dir.join(name);
    if free(&first) {
        return first;
    }
    let p = Path::new(name);
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (1..)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(free)
        .unwrap()
}

/// Mark-of-the-Web, so SmartScreen treats the file like any other download.
fn mark_downloaded(path: &Path) {
    let mut ads = path.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    let _ = std::fs::write(ads, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

fn free_space(dir: &Path) -> Option<u64> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let w = crate::sys::wide(&dir.to_string_lossy());
    let mut avail = 0u64;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut avail), None, None).ok()? };
    Some(avail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_schedule_salts_are_the_documented_hashes() {
        assert_eq!(crypto::sha256(b"D2D"), D2D_SALT);
        assert_eq!(crypto::sha256(b"SecureMessage"), KEY_SALT);
    }

    #[test]
    fn pin_is_four_digits() {
        assert_eq!(pin_from(&[0u8; 32]), "0000");
        assert_eq!(pin_from(&[1u8; 32]).len(), 4);
    }

    #[test]
    fn sanitize_strips_paths_and_bad_chars() {
        assert_eq!(sanitize(r"..\..\evil.txt"), "evil.txt");
        assert_eq!(sanitize("a/b/c.png"), "c.png");
        assert_eq!(sanitize("we?ird:na*me.jpg"), "we_ird_na_me.jpg");
        assert_eq!(sanitize("trailing. . "), "trailing");
        assert_eq!(sanitize(""), "file");
        assert_eq!(sanitize(".."), "file");
    }

    #[test]
    fn sanitize_dodges_device_names() {
        assert_eq!(sanitize("CON"), "_CON");
        assert_eq!(sanitize("nul.txt"), "_nul.txt");
        assert_eq!(sanitize("com1.log"), "_com1.log");
        assert_eq!(sanitize("console.txt"), "console.txt");
    }

    #[test]
    fn sanitize_caps_length_but_keeps_extension() {
        let long = format!("{}.jpeg", "a".repeat(400));
        let s = sanitize(&long);
        assert!(s.chars().count() <= 150);
        assert!(s.ends_with(".jpeg"));
    }

    #[test]
    fn unique_path_numbers_collisions() {
        let dir = std::env::temp_dir().join(format!("islet-uniq-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        let p1 = unique_path(&dir, "a.txt", &[]);
        assert_eq!(p1.file_name().unwrap(), "a (1).txt");
        let p2 = unique_path(&dir, "a.txt", std::slice::from_ref(&p1));
        assert_eq!(p2.file_name().unwrap(), "a (2).txt");
        assert_eq!(unique_path(&dir, "b.txt", &[]).file_name().unwrap(), "b.txt");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
