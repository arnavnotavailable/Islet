//! The notch window: creation, monitor placement, and hit-test region.
//!
//! The window is a fixed-size canvas big enough for the largest expanded
//! state, flush with the top of the chosen monitor. Clicks outside the visible
//! notch must reach the windows underneath (other processes), which
//! `HTTRANSPARENT` cannot do, so the hit area is a window region that tracks
//! the notch shape (plus the invisible hover zone while at rest).

use crate::core::config::{Config, MonitorChoice, TopTaskbar};
use crate::render::shape;
use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("IsletNotch");

/// Canvas size in logical pixels: widest body (the 580 px Quick Share card)
/// + ears + AA margin.
pub const CANVAS_W: f32 = 620.0;
/// Tallest page (172) + slide-out tabs (44) + room for the spring's overshoot.
pub const CANVAS_H: f32 = 250.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    /// Physical canvas size.
    pub w: u32,
    pub h: u32,
    /// DPI / 96.
    pub scale: f32,
}

pub fn create(wndproc: WNDPROC) -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: wndproc,
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            w!("Islet"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

struct MonitorList(Vec<(HMONITOR, MONITORINFO)>);

unsafe extern "system" fn enum_proc(hmon: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let list = &mut *(data.0 as *mut MonitorList);
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetMonitorInfoW(hmon, &mut mi).as_bool() {
        list.0.push((hmon, mi));
    }
    BOOL(1)
}

fn pick_monitor(choice: MonitorChoice) -> Option<(HMONITOR, MONITORINFO)> {
    let mut list = MonitorList(Vec::new());
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(enum_proc), LPARAM(&mut list as *mut _ as isize));
    }
    let primary = || list.0.iter().find(|(_, mi)| mi.dwFlags & MONITORINFOF_PRIMARY != 0).copied();
    match choice {
        MonitorChoice::Index(i) => list.0.get(i as usize - 1).copied().or_else(primary),
        MonitorChoice::Primary => primary(),
    }
    .or_else(|| list.0.first().copied())
}

/// Height of a top-docked taskbar on this monitor, if any.
fn top_taskbar_height(mon: &RECT) -> i32 {
    unsafe {
        let mut abd = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, ..Default::default() };
        if SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) == 0 {
            return 0;
        }
        let r = abd.rc;
        let on_this = r.left < mon.right && r.right > mon.left && r.top <= mon.top + 2;
        if abd.uEdge == ABE_TOP && on_this {
            (r.bottom - mon.top).max(0)
        } else {
            0
        }
    }
}

pub fn compute_placement(cfg: &Config) -> Placement {
    let (hmon, mi) = match pick_monitor(cfg.monitor) {
        Some(m) => m,
        None => {
            return Placement { x: 0, y: 0, w: CANVAS_W as u32, h: CANVAS_H as u32, scale: 1.0 };
        }
    };
    let (mut dx, mut dy) = (96u32, 96u32);
    unsafe {
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    }
    let scale = dx.max(96) as f32 / 96.0;
    let w = (CANVAS_W * scale).ceil() as u32;
    let h = (CANVAS_H * scale).ceil() as u32;
    let m = mi.rcMonitor;
    let x = m.left + ((m.right - m.left) - w as i32) / 2;
    let y = m.top
        + match cfg.top_taskbar {
            TopTaskbar::Below => top_taskbar_height(&m),
            TopTaskbar::Overlay => 0,
        };
    Placement { x, y, w, h, scale }
}

pub fn apply_placement(hwnd: HWND, p: &Placement) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            p.x,
            p.y,
            p.w as i32,
            p.h as i32,
            SWP_NOACTIVATE | SWP_NOREDRAW,
        );
    }
}

/// Sets the hit-test region to the notch body of size `body` (logical px),
/// unioned with an invisible hover zone when `zone` is given.
pub fn set_region(hwnd: HWND, p: &Placement, body: (f32, f32), zone: Option<(f32, f32)>) {
    let s = p.scale;
    let cx = p.w as f32 * 0.5;
    let (bw, bh) = body;
    let l = (cx - bw * s * 0.5).floor() as i32;
    let r = (cx + bw * s * 0.5).ceil() as i32;
    let b = (bh * s).ceil() as i32 + 1;
    let ear = (shape::EAR * s).ceil() as i32;
    unsafe {
        // A plain rectangle with a small margin: a rounded region would clip
        // the antialiased edge of the outline and make it look jagged.
        let rgn = CreateRectRgn(l - ear - 2, 0, r + ear + 3, b + 2);
        if let Some((zw, zh)) = zone {
            let zl = (cx - zw * s * 0.5).floor() as i32;
            let zr = (cx + zw * s * 0.5).ceil() as i32;
            let z = CreateRectRgn(zl, 0, zr, (zh * s).ceil() as i32);
            CombineRgn(Some(rgn), Some(rgn), Some(z), RGN_OR);
            let _ = DeleteObject(z.into());
        }
        // On success the system owns the region.
        if SetWindowRgn(hwnd, Some(rgn), false) == 0 {
            let _ = DeleteObject(rgn.into());
        }
    }
}

/// Puts the notch back on top of the topmost band (other topmost windows,
/// like the taskbar, can end up above it when they're activated).
pub fn raise(hwnd: HWND) {
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
    }
}
