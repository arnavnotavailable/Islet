//! End-to-end tests: a simulated phone talks to a real `session::run` over
//! loopback TCP. The phone side is written independently of the receiver
//! (it derives keys the mirrored way), so these catch framing, sequencing,
//! padding and state-machine mistakes. They can't prove the exchange matches
//! what Android does byte for byte; the key schedule constants are checked
//! against their documented definitions in `session::tests`.

use super::crypto::{self, AesKey, EcKey};
use super::pb::{off, secure, share, ukey, W};
use super::session::{self, Cmd, Event, Host};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct TestHost {
    events: Mutex<Vec<Event>>,
    cv: Condvar,
    auto: bool,
    dir: PathBuf,
}

impl TestHost {
    fn new(auto: bool) -> Arc<Self> {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("islet-share-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        Arc::new(TestHost { events: Mutex::new(Vec::new()), cv: Condvar::new(), auto, dir })
    }

    /// Waits until an event matching `f` has been seen.
    fn wait<T>(&self, f: impl Fn(&Event) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(20);
        let mut g = self.events.lock().unwrap();
        loop {
            if let Some(v) = g.iter().find_map(&f) {
                return v;
            }
            let left = end.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out; events so far: {:?}", *g);
            g = self.cv.wait_timeout(g, left).unwrap().0;
        }
    }

    fn has(&self, f: impl Fn(&Event) -> bool) -> bool {
        self.events.lock().unwrap().iter().any(f)
    }
}

impl Host for TestHost {
    fn event(&self, ev: Event) {
        self.events.lock().unwrap().push(ev);
        self.cv.notify_all();
    }
    fn auto_accept(&self) -> bool {
        self.auto
    }
    fn dir(&self) -> PathBuf {
        self.dir.clone()
    }
}

impl Drop for TestHost {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Starts a receiver session on a loopback socket; returns the phone's end.
fn connect(host: &Arc<TestHost>) -> (TcpStream, Sender<Cmd>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let phone = TcpStream::connect(l.local_addr().unwrap()).unwrap();
    let (server_side, _) = l.accept().unwrap();
    let (tx, rx) = channel();
    let tx2 = tx.clone();
    let h = host.clone();
    std::thread::spawn(move || session::run(1, server_side, tx2, rx, &*h));
    phone.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    (phone, tx)
}

fn send_frame(s: &mut TcpStream, data: &[u8]) {
    let mut o = (data.len() as u32).to_be_bytes().to_vec();
    o.extend_from_slice(data);
    s.write_all(&o).unwrap();
}

fn read_frame(s: &mut TcpStream) -> Option<Vec<u8>> {
    let mut l = [0u8; 4];
    s.read_exact(&mut l).ok()?;
    let mut b = vec![0u8; u32::from_be_bytes(l) as usize];
    s.read_exact(&mut b).ok()?;
    Some(b)
}

struct Phone {
    s: TcpStream,
    enc: AesKey,
    dec: AesKey,
    send_mac: Vec<u8>,
    recv_mac: Vec<u8>,
    seq_out: i32,
    seq_in: i32,
    auth: Vec<u8>,
}

fn connection_request() -> Vec<u8> {
    let mut info = vec![1 << 1]; // phone
    info.extend_from_slice(&[7u8; 16]);
    info.push(10);
    info.extend_from_slice(b"Test Pixel");
    let mut cr = W::new();
    cr.bytes(1, b"ABCD").bytes(6, &info);
    let mut v1 = W::new();
    v1.uint(1, off::CONNECTION_REQUEST).msg(2, &cr);
    let mut f = W::new();
    f.uint(1, 1).msg(2, &v1);
    f.done()
}

impl Phone {
    /// Full handshake up to and including the encrypted PairedKey exchange.
    fn handshake(mut s: TcpStream, tamper_commitment: bool) -> Option<Phone> {
        send_frame(&mut s, &connection_request());

        let ec = EcKey::generate().unwrap();
        let (x, y) = ec.public().unwrap();
        let mut fin = W::new();
        fin.bytes(1, &ukey::encode_public_key(&x, &y));
        let client_finish = ukey::message(ukey::CLIENT_FINISH, &fin.0);
        let mut commitment = crypto::sha512(&client_finish).to_vec();
        if tamper_commitment {
            commitment[0] ^= 1;
        }

        let mut cc = W::new();
        cc.uint(1, ukey::P256_SHA512).bytes(2, &commitment);
        let mut ci = W::new();
        ci.uint(1, 1).bytes(2, &crypto::random_vec(32)).msg(3, &cc).bytes(4, b"AES_256_CBC-HMAC_SHA256");
        let client_init = ukey::message(ukey::CLIENT_INIT, &ci.0);
        send_frame(&mut s, &client_init);

        let server_init = read_frame(&mut s)?;
        let m = ukey::decode(&server_init);
        assert_eq!(m.kind, ukey::SERVER_INIT);
        let pk = super::pb::fields(m.data).find(|(f, _)| *f == 4).unwrap().1.bytes();
        let (sx, sy) = ukey::decode_public_key(pk).unwrap();

        send_frame(&mut s, &client_finish);
        let shared = ec.agree(&sx, &sy).unwrap();

        let dhs = crypto::sha256(&shared);
        let mut info = client_init.clone();
        info.extend_from_slice(&server_init);
        let auth = crypto::hkdf(b"UKEY2 v1 auth", &dhs, &info, 32);
        let next = crypto::hkdf(b"UKEY2 v1 next", &dhs, &info, 32);
        let d2d_salt = crypto::sha256(b"D2D");
        let key_salt = crypto::sha256(b"SecureMessage");
        let c = crypto::hkdf(&d2d_salt, &next, b"client", 32);
        let sv = crypto::hkdf(&d2d_salt, &next, b"server", 32);
        let mut p = Phone {
            s,
            enc: AesKey::new(&crypto::hkdf(&key_salt, &c, b"ENC:2", 32)).unwrap(),
            send_mac: crypto::hkdf(&key_salt, &c, b"SIG:1", 32),
            dec: AesKey::new(&crypto::hkdf(&key_salt, &sv, b"ENC:2", 32)).unwrap(),
            recv_mac: crypto::hkdf(&key_salt, &sv, b"SIG:1", 32),
            seq_out: 0,
            seq_in: 0,
            auth,
        };

        // Plain ConnectionResponse both ways.
        send_frame(&mut p.s, &off::connection_response_accept());
        let resp = read_frame(&mut p.s)?;
        assert_eq!(off::decode(&resp).unwrap().kind, off::CONNECTION_RESPONSE);

        // The receiver opens with its PairedKeyEncryption.
        let f = p.recv_share()?;
        assert_eq!(share::decode(&f).unwrap().kind, share::PAIRED_KEY_ENCRYPTION);
        p.send_share(&share::paired_key_encryption(&[1u8; 72], &[2u8; 6]));
        let f = p.recv_share()?;
        assert_eq!(share::decode(&f).unwrap().kind, share::PAIRED_KEY_RESULT);
        p.send_share(&share::paired_key_result_unable());
        Some(p)
    }

