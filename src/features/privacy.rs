//! Camera and microphone in use, from the same registry data Windows' own
//! privacy indicator uses: `CapabilityAccessManager\ConsentStore\{microphone,webcam}`.
//! An app is using a device while its `LastUsedTimeStart` is later than its
//! `LastUsedTimeStop`. `RegNotifyChangeKeyValue` signals an event when any of
//! it changes, so there is no polling.

use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

const ROOT: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub mic: Vec<String>,
    pub cam: Vec<String>,
}

impl Usage {
    pub fn any(&self) -> bool {
        !self.mic.is_empty() || !self.cam.is_empty()
    }
}

struct Watched {
    key: HKEY,
    event: HANDLE,
}

pub struct Watcher {
    keys: Vec<(Watched, bool)>, // (key, is_camera)
}

impl Watcher {
    pub fn new() -> Option<Watcher> {
        let mut keys = Vec::new();
        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            for (name, cam) in [("microphone", false), ("webcam", true)] {
                let path = crate::sys::wide(&format!("{ROOT}{name}"));
                let mut key = HKEY::default();
                unsafe {
                    if RegOpenKeyExW(hive, PCWSTR(path.as_ptr()), None, KEY_READ | KEY_NOTIFY, &mut key).is_err() {
                        continue;
                    }
                    let Ok(event) = CreateEventW(None, false, false, PCWSTR::null()) else {
                        let _ = RegCloseKey(key);
                        continue;
                    };
                    let w = Watched { key, event };
                    arm(&w);
                    keys.push((w, cam));
                }
            }
        }
        (!keys.is_empty()).then_some(Watcher { keys })
    }

    pub fn handles(&self) -> Vec<HANDLE> {
        self.keys.iter().map(|(w, _)| w.event).collect()
    }

    /// Non-blocking poll of signaled registry events so high-frequency animation
    /// timers can never starve camera/microphone updates.
    pub fn poll_if_signaled(&self) -> Option<Usage> {
        let mut fired = false;
        for (w, _) in &self.keys {
            if unsafe { WaitForSingleObject(w.event, 0) } == WAIT_OBJECT_0 {
                arm(w);
                fired = true;
            }
        }
        fired.then(|| self.scan())
    }

    /// Call after one of `handles()` fired: re-arms all watches and rescans.
    pub fn rearm_and_scan(&self) -> Usage {
        for (w, _) in &self.keys {
            arm(w);
        }
        self.scan()
    }

    pub fn scan(&self) -> Usage {
        let mut u = Usage::default();
        for (w, cam) in &self.keys {
            let mut apps = Vec::new();
            scan_key(w.key, false, &mut apps);
            let list = if *cam { &mut u.cam } else { &mut u.mic };
            for a in apps {
                if !list.contains(&a) {
                    list.push(a);
                }
            }
        }
        u
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        for (w, _) in self.keys.drain(..) {
            unsafe {
                let _ = RegCloseKey(w.key);
                let _ = CloseHandle(w.event);
            }
        }
    }
}

fn arm(w: &Watched) {
    unsafe {
        let _ = RegNotifyChangeKeyValue(w.key, true, REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_CHANGE_NAME, Some(w.event), true);
    }
}

fn qword(key: HKEY, sub: &[u16], name: PCWSTR) -> u64 {
    let mut v = 0u64;
    let mut size = 8u32;
    unsafe {
        let _ = RegGetValueW(key, PCWSTR(sub.as_ptr()), name, RRF_RT_REG_QWORD, None, Some(&mut v as *mut u64 as *mut _), Some(&mut size));
    }
    v
}

fn subkeys(key: HKEY) -> Vec<Vec<u16>> {
    let mut out = Vec::new();
    for i in 0.. {
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let r = unsafe { RegEnumKeyExW(key, i, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) };
        if r.is_err() {
            break;
        }
        let mut name = buf[..len as usize].to_vec();
        name.push(0);
        out.push(name);
    }
    out
}

fn scan_key(key: HKEY, non_packaged: bool, out: &mut Vec<String>) {
    for sub in subkeys(key) {
        let name = String::from_utf16_lossy(&sub[..sub.len() - 1]);
        if !non_packaged && name == "NonPackaged" {
            let mut child = HKEY::default();
            unsafe {
                if RegOpenKeyExW(key, PCWSTR(sub.as_ptr()), None, KEY_READ, &mut child).is_ok() {
                    scan_key(child, true, out);
                    let _ = RegCloseKey(child);
                }
            }
            continue;
        }
        let start = qword(key, &sub, w!("LastUsedTimeStart"));
        let stop = qword(key, &sub, w!("LastUsedTimeStop"));
        if start > stop {
            out.push(display_name(&name, non_packaged));
        }
    }
}

/// "C:#Program Files#Google#Chrome#Application#chrome.exe" → "Chrome";
/// "Microsoft.WindowsCamera_8wekyb3d8bbwe" → "Windows Camera".
pub fn display_name(key: &str, non_packaged: bool) -> String {
    let base = if non_packaged {
        let file = key.rsplit('#').next().unwrap_or(key);
        file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file).to_string()
    } else {
        let family = key.split('_').next().unwrap_or(key);
        family.rsplit('.').next().unwrap_or(family).to_string()
    };
    let known = match base.to_ascii_lowercase().as_str() {
        "msedge" | "msedgewebview2" => Some("Edge"),
        "chrome" => Some("Chrome"),
        "firefox" => Some("Firefox"),
        "ms-teams" | "teams" | "msteams" => Some("Teams"),
        "zoom" => Some("Zoom"),
        "discord" => Some("Discord"),
        "obs64" => Some("OBS"),
        _ => None,
    };
    if let Some(k) = known {
        return k.to_string();
    }
    // Split CamelCase ("WindowsCamera" → "Windows Camera") and capitalize.
    let mut out = String::new();
    let mut prev_lower = false;
    for (i, c) in base.chars().enumerate() {
        if c.is_uppercase() && prev_lower {
            out.push(' ');
        }
        out.push(if i == 0 { c.to_ascii_uppercase() } else { c });
        prev_lower = c.is_lowercase();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(display_name("C:#Program Files#Google#Chrome#Application#chrome.exe", true), "Chrome");
        assert_eq!(display_name("C:#Tools#recorder.exe", true), "Recorder");
        assert_eq!(display_name("Microsoft.WindowsCamera_8wekyb3d8bbwe", false), "Windows Camera");
        assert_eq!(display_name("C:#x#msedge.exe", true), "Edge");
    }
}
