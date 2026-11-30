//! Fullscreen detection, for hiding the island during games, presentations
//! and fullscreen video.
//!
//! Event-driven twice over: the window registers as an (invisible, zero-size)
//! app bar, which makes the shell send `ABN_FULLSCREENAPP` when a fullscreen
//! app opens or closes; and a foreground-change WinEvent re-checks when the
//! user switches windows. Each event runs one cheap check.

use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_APP_APPBAR: u32 = WM_APP + 30;
pub const WM_APP_FOREGROUND: u32 = WM_APP + 31;

static TARGET: AtomicIsize = AtomicIsize::new(0);

pub struct Watch {
    hwnd: HWND,
    hook: HWINEVENTHOOK,
}

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    let t = TARGET.load(Ordering::Relaxed);
    if t != 0 {
        let _ = PostMessageW(Some(HWND(t as *mut _)), WM_APP_FOREGROUND, WPARAM(0), LPARAM(0));
    }
}

impl Watch {
    pub fn start(hwnd: HWND) -> Watch {
        unsafe {
            TARGET.store(hwnd.0 as isize, Ordering::Relaxed);
            let mut abd = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: hwnd,
                uCallbackMessage: WM_APP_APPBAR,
                ..Default::default()
            };
            SHAppBarMessage(ABM_NEW, &mut abd);
            let hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(on_foreground),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            Watch { hwnd, hook }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            let mut abd = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: self.hwnd, ..Default::default() };
            SHAppBarMessage(ABM_REMOVE, &mut abd);
            if !self.hook.is_invalid() {
                let _ = UnhookWinEvent(self.hook);
            }
            TARGET.store(0, Ordering::Relaxed);
        }
    }
}

/// True if a fullscreen app (game, video, slideshow) covers the island's monitor.
pub fn fullscreen_on(island: HWND) -> bool {
    unsafe {
        if let Ok(state) = SHQueryUserNotificationState() {
            if state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE {
                return true;
            }
        }
        let fg = GetForegroundWindow();
        if fg.is_invalid() || fg == island || fg == GetDesktopWindow() || fg == GetShellWindow() {
            return false;
        }
        let mut class = [0u16; 32];
        let n = GetClassNameW(fg, &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..n]);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd") {
            return false;
        }
        let mon = MonitorFromWindow(island, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return false;
        }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() {
            return false;
        }
        // Maximized windows can cover the monitor too (auto-hide taskbar);
        // true fullscreen windows aren't maximized and have no title bar.
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        if IsZoomed(fg).as_bool() || style & WS_CAPTION.0 == WS_CAPTION.0 {
            return false;
        }
        let m = mi.rcMonitor;
        let covers = r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom;
        if covers {
            crate::log!("fullscreen window: class={class} rect=({},{},{},{}) style=0x{style:08X}", r.left, r.top, r.right, r.bottom);
        }
        covers
    }
}
