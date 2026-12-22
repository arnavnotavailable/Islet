//! The notch window: creation, monitor placement, and hit-test region.
//!
//! Fixed-size canvas sized for Bulk ON (680x292) + EAR=12 + spring overshoot
//! + optical blur halo without clipping.

use crate::core::config::{Config, MonitorChoice, TopTaskbar};
use crate::render::shape;
use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("IsletNotchV2");

/// Logical canvas dimensions matching `port/draft.html` and `port/PLAN.md`.
pub const CANVAS_W: f32 = 760.0;
pub const CANVAS_H: f32 = 380.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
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
        MonitorChoice::Index(i) => list.0.get(i.saturating_sub(1) as usize).copied().or_else(primary),
        MonitorChoice::Primary => primary(),
    }
    .or_else(|| list.0.first().copied())
}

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

/// Cross-process click-through region tracking the notch body + optional hover zone.
pub fn set_region(hwnd: HWND, p: &Placement, body: (f32, f32), zone: Option<(f32, f32)>) {
    let s = p.scale;
    let cx = p.w as f32 * 0.5;
    let (bw, bh) = body;
    let l = (cx - bw * s * 0.5).floor() as i32;
    let r = (cx + bw * s * 0.5).ceil() as i32;
    let b = (bh * s).ceil() as i32 + 2;
    let ear = (shape::EAR * s).ceil() as i32;
    unsafe {
        let rgn = CreateRectRgn(l - ear - 2, 0, r + ear + 3, b + 2);
        if let Some((zw, zh)) = zone {
            let zl = (cx - zw * s * 0.5).floor() as i32;
            let zr = (cx + zw * s * 0.5).ceil() as i32;
            let z = CreateRectRgn(zl, 0, zr, (zh * s).ceil() as i32);
            CombineRgn(Some(rgn), Some(rgn), Some(z), RGN_OR);
            let _ = DeleteObject(z.into());
        }
        // On success the OS takes ownership of `rgn`.
        if SetWindowRgn(hwnd, Some(rgn), false) == 0 {
            let _ = DeleteObject(rgn.into());
        }
    }
}

pub fn raise(hwnd: HWND) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
    }
}