    fn send_off(&mut self, offline: &[u8]) {
        self.seq_out += 1;
        let d2d = secure::d2d(offline, self.seq_out);
        let mut iv = [0u8; 16];
        crypto::random(&mut iv);
        let ct = self.enc.encrypt(&iv, &d2d).unwrap();
        let hab = secure::header_and_body(&iv, &ct);
        let sig = crypto::hmac_sha256(&self.send_mac, &hab);
        let msg = secure::secure_message(&hab, &sig);
        send_frame(&mut self.s, &msg);
    }

    fn recv_off(&mut self) -> Option<Vec<u8>> {
        let f = read_frame(&mut self.s)?;
        let p = secure::parse(&f).unwrap();
        assert!(crypto::ct_eq(&crypto::hmac_sha256(&self.recv_mac, p.header_and_body), p.signature), "receiver signature");
        let plain = self.dec.decrypt(p.iv, p.body).unwrap();
        let (inner, seq) = secure::parse_d2d(&plain).unwrap();
        self.seq_in += 1;
        assert_eq!(seq, self.seq_in);
        Some(inner.to_vec())
    }

    fn send_share(&mut self, frame: &[u8]) {
        let id = 0x1234_5678_i64 + self.seq_out as i64;
        let n = frame.len() as i64;
        self.send_off(&off::bytes_payload_chunk(id, n, 0, false, frame));
        self.send_off(&off::bytes_payload_chunk(id, n, n, true, &[]));
    }

