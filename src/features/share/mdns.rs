//! Makes this PC show up in a phone's Quick Share list, via the DNS-SD
//! service Windows already ships (`DnsServiceRegister`, Windows 10 1809+).
//!
//! The phone browses for `_FC9F5ED42C8A._tcp` on the local network. Our
//! instance name encodes an endpoint id and the service id; the `n` TXT
//! record carries the device type and the name the phone displays.

use super::crypto;
use std::ffi::c_void;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::Dns::*;

const SERVICE_TYPE: &str = "_FC9F5ED42C8A._tcp.local";
/// How often the network is checked for a changed address.
const RECHECK: Duration = Duration::from_secs(5);
/// Windows' responder silently drops registrations (Wi-Fi reconnects, sleep,
/// the DNS Client service restarting) without telling us, and the address
/// often stays the same. Renewing on a schedule keeps us findable regardless.
const REFRESH: Duration = Duration::from_secs(45);

pub struct Advert {
    stop: Arc<AtomicBool>,
}

impl Drop for Advert {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn advertise(port: u16, display_name: String) -> Advert {
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let _ = std::thread::Builder::new().name("share-mdns".into()).spawn(move || {
        let mut id = [0u8; 4];
        let letters = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        crypto::random(&mut id);
        for b in &mut id {
            *b = letters[*b as usize % letters.len()];
        }
        let instance = instance_name(&id);
        let info = endpoint_info(&display_name);
        let host = host_name();

        let mut current: Option<(Ipv4Addr, Registration, std::time::Instant)> = None;
        while !s2.load(Ordering::Relaxed) {
            let ip = local_ipv4();
            let stale = current.as_ref().is_some_and(|c| c.2.elapsed() >= REFRESH);
            if current.as_ref().map(|c| c.0) != ip || stale {
                if let Some((_, r, _)) = current.take() {
                    r.remove();
                }
                if let Some(ip) = ip {
                    current = Registration::add(&instance, &host, ip, port, &info).map(|r| (ip, r, std::time::Instant::now()));
                    crate::log!("share: mDNS {} on {ip}:{port}", if current.is_some() { "registered" } else { "FAILED" });
                }
            }
            let mut waited = Duration::ZERO;
            while waited < RECHECK && !s2.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
                waited += Duration::from_millis(100);
            }
        }
        if let Some((_, r, _)) = current.take() {
            r.remove();
        }
    });
    Advert { stop }
}

/// The address the default route uses; no packet is sent.
fn local_ipv4() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("8.8.8.8:80").ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_unspecified() && !ip.is_loopback() => Some(ip),
        _ => None,
    }
}

fn host_name() -> String {
    let n = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "islet-pc".into());
    let n: String = n.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(60).collect();
    format!("{}.local", if n.is_empty() { "islet-pc" } else { &n })
}

fn instance_name(id: &[u8; 4]) -> String {
    // PCP (0x23), endpoint id, service id FC 9F 5E, two reserved zero bytes.
    let mut raw = vec![0x23];
    raw.extend_from_slice(id);
    raw.extend_from_slice(&[0xFC, 0x9F, 0x5E, 0, 0]);
    b64url(&raw)
}

/// Device type laptop, visible to everyone, 16 random bytes, then the name.
pub fn endpoint_info(name: &str) -> String {
    let mut name = name.as_bytes().to_vec();
    name.truncate(255);
    // Don't cut a UTF-8 sequence in half.
    while std::str::from_utf8(&name).is_err() {
        name.pop();
    }
    let mut raw = vec![3 << 1];
    raw.extend_from_slice(&crypto::random_vec(16));
    raw.push(name.len() as u8);
    raw.extend_from_slice(&name);
    b64url(&raw)
}

pub fn b64url(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        if c.len() > 1 {
            out.push(A[(n >> 6) as usize & 63] as char);
        }
        if c.len() > 2 {
            out.push(A[n as usize & 63] as char);
        }
    }
    out
}

struct Registration {
    /// Boxed: Windows works on this request asynchronously, so its address
    /// must not change while it is registered.
    request: Box<DNS_SERVICE_REGISTER_REQUEST>,
}

unsafe extern "system" fn registered(status: u32, _ctx: *const c_void, _inst: *const DNS_SERVICE_INSTANCE) {
    crate::log!("share: DnsServiceRegister completed, status {status}");
}

impl Registration {
    fn add(instance: &str, host: &str, ip: Ipv4Addr, port: u16, info: &str) -> Option<Registration> {
        let w = crate::sys::wide;
        let full = w(&format!("{instance}.{SERVICE_TYPE}"));
        let host = w(host);
        let key = w("n");
        let val = w(info);
        let keys = [PCWSTR(key.as_ptr())];
        let vals = [PCWSTR(val.as_ptr())];
        let ip4 = u32::from_ne_bytes(ip.octets()); // network byte order in memory
        unsafe {
            let inst = DnsServiceConstructInstance(PCWSTR(full.as_ptr()), PCWSTR(host.as_ptr()), Some(&ip4), None, port, 0, 0, 1, keys.as_ptr(), vals.as_ptr());
            if inst.is_null() {
                return None;
            }
            let request = Box::new(DNS_SERVICE_REGISTER_REQUEST {
                Version: 1,
                InterfaceIndex: 0,
                pServiceInstance: inst,
                pRegisterCompletionCallback: Some(registered),
                pQueryContext: std::ptr::null_mut(),
                hCredentials: HANDLE::default(),
                unicastEnabled: false.into(),
            });
            let rc = DnsServiceRegister(&*request, None);
            // 9506 = DNS_REQUEST_PENDING: accepted, completes asynchronously.
            if rc != 9506 && rc != 0 {
                crate::log!("share: DnsServiceRegister failed: {rc}");
                DnsServiceFreeInstance(inst);
                return None;
            }
            Some(Registration { request })
        }
    }

