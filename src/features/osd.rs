//! Suppresses Windows' built-in hardware OSD popups (volume, brightness, media)
//! when `alerts.hide_system_osd` is enabled so only Islet shows them.
//!
//! - Windows 10 / 11 21H2 hosts the OSD in `NativeHWNDHost` (child `DirectUIHWND`).
//!   Minimizing that host keeps it out of sight without breaking volume/brightness keys.
//! - Windows 11 22H2+ hosts it in a compact `XamlExplorerHostIslandWindow` owned by
//!   `explorer.exe` / `shellhost.exe`. Strict size, style, foreground, and child-bridge
//!   checks ensure Alt+Tab and Task View (which share the class) are never touched.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    GetWindowTextLengthW, GetWindowThreadProcessId, IsWindow, IsWindowVisible, ShowWindowAsync,
    EVENT_OBJECT_SHOW, GWL_EXSTYLE, OBJID_WINDOW, SW_HIDE, SW_MINIMIZE, SW_RESTORE,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WS_EX_APPWINDOW,
};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static MINIMIZED_NATIVE: Mutex<Vec<isize>> = Mutex::new(Vec::new());

/// UI-thread owner of the system-OSD suppression hook. Dropping restores any
/// hidden Win10 `NativeHWNDHost` window and unhooks `EVENT_OBJECT_SHOW`.
pub struct Suppressor {
    hook: HWINEVENTHOOK,
}

impl Suppressor {
    pub fn start() -> Option<Suppressor> {
        ACTIVE.store(true, Ordering::SeqCst);
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_SHOW,
                None,
                Some(on_win_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if hook.is_invalid() {
            ACTIVE.store(false, Ordering::SeqCst);
            return None;
        }
        let s = Suppressor { hook };
        s.suppress_now();
        Some(s)
    }

    /// Scans existing top-level OSD host windows and hides any matching popup.
    pub fn suppress_now(&self) {
        if !ACTIVE.load(Ordering::Relaxed) {
            return;
        }
        for cls in [w!("NativeHWNDHost"), w!("XamlExplorerHostIslandWindow")] {
            let mut prev = HWND::default();
            loop {
                let Ok(hwnd) = (unsafe { FindWindowExW(None, Some(prev), cls, PCWSTR::null()) }) else {
                    break;
                };
                if hwnd.is_invalid() {
                    break;
                }
                maybe_suppress(hwnd);
                prev = hwnd;
            }
        }
    }
}

impl Drop for Suppressor {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::SeqCst);
        if !self.hook.is_invalid() {
            unsafe {
                let _ = UnhookWinEvent(self.hook);
            }
        }
        if let Ok(mut list) = MINIMIZED_NATIVE.lock() {
            for raw in list.drain(..) {
                let hwnd = HWND(raw as *mut _);
                unsafe {
                    if IsWindow(Some(hwnd)).as_bool() {
                        let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                        let _ = ShowWindowAsync(hwnd, SW_HIDE);
                    }
                }
            }
        }
    }
}

unsafe extern "system" fn on_win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if !ACTIVE.load(Ordering::Relaxed) || event != EVENT_OBJECT_SHOW || id_object != OBJID_WINDOW.0 || hwnd.is_invalid() {
        return;
    }
    maybe_suppress(hwnd);
}

fn maybe_suppress(hwnd: HWND) {
    let mut cls_buf = [0u16; 64];
    let n = unsafe { GetClassNameW(hwnd, &mut cls_buf) } as usize;
    if n == 0 {
        return;
    }
    let cls = String::from_utf16_lossy(&cls_buf[..n]);
    match cls.as_str() {
        "NativeHWNDHost" if is_win10_osd(hwnd) => {
            unsafe {
                let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
            }
            if let Ok(mut list) = MINIMIZED_NATIVE.lock() {
                let raw = hwnd.0 as isize;
                if !list.contains(&raw) {
                    list.push(raw);
                }
            }
        }
        "XamlExplorerHostIslandWindow" if is_win11_osd(hwnd) => {
            unsafe {
                let _ = ShowWindowAsync(hwnd, SW_HIDE);
            }
        }
        _ => {}
    }
}