    /// Next sharing-layer frame (skipping keep-alives and disconnections).
    fn recv_share(&mut self) -> Option<Vec<u8>> {
        let mut buf = Vec::new();
        loop {
            let o = self.recv_off()?;
            let fr = off::decode(&o).unwrap();
            if fr.kind == off::DISCONNECTION {
                return None;
            }
            if fr.kind != off::PAYLOAD_TRANSFER {
                continue;
            }
            let t = off::parse_payload_transfer(fr.body).unwrap();
            let c = t.chunk.unwrap();
            buf.extend_from_slice(c.body);
            if c.flags & 1 == 1 {
                return Some(buf);
            }
        }
    }

    fn introduction(&mut self, files: &[(&str, i64, i64)], text: Option<(&str, i64)>) {
        let mut intro = W::new();
        for (name, id, size) in files {
            let mut f = W::new();
            f.bytes(1, name.as_bytes()).uint(2, 5).int(3, *id).int(4, *size).bytes(5, b"application/octet-stream");
            intro.msg(1, &f);
        }
        if let Some((title, id)) = text {
            let mut t = W::new();
            t.bytes(2, title.as_bytes()).uint(3, 1).int(4, id);
            intro.msg(2, &t);
        }
        let mut v1 = W::new();
        v1.uint(1, share::INTRODUCTION).msg(2, &intro);
        let mut f = W::new();
        f.uint(1, 1).msg(2, &v1);
        self.send_share(&f.0);
    }

    fn response_status(&mut self) -> u64 {
        let f = self.recv_share().expect("response frame");
        let fr = share::decode(&f).unwrap();
        assert_eq!(fr.kind, 2);
        let r = super::pb::fields(fr.v1).find(|(f, _)| *f == 3).unwrap().1.bytes();
        super::pb::fields(r).find(|(f, _)| *f == 1).unwrap().1.int()
    }

    fn send_file(&mut self, id: i64, data: &[u8], chunk: usize) {
        let total = data.len() as i64;
        let mut off_ = 0usize;
        while off_ < data.len() {
            let end = (off_ + chunk).min(data.len());
            self.send_off(&off::payload_chunk(id, 2, total, off_ as i64, false, &data[off_..end]));
            off_ = end;
        }
        self.send_off(&off::payload_chunk(id, 2, total, total, true, &[]));
    }
}

fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i.wrapping_mul(31) ^ (i >> 8)) as u8).collect()
}

#[test]
fn receives_a_file_and_text_end_to_end() {
    let host = TestHost::new(true);
    let (s, _tx) = connect(&host);
    let mut p = Phone::handshake(s, false).expect("handshake");

    let data = pattern(1_000_003);
    p.introduction(&[("photo.jpg", 11, data.len() as i64)], Some(("Hello", 22)));

    let offer = host.wait(|e| if let Event::Offer(o) = e { Some(o.clone()) } else { None });
    assert_eq!(offer.from, "Test Pixel");
    assert_eq!(offer.files, vec![("photo.jpg".to_string(), data.len() as i64)]);
    assert_eq!(offer.pin, session::pin_from(&p.auth), "both sides must show the same PIN");

    assert_eq!(p.response_status(), share::ACCEPT);
    p.send_file(11, &data, 64 * 1024);
    p.send_off(&off::bytes_payload_chunk(22, 5, 0, false, b"Hello"));
    p.send_off(&off::bytes_payload_chunk(22, 5, 5, true, &[]));

    let (files, texts) = host.wait(|e| if let Event::Finished { files, texts, .. } = e { Some((files.clone(), texts.clone())) } else { None });
    assert_eq!(files.len(), 1);
    assert_eq!(std::fs::read(&files[0]).unwrap(), data);
    assert_eq!(texts, vec![(1, "Hello".to_string())]);
    assert!(host.has(|e| matches!(e, Event::Progress { .. })));
}

