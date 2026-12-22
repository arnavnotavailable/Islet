//! Minimal HTTPS GET helper over WinHTTP (zero HTTP/TLS crate).
//! Supports optional ETag / If-Modified-Since caching and a 1 MiB response cap.

use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::*;

pub struct HttpResponse {
    pub status: u32,
    pub etag: Option<String>,
    pub body: Option<String>,
}

pub fn get(host: &str, path: &str, headers: &[(&str, &str)]) -> Option<String> {
    let r = get_with_headers(host, path, headers)?;
    (r.status == 200).then_some(r.body).flatten()
}

pub fn get_with_headers(host: &str, path: &str, headers: &[(&str, &str)]) -> Option<HttpResponse> {
    let w = crate::sys::wide;
    unsafe {
        let session = WinHttpOpen(
            PCWSTR(w("Islet/0.2").as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return None;
        }
        let _ = WinHttpSetTimeouts(session, 10_000, 10_000, 10_000, 10_000);
        let out = (|| {
            let conn = WinHttpConnect(
                session,
                PCWSTR(w(host).as_ptr()),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            );
            if conn.is_null() {
                return None;
            }
            let req = WinHttpOpenRequest(
                conn,
                PCWSTR(w("GET").as_ptr()),
                PCWSTR(w(path).as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            );
            let resp = (|| {
                if req.is_null() {
                    return None;
                }
                let hdrs: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
                let wh = w(&hdrs);
                let opt = if hdrs.is_empty() { None } else { Some(&wh[..wh.len() - 1]) };
                WinHttpSendRequest(req, opt, None, 0, 0, 0).ok()?;
                WinHttpReceiveResponse(req, std::ptr::null_mut()).ok()?;

                let mut status = 0u32;
                let mut len = 4u32;
                WinHttpQueryHeaders(
                    req,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some(&mut status as *mut u32 as *mut _),
                    &mut len,
                    std::ptr::null_mut(),
                )
                .ok()?;

                let mut etag_buf = [0u16; 128];
                let mut etag_len = (etag_buf.len() * 2) as u32;
                let etag = if WinHttpQueryHeaders(
                    req,
                    WINHTTP_QUERY_ETAG,
                    PCWSTR::null(),
                    Some(etag_buf.as_mut_ptr() as *mut _),
                    &mut etag_len,
                    std::ptr::null_mut(),
                )
                .is_ok()
                {
                    let n = (etag_len as usize) / 2;
                    let s = String::from_utf16_lossy(&etag_buf[..n.min(etag_buf.len())]);
                    Some(s.trim_matches('\0').trim().to_string()).filter(|s| !s.is_empty())
                } else {
                    None
                };

                let body = if status == 200 {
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
                } else {
                    None
                };

                Some(HttpResponse { status, etag, body })
            })();
            if !req.is_null() {
                let _ = WinHttpCloseHandle(req);
            }
            let _ = WinHttpCloseHandle(conn);
            resp
        })();
        let _ = WinHttpCloseHandle(session);
        out
    }
}

/// Minimal URL parser for `https://host/path`. Rejects non-HTTPS schemes.
pub fn split_https(url: &str) -> Option<(&str, &str)> {
    let rest = url.trim().strip_prefix("https://")?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    Some((host, path))
}

/// Percent-encodes a query parameter component.
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_https_and_rejects_http() {
        assert_eq!(split_https("https://example.com/a/b.ics"), Some(("example.com", "/a/b.ics")));
        assert_eq!(split_https("https://example.com"), Some(("example.com", "/")));
        assert_eq!(split_https("http://example.com/a.ics"), None);
    }

    #[test]
    fn encodes_query_strings() {
        assert_eq!(url_encode("Amber Drift (Live)"), "Amber+Drift+%28Live%29");
    }
}