fn is_win10_osd(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || GetWindowTextLengthW(hwnd) != 0 {
            return false;
        }
        let Ok(child) = FindWindowExW(Some(hwnd), None, w!("DirectUIHWND"), PCWSTR::null()) else {
            return false;
        };
        if child.is_invalid() {
            return false;
        }
    }
    is_shell_process(hwnd)
}

fn is_win11_osd(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || GetForegroundWindow() == hwnd || GetWindowTextLengthW(hwnd) != 0 {
            return false;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if ex & WS_EX_APPWINDOW.0 != 0 {
            return false;
        }
        let Ok(bridge) = FindWindowExW(
            Some(hwnd),
            None,
            w!("Windows.UI.Composition.DesktopWindowContentBridge"),
            PCWSTR::null(),
        ) else {
            return false;
        };
        if bridge.is_invalid() {
            return false;
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return false;
        }
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return false;
        }
        let dpi = GetDpiForWindow(hwnd);
        if !is_osd_rect(
            r.right - r.left,
            r.bottom - r.top,
            dpi,
            mi.rcMonitor.right - mi.rcMonitor.left,
            mi.rcMonitor.bottom - mi.rcMonitor.top,
        ) {
            return false;
        }
    }
    is_shell_process(hwnd)
}

fn is_shell_process(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return false;
    }
    let Ok(proc_h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    let mut buf = [0u16; 260];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(proc_h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.is_ok();
    unsafe {
        let _ = CloseHandle(proc_h);
    }
    if !ok || len == 0 {
        return false;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    let name = path.rsplit(['\\', '/']).next().unwrap_or("");
    is_shell_exe_name(name)
}

pub fn is_shell_exe_name(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "explorer.exe" | "shellhost.exe")
}

/// Checks whether `w_px` × `h_px` at `dpi` matches the compact Windows 11 hardware
/// OSD popup rather than full-screen or switcher XAML islands (Alt+Tab, Task View).
pub fn is_osd_rect(w_px: i32, h_px: i32, dpi: u32, mon_w_px: i32, mon_h_px: i32) -> bool {
    if w_px <= 0 || h_px <= 0 || mon_w_px <= 0 || mon_h_px <= 0 {
        return false;
    }
    let d = dpi.max(96) as i64;
    let w_log = (w_px as i64 * 96) / d;
    let h_log = (h_px as i64 * 96) / d;
    let mon_w_log = (mon_w_px as i64 * 96) / d;
    let mon_h_log = (mon_h_px as i64 * 96) / d;
    (80..=440).contains(&w_log)
        && (24..=200).contains(&h_log)
        && w_log * 2 < mon_w_log
        && h_log * 3 < mon_h_log
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osd_rect_filters_compact_popups_from_switchers() {
        // Typical Win11 volume/brightness OSD at 100% DPI on 1920x1080
        assert!(is_osd_rect(216, 68, 96, 1920, 1080));
        // Typical Win11 OSD at 200% DPI on 3840x2160
        assert!(is_osd_rect(432, 136, 192, 3840, 2160));
        // Alt+Tab / Task View overlays span most of the screen
        assert!(!is_osd_rect(1400, 700, 96, 1920, 1080));
        assert!(!is_osd_rect(1920, 1080, 96, 1920, 1080));
        // Zero / negative sizes never match
        assert!(!is_osd_rect(0, 68, 96, 1920, 1080));
        assert!(!is_osd_rect(216, 0, 96, 1920, 1080));
    }

    #[test]
    fn shell_exe_names_match_case_insensitively() {
        assert!(is_shell_exe_name("explorer.exe"));
        assert!(is_shell_exe_name("Explorer.EXE"));
        assert!(is_shell_exe_name("ShellHost.exe"));
        assert!(!is_shell_exe_name("notepad.exe"));
        assert!(!is_shell_exe_name(""));
    }
}