#[test]
fn answers_keepalives_and_waits_for_the_user() {
    let host = TestHost::new(false);
    let (s, tx) = connect(&host);
    let mut p = Phone::handshake(s, false).expect("handshake");
    p.introduction(&[("a.bin", 5, 4)], None);
    host.wait(|e| matches!(e, Event::Offer(_)).then_some(()));

    // Not accepted yet: no file may exist, and keep-alives still get answered.
    p.send_off(&off::keep_alive(false));
    let o = p.recv_off().unwrap();
    let fr = off::decode(&o).unwrap();
    assert_eq!(fr.kind, off::KEEP_ALIVE);
    assert!(off::keep_alive_is_ack(fr.body));
    assert_eq!(std::fs::read_dir(&host.dir).unwrap().count(), 0);

    tx.send(Cmd::Decision(true)).unwrap();
    assert_eq!(p.response_status(), share::ACCEPT);
    p.send_file(5, b"abcd", 16);
    let files = host.wait(|e| if let Event::Finished { files, .. } = e { Some(files.clone()) } else { None });
    assert_eq!(std::fs::read(&files[0]).unwrap(), b"abcd");
}

#[test]
fn declining_sends_reject_and_leaves_no_file() {
    let host = TestHost::new(false);
    let (s, tx) = connect(&host);
    let mut p = Phone::handshake(s, false).expect("handshake");
    p.introduction(&[("nope.bin", 5, 4)], None);
    host.wait(|e| matches!(e, Event::Offer(_)).then_some(()));
    tx.send(Cmd::Decision(false)).unwrap();
    assert_eq!(p.response_status(), share::REJECT);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(std::fs::read_dir(&host.dir).unwrap().count(), 0);
    assert!(!host.has(|e| matches!(e, Event::Failed { .. })), "a decline is not a failure");
}

#[test]
fn hostile_file_names_stay_inside_the_download_folder() {
    let host = TestHost::new(true);
    let (s, _tx) = connect(&host);
    let mut p = Phone::handshake(s, false).expect("handshake");
    p.introduction(&[("..\\..\\evil.txt", 1, 2), ("../../x/evil2.txt", 2, 2)], None);
    assert_eq!(p.response_status(), share::ACCEPT);
    p.send_file(1, b"hi", 16);
    p.send_file(2, b"yo", 16);
    let files = host.wait(|e| if let Event::Finished { files, .. } = e { Some(files.clone()) } else { None });
    assert_eq!(files.len(), 2);
    for f in files {
        assert_eq!(f.parent().unwrap(), host.dir);
    }
}

#[test]
fn same_name_twice_in_one_transfer_gets_numbered() {
    let host = TestHost::new(true);
    let (s, _tx) = connect(&host);
    let mut p = Phone::handshake(s, false).expect("handshake");
    p.introduction(&[("IMG.jpg", 1, 1), ("IMG.jpg", 2, 1)], None);
    assert_eq!(p.response_status(), share::ACCEPT);
    p.send_file(1, b"a", 16);
    p.send_file(2, b"b", 16);
    let files = host.wait(|e| if let Event::Finished { files, .. } = e { Some(files.clone()) } else { None });
    let mut names: Vec<_> = files.iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, vec!["IMG (1).jpg", "IMG.jpg"]);
}

#[test]
fn wrong_commitment_is_refused() {
    let host = TestHost::new(true);
    let (s, _tx) = connect(&host);
    assert!(Phone::handshake(s, true).is_none(), "the receiver must hang up on a bad commitment");
}

#[test]
fn tampered_message_is_refused() {
    let host = TestHost::new(true);
    let (s, _tx) = connect(&host);
    let mut p = Phone::handshake(s, false).expect("handshake");
    // Valid framing, valid ciphertext, wrong MAC key.
    p.send_mac[0] ^= 0xff;
    p.send_share(b"whatever");
    assert!(read_frame(&mut p.s).is_none(), "the receiver must hang up on a bad signature");
}

#[test]
fn replayed_sequence_number_is_refused() {
    let host = TestHost::new(true);
    let (s, _tx) = connect(&host);
    let mut p = Phone::handshake(s, false).expect("handshake");
    p.seq_out -= 1; // repeat a number the receiver has already seen
    p.send_off(&off::keep_alive(false));
    assert!(read_frame(&mut p.s).is_none());
}

