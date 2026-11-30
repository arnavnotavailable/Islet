//! Minimal HTTPS GET over WinHTTP (no HTTP crate, no TLS library to ship).
//! Used only by connectors the user explicitly turns on. 10 s timeouts.

use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::*;

pub fn get(host: &str, path: &str, headers: &[(&str, &str)]) -> Option<String> {
    let w = crate::sys::wide;
    unsafe {
        let session = WinHttpOpen(PCWSTR(w("Islet/0.1").as_ptr()), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        if session.is_null() {
            return None;
        }
        let _ = WinHttpSetTimeouts(session, 10_000, 10_000, 10_000, 10_000);
        let out = (|| {
            let conn = WinHttpConnect(session, PCWSTR(w(host).as_ptr()), INTERNET_DEFAULT_HTTPS_PORT, 0);
            if conn.is_null() {
                return None;
            }
            let req = WinHttpOpenRequest(conn, PCWSTR(w("GET").as_ptr()), PCWSTR(w(path).as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
            let body = (|| {
                if req.is_null() {
                    return None;
                }
                let hdrs: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
                let wh = w(&hdrs);
                WinHttpSendRequest(req, Some(&wh[..wh.len() - 1]), None, 0, 0, 0).ok()?;
                WinHttpReceiveResponse(req, std::ptr::null_mut()).ok()?;
                let mut status = 0u32;
                let mut len = 4u32;
                WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut status as *mut u32 as *mut _), &mut len, std::ptr::null_mut()).ok()?;
                if status != 200 {
                    crate::log!("GET {host}{path}: HTTP {status}");
                    return None;
                }
                let mut data = Vec::new();
                loop {
                    let mut avail = 0u32;
                    WinHttpQueryDataAvailable(req, &mut avail).ok()?;
                    if avail == 0 || data.len() > 1 << 20 {
                        break;
                    }
                    let mut buf = vec![0u8; avail as usize];
                    let mut read = 0u32;
                    WinHttpReadData(req, buf.as_mut_ptr() as *mut _, avail, &mut read).ok()?;
                    data.extend_from_slice(&buf[..read as usize]);
                }
                String::from_utf8(data).ok()
            })();
            if !req.is_null() {
                let _ = WinHttpCloseHandle(req);
            }
            let _ = WinHttpCloseHandle(conn);
            body
        })();
        let _ = WinHttpCloseHandle(session);
        out
    }
}