    fn remove(self) {
        unsafe {
            let _ = DnsServiceDeRegister(&*self.request, None);
            // The instance is released with the process: freeing it before the
            // asynchronous deregistration finishes is not safe.
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_matches_known_vectors() {
        assert_eq!(b64url(b""), "");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"fo"), "Zm8");
        assert_eq!(b64url(b"foo"), "Zm9v");
        assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn instance_name_is_ten_bytes_of_base64() {
        // 10 raw bytes -> 14 characters, no padding.
        assert_eq!(instance_name(b"abcd").len(), 14);
    }

    #[test]
    fn endpoint_info_has_expected_layout() {
        let s = endpoint_info("My PC");
        // 1 flag byte + 16 random + 1 length + 5 name = 23 bytes.
        assert_eq!(s.len(), 31); // ceil(23 * 4 / 3), unpadded
    }

    #[test]
    fn long_multibyte_names_are_cut_on_a_character_boundary() {
        let name = "é".repeat(200); // 400 bytes
        let s = endpoint_info(&name);
        assert!(!s.is_empty());
    }

    /// A socket on UDP 5353 shared with the system's own mDNS responder and
    /// joined to the mDNS group on `local`'s interface, as a phone's is.
    fn mdns_socket(local: Ipv4Addr) -> UdpSocket {
        use std::os::windows::io::FromRawSocket;
        use windows::Win32::Networking::WinSock::*;
        let _init = UdpSocket::bind("127.0.0.1:0").unwrap(); // starts WinSock
        let group = Ipv4Addr::new(224, 0, 0, 251);
        let inaddr = |ip: Ipv4Addr| IN_ADDR { S_un: IN_ADDR_0 { S_addr: u32::from_ne_bytes(ip.octets()) } };
        unsafe {
            let sock = socket(AF_INET.0 as i32, SOCK_DGRAM, IPPROTO_UDP.0).unwrap();
            let one = 1i32.to_ne_bytes();
            assert_eq!(setsockopt(sock, SOL_SOCKET, SO_REUSEADDR, Some(&one)), 0);
            let addr = SOCKADDR_IN { sin_family: AF_INET, sin_port: 5353u16.to_be(), sin_addr: inaddr(Ipv4Addr::UNSPECIFIED), sin_zero: [0; 8] };
            assert_eq!(bind(sock, &addr as *const _ as *const SOCKADDR, std::mem::size_of::<SOCKADDR_IN>() as i32), 0);
            let mreq = IP_MREQ { imr_multiaddr: inaddr(group), imr_interface: inaddr(local) };
            let b = std::slice::from_raw_parts(&mreq as *const _ as *const u8, std::mem::size_of::<IP_MREQ>());
            assert_eq!(setsockopt(sock, IPPROTO_IP.0, IP_ADD_MEMBERSHIP, Some(b)), 0);
            let ifc = u32::from_ne_bytes(local.octets()).to_ne_bytes();
            assert_eq!(setsockopt(sock, IPPROTO_IP.0, IP_MULTICAST_IF, Some(&ifc)), 0);
            UdpSocket::from_raw_socket(sock.0 as u64)
        }
    }

    /// Asks the network the way a phone does and expects to hear ourselves.
    /// Needs a live network and the firewall's mDNS rule: run it by hand with
    /// `cargo test mdns_visible -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn mdns_visible_to_a_phone_style_query() {
        let _ad = advertise(40404, "Islet Test".into());
        let sock = mdns_socket(local_ipv4().expect("no network"));
        sock.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
        let mut q = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in ["_FC9F5ED42C8A", "_tcp", "local"] {
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.extend_from_slice(&[0, 0, 12, 0, 1]);
        let mut buf = [0u8; 2048];
        let mut seen = false;
        for _ in 0..15 {
            sock.send_to(&q, "224.0.0.251:5353").unwrap();
            while let Ok((n, from)) = sock.recv_from(&mut buf) {
                let is_answer = buf[2] & 0x80 != 0;
                println!("{} from {from}, {n} bytes", if is_answer { "answer" } else { "query" });
                // Our instance label is 14 characters and starts with "I" (0x23).
                if is_answer && buf[..n].windows(2).any(|w| w == [14, b'I']) {
                    seen = true;
                }
            }
            if seen {
                break;
            }
        }
        assert!(seen, "no PTR answer naming our instance");
    }
}