#[test]
fn file_data_before_accept_is_refused() {
    let host = TestHost::new(false);
    let (s, _tx) = connect(&host);
    let mut p = Phone::handshake(s, false).expect("handshake");
    p.introduction(&[("a.bin", 5, 4)], None);
    host.wait(|e| matches!(e, Event::Offer(_)).then_some(()));
    p.send_file(5, b"abcd", 16);
    assert!(read_frame(&mut p.s).is_none());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(std::fs::read_dir(&host.dir).unwrap().count(), 0);
}

#[test]
fn oversized_file_is_cut_off_and_cleaned_up() {
    let host = TestHost::new(true);
    let (s, _tx) = connect(&host);
    let mut p = Phone::handshake(s, false).expect("handshake");
    p.introduction(&[("a.bin", 5, 4)], None);
    assert_eq!(p.response_status(), share::ACCEPT);
    p.send_file(5, b"abcdefgh", 16); // announced 4, sends 8
    host.wait(|e| matches!(e, Event::Failed { .. }).then_some(()));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(std::fs::read_dir(&host.dir).unwrap().count(), 0, "partial file must be removed");
}

#[test]
fn sender_cancel_mid_transfer_removes_partial_file() {
    let host = TestHost::new(true);
    let (s, _tx) = connect(&host);
    let mut p = Phone::handshake(s, false).expect("handshake");
    let data = pattern(100_000);
    p.introduction(&[("big.bin", 5, data.len() as i64)], None);
    assert_eq!(p.response_status(), share::ACCEPT);
    p.send_off(&off::payload_chunk(5, 2, data.len() as i64, 0, false, &data[..40_000]));
    let mut v1 = W::new();
    v1.uint(1, share::CANCEL);
    let mut f = W::new();
    f.uint(1, 1).msg(2, &v1);
    p.send_share(&f.0);
    host.wait(|e| matches!(e, Event::Failed { .. }).then_some(()));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(std::fs::read_dir(&host.dir).unwrap().count(), 0);
}

#[test]
fn garbage_before_handshake_does_not_panic() {
    let host = TestHost::new(true);
    let (mut s, _tx) = connect(&host);
    send_frame(&mut s, &[0xff, 0xff, 0xff, 0x01, 0x02]);
    assert!(read_frame(&mut s).is_none());
}

/// Run with `cargo test --release throughput -- --ignored --nocapture`.
#[test]
#[ignore]
fn throughput_loopback() {
    let host = TestHost::new(true);
    let (s, _tx) = connect(&host);
    let mut p = Phone::handshake(s, false).expect("handshake");
    let data = pattern(256 * 1024 * 1024);
    p.introduction(&[("big.bin", 9, data.len() as i64)], None);
    assert_eq!(p.response_status(), share::ACCEPT);
    let t = Instant::now();
    p.send_file(9, &data, 512 * 1024);
    host.wait(|e| matches!(e, Event::Finished { .. }).then_some(()));
    let secs = t.elapsed().as_secs_f64();
    println!("256 MiB in {secs:.2}s = {:.0} MiB/s (includes the simulated phone's own encryption)", 256.0 / secs);
}

/// Plays a phone against the *running* Islet so the notch UI can be watched:
/// `ISLET_PORT=<port> cargo test demo_against_running_app -- --ignored --nocapture`.
/// Offers a file, waits for the answer, then trickles the data in.
#[test]
#[ignore]
fn demo_against_running_app() {
    let port: u16 = std::env::var("ISLET_PORT").expect("ISLET_PORT").parse().unwrap();
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(180))).unwrap();
    s.set_nodelay(true).unwrap();
    let mut p = Phone::handshake(s, false).expect("handshake");
    let data = pattern(40 * 1024 * 1024);
    p.introduction(&[("Holiday photos.zip", 7, data.len() as i64)], None);
    println!("offer sent; waiting for the answer");
    let status = p.response_status();
    println!("answer: {status}");
    if status == share::ACCEPT {
        let mut off_ = 0usize;
        while off_ < data.len() {
            let end = (off_ + 256 * 1024).min(data.len());
            p.send_off(&off::payload_chunk(7, 2, data.len() as i64, off_ as i64, false, &data[off_..end]));
            off_ = end;
            std::thread::sleep(Duration::from_millis(45));
        }
        p.send_off(&off::payload_chunk(7, 2, data.len() as i64, data.len() as i64, true, &[]));
        std::thread::sleep(Duration::from_secs(12));
    }
}
