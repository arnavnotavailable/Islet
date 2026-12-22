//! Small Win32 helpers shared across modules.

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Debug-only logging. Compiles to nothing in release builds.
#[macro_export]
macro_rules! log {
    ($($t:tt)*) => {{
        #[cfg(debug_assertions)]
        { eprintln!("[islet] {}", format_args!($($t)*)); }
    }};
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn qpc() -> i64 {
    let mut t = 0;
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
    }
    t
}

pub fn qpc_freq() -> f64 {
    let mut f = 0;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut f);
    }
    f.max(1) as f64
}

/// Windows "Animation effects" setting (Settings -> Accessibility -> Visual effects).
pub fn system_animations_enabled() -> bool {
    let mut on = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut BOOL as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    on.as_bool()
}

/// Display refresh period in ms (rounded down, at least 4).
pub fn frame_period_ms() -> u32 {
    let mut info = DWM_TIMING_INFO { cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
    let hz = unsafe {
        if DwmGetCompositionTimingInfo(HWND::default(), &mut info).is_ok() && info.rateRefresh.uiDenominator != 0 {
            info.rateRefresh.uiNumerator as f64 / info.rateRefresh.uiDenominator as f64
        } else {
            60.0
        }
    };
    ((1000.0 / hz.clamp(30.0, 240.0)) as u32).max(4)
}

/// DWM's refresh counter and the QPC time of the frame it will show next.
pub fn vblank() -> Option<(u64, i64)> {
    let mut info = DWM_TIMING_INFO { cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info).ok()? };
    (info.qpcRefreshPeriod > 0).then(|| (info.cRefresh, (info.qpcVBlank + info.qpcRefreshPeriod) as i64))
}

pub fn exe_path() -> String {
    let mut buf = [0u16; 1024];
    let n = unsafe { GetModuleFileNameW(None, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Islet");

/// Adds or removes our own `HKCU\...\Run` entry. Never touches other values.
pub fn set_autostart(on: bool) {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, KEY_SET_VALUE | KEY_QUERY_VALUE, &mut key).is_err() {
            return;
        }
        if on {
            let cmd = wide(&format!("\"{}\"", exe_path()));
            let bytes = std::slice::from_raw_parts(cmd.as_ptr() as *const u8, cmd.len() * 2);
            let _ = RegSetValueExW(key, RUN_VALUE, None, REG_SZ, Some(bytes));
        } else {
            let _ = RegDeleteValueW(key, RUN_VALUE);
        }
        let _ = RegCloseKey(key);
    }
}

/// Current local time and date, formatted for the user's locale.
pub fn clock_strings() -> (String, String) {
    let mut t = [0u16; 64];
    let mut d = [0u16; 96];
    unsafe {
        let n = GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, None, PCWSTR::null(), Some(&mut t));
        let m = GetDateFormatEx(PCWSTR::null(), ENUM_DATE_FORMATS_FLAGS(0), None, w!("dddd, d MMMM"), Some(&mut d), PCWSTR::null());
        let ts = String::from_utf16_lossy(&t[..(n.max(1) - 1) as usize]);
        let ds = String::from_utf16_lossy(&d[..(m.max(1) - 1) as usize]);
        (ts, ds)
    }
}

/// Milliseconds until the next wall-clock minute, plus a small margin.
pub fn ms_to_next_minute() -> u32 {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let into = st.wSecond as u32 * 1000 + st.wMilliseconds as u32;
    60_000 - into.min(59_999) + 30
}

/// Opens a URI or path with its default handler (e.g. `ms-settings:batterysaver`).
pub fn open_uri(uri: &str) {
    let w = wide(uri);
    unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(None, w!("open"), PCWSTR(w.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

/// Whether a key (virtual-key code) is held right now.
pub fn key_down(vk: i32) -> bool {
    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(vk) < 0 }
}

pub fn fatal(msg: &str) {
    let text = wide(msg);
    unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), w!("Islet"), MB_OK | MB_ICONERROR);
    }
}

/// Asks Windows to trim transient startup/init pages from our working set.
pub fn trim_working_set() {
    unsafe {
        let proc = windows::Win32::System::Threading::GetCurrentProcess();
        let _ = windows::Win32::System::Memory::SetProcessWorkingSetSizeEx(
            proc,
            usize::MAX,
            usize::MAX,
            windows::Win32::System::Memory::SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        );
    }
}
