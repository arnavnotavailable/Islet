//! Quick system actions for the Controls view: brightness, radios (Wi-Fi,
//! Bluetooth), dark mode, screenshot, lock, sleep, settings. Volume lives in
//! `features::audio`. Everything here runs on demand; nothing is watched.

use std::sync::Mutex;
use windows::core::{w, BSTR, PCWSTR};
use windows::Win32::System::Variant::{VariantToInt32, VARIANT, VT_I4};
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Wmi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// ---- brightness -----------------------------------------------------------

fn wmi() -> Option<ISWbemServices> {
    unsafe {
        let loc: ISWbemLocator = CoCreateInstance(&SWbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let e = BSTR::new();
        loc.ConnectServer(&BSTR::from("."), &BSTR::from("root\\wmi"), &e, &e, &e, &e, 0, None).ok()
    }
}

fn first(svc: &ISWbemServices, query: &str) -> Option<ISWbemObject> {
    unsafe {
        // Not forward-only: ItemIndex needs a rewindable set.
        let set = svc.ExecQuery(&BSTR::from(query), &BSTR::from("WQL"), 0x10 /* return immediately */, None).ok()?;
        set.ItemIndex(0).ok()
    }
}

/// Built-in panel brightness through WMI (0..100).
fn wmi_get() -> Option<u8> {
    let svc = wmi()?;
    let obj = first(&svc, "SELECT CurrentBrightness FROM WmiMonitorBrightness")?;
    unsafe {
        let v = obj.Properties_().ok()?.Item(&BSTR::from("CurrentBrightness"), 0).ok()?.Value().ok()?;
        VariantToInt32(&v).ok().map(|b| b.clamp(0, 100) as u8)
    }
}

fn wmi_set(level: u8) -> bool {
    let Some(svc) = wmi() else { return false };
    let Some(obj) = first(&svc, "SELECT * FROM WmiMonitorBrightnessMethods") else { return false };
    unsafe {
        let run = || -> windows::core::Result<()> {
            let method = obj.Methods_()?.Item(&BSTR::from("WmiSetBrightness"), 0)?;
            let params = method.InParameters()?.SpawnInstance_(0)?;
            let props = params.Properties_()?;
            props.Item(&BSTR::from("Timeout"), 0)?.SetValue(&int_variant(0))?;
            props.Item(&BSTR::from("Brightness"), 0)?.SetValue(&int_variant(level as i32))?;
            obj.ExecMethod_(&BSTR::from("WmiSetBrightness"), &params, 0, None)?;
            Ok(())
        };
        run().is_ok()
    }
}

fn int_variant(v: i32) -> VARIANT {
    let mut x = VARIANT::default();
    unsafe {
        let inner = &mut *x.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = v;
    }
    x
}

/// External monitors over DDC/CI, on the monitor the island is on.
fn ddc<R>(island: HWND, f: impl Fn(HANDLE) -> Option<R>) -> Option<R> {
    unsafe {
        let mon = MonitorFromWindow(island, MONITOR_DEFAULTTOPRIMARY);
        let mut n = 0u32;
        GetNumberOfPhysicalMonitorsFromHMONITOR(mon, &mut n).ok()?;
        if n == 0 {
            return None;
        }
        let mut list = vec![PHYSICAL_MONITOR::default(); n as usize];
        GetPhysicalMonitorsFromHMONITOR(mon, &mut list).ok()?;
        let r = list.iter().find_map(|m| f(m.hPhysicalMonitor));
        let _ = DestroyPhysicalMonitors(&list);
        r
    }
}

pub fn brightness(island: HWND) -> Option<u8> {
    wmi_get().or_else(|| {
        ddc(island, |h| unsafe {
            let (mut lo, mut cur, mut hi) = (0u32, 0u32, 0u32);
            (GetMonitorBrightness(h, &mut lo, &mut cur, &mut hi) != 0 && hi > lo)
                .then(|| (((cur - lo) * 100) / (hi - lo)) as u8)
        })
    })
}

pub fn set_brightness(island: HWND, level: u8) {
    if wmi_set(level) {
        return;
    }
    let _ = ddc(island, |h| unsafe {
        let (mut lo, mut cur, mut hi) = (0u32, 0u32, 0u32);
        if GetMonitorBrightness(h, &mut lo, &mut cur, &mut hi) == 0 {
            return None;
        }
        let v = lo + (hi - lo) * level as u32 / 100;
        (SetMonitorBrightness(h, v) != 0).then_some(())
    });
}

// ---- radios -----------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Radios {
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
}

