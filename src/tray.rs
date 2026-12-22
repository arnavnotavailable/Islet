//! Notification-area icon (brushed gold capsule) and context menu.

use crate::sys::wide;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_TRAY: u32 = WM_APP + 1;
const TRAY_ID: u32 = 1;

pub const CMD_SETTINGS: u32 = 100;
pub const CMD_PAUSE: u32 = 101;
pub const CMD_QUIT: u32 = 102;
pub const CMD_AUTO_HIDE: u32 = 103;
pub const CMD_HIDE_FULLSCREEN: u32 = 104;
pub const CMD_BULK_MODE: u32 = 105;
pub const CMD_GLASS: u32 = 106;

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    added: bool,
}

impl Tray {
    pub fn new(hwnd: HWND, dpi: u32) -> Tray {
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) }.max(16) as u32;
        let icon = make_icon(size).unwrap_or_default();
        let mut t = Tray { hwnd, icon, added: false };
        t.add();
        t
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_TRAY,
            hIcon: self.icon,
            ..Default::default()
        };
        let tip = wide("Islet");
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        nid
    }

    pub fn add(&mut self) {
        let nid = self.data();
        unsafe {
            self.added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
            if self.added {
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
            }
        }
    }

    pub fn is_added(&self) -> bool {
        self.added
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            if self.added {
                let nid = self.data();
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            if !self.icon.is_invalid() {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

pub fn show_menu(
    hwnd: HWND,
    pt: POINT,
    paused: bool,
    bulk_mode: bool,
    glass: bool,
    auto_hide: bool,
    hide_fullscreen: bool,
) -> u32 {
    let check = |on: bool| if on { MF_STRING | MF_CHECKED } else { MF_STRING };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS as usize, w!("Settings"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, check(bulk_mode), CMD_BULK_MODE as usize, w!("Bulk mode"));
        let _ = AppendMenuW(menu, check(glass), CMD_GLASS as usize, w!("Glass mode"));
        let _ = AppendMenuW(menu, check(auto_hide), CMD_AUTO_HIDE as usize, w!("Auto-hide notch"));
        let _ = AppendMenuW(menu, check(hide_fullscreen), CMD_HIDE_FULLSCREEN as usize, w!("Hide in games && fullscreen"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let pause = if paused { w!("Resume island") } else { w!("Pause island") };
        let _ = AppendMenuW(menu, MF_STRING, CMD_PAUSE as usize, pause);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT as usize, w!("Quit Islet"));
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(
            menu,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0 as u32
    }
}

pub fn popup(hwnd: HWND, pt: POINT, items: &[(u32, &str, bool)]) -> u32 {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        for (id, label, enabled) in items {
            if *id == 0 {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            } else {
                let w = wide(label);
                let flags = if *enabled { MF_STRING } else { MF_STRING | MF_GRAYED };
                let _ = AppendMenuW(menu, flags, *id as usize, PCWSTR(w.as_ptr()));
            }
        }
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY).0, pt.x, pt.y, hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0 as u32
    }
}

/// 4x4 supersampled brushed-gold capsule icon (#F8CE5E).
fn make_icon(size: u32) -> Result<HICON> {
    let s = size as i32;
    let (bw, bh) = (size as f32 * 0.86, size as f32 * 0.44);
    let (cx, cy) = (size as f32 * 0.5, size as f32 * 0.5);
    let r = bh * 0.5;
    let coverage = |px: f32, py: f32| -> f32 {
        let mut hits = 0;
        for sy in 0..4 {
            for sx in 0..4 {
                let x = px + (sx as f32 + 0.5) / 4.0;
                let y = py + (sy as f32 + 0.5) / 4.0;
                let qx = ((x - cx).abs() - (bw * 0.5 - r)).max(0.0);
                let qy = ((y - cy).abs() - (bh * 0.5 - r)).max(0.0);
                if qx * qx + qy * qy <= r * r {
                    hits += 1;
                }
            }
        }
        hits as f32 / 16.0
    };
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: s,
                biHeight: -s,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (s * s) as usize);
        for y in 0..s {
            for x in 0..s {
                let a = (coverage(x as f32, y as f32) * 255.0).round() as u32;
                // Champagne gold #F8CE5E
                px[(y * s + x) as usize] = (a << 24) | (0xF8 << 16) | (0xCE << 8) | 0x5E;
            }
        }
        let mask = CreateBitmap(s, s, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}