static RADIOS: Mutex<Option<Radios>> = Mutex::new(None);
pub const WM_APP_RADIOS: u32 = WM_APP + 40;

fn read_radios() -> Radios {
    let mut r = Radios::default();
    let Ok(list) = Radio::GetRadiosAsync().and_then(|op| op.join()) else { return r };
    for i in 0..list.Size().unwrap_or(0) {
        let Ok(radio) = list.GetAt(i) else { continue };
        let on = radio.State().map(|s| s == RadioState::On).unwrap_or(false);
        match radio.Kind() {
            Ok(k) if k == RadioKind::WiFi => r.wifi = Some(on),
            Ok(k) if k == RadioKind::Bluetooth => r.bluetooth = Some(on),
            _ => {}
        }
    }
    r
}

/// Reads (and optionally toggles) radios on a short-lived thread, since the
/// WinRT calls can take a moment. Posts `WM_APP_RADIOS` when done.
pub fn radios_async(hwnd: HWND, toggle: Option<RadioKind>) {
    let h = hwnd.0 as isize;
    let _ = std::thread::Builder::new().stack_size(256 * 1024).spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        if let Some(kind) = toggle {
            let _ = Radio::RequestAccessAsync().and_then(|op| op.join());
            if let Ok(list) = Radio::GetRadiosAsync().and_then(|op| op.join()) {
                for i in 0..list.Size().unwrap_or(0) {
                    let Ok(radio) = list.GetAt(i) else { continue };
                    if radio.Kind().ok() == Some(kind) {
                        let next = if radio.State().ok() == Some(RadioState::On) { RadioState::Off } else { RadioState::On };
                        let _ = radio.SetStateAsync(next).and_then(|op| op.join());
                    }
                }
            }
        }
        let r = read_radios();
        if let Ok(mut s) = RADIOS.lock() {
            *s = Some(r);
        }
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), WM_APP_RADIOS, WPARAM(0), LPARAM(0));
            CoUninitialize();
        }
    });
}

pub fn take_radios() -> Option<Radios> {
    RADIOS.lock().ok().and_then(|mut s| s.take())
}

// ---- theme, session -------------------------------------------------------

const PERSONALIZE: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");

pub fn dark_mode() -> bool {
    let mut v = 1u32;
    let mut size = 4u32;
    unsafe {
        let _ = RegGetValueW(HKEY_CURRENT_USER, PERSONALIZE, w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut _), Some(&mut size));
    }
    v == 0
}

/// Flips apps and system between light and dark, then tells running apps.
pub fn set_dark_mode(dark: bool) {
    let light: u32 = (!dark) as u32;
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PERSONALIZE, None, KEY_SET_VALUE, &mut key).is_ok() {
            let bytes = light.to_le_bytes();
            let _ = RegSetValueExW(key, w!("AppsUseLightTheme"), None, REG_DWORD, Some(&bytes));
            let _ = RegSetValueExW(key, w!("SystemUsesLightTheme"), None, REG_DWORD, Some(&bytes));
            let _ = RegCloseKey(key);
        }
        let topic = crate::sys::wide("ImmersiveColorSet");
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(topic.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            200,
            None,
        );
    }
}

pub fn lock() {
    unsafe {
        let _ = LockWorkStation();
    }
}

pub fn sleep() {
    unsafe {
        let _ = SetSuspendState(false, false, false);
    }
}

pub fn screenshot() {
    crate::sys::open_uri("ms-screenclip:");
}

pub fn settings() {
    crate::sys::open_uri("ms-settings:");
}

