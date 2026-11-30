//! Core Audio helpers: output level meter, master volume, and the output
//! device list / switcher. Everything here is created on demand and dropped
//! when the view that needed it closes.

use windows::core::Result;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::*;

fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn default_render() -> Result<IMMDevice> {
    unsafe { enumerator()?.GetDefaultAudioEndpoint(eRender, eConsole) }
}

/// Peak meter on the default output. Cheap: reads a value the audio engine
/// already computes; no capture, no FFT.
pub fn meter() -> Option<IAudioMeterInformation> {
    unsafe { default_render().ok()?.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None).ok() }
}

pub fn peak(m: &IAudioMeterInformation) -> f32 {
    unsafe { m.GetPeakValue().unwrap_or(0.0) }
}

/// Nudges the master volume by `delta` (0..1 scale). Returns the new level.
pub fn volume_step(delta: f32) -> Option<f32> {
    unsafe {
        let v: IAudioEndpointVolume = default_render().ok()?.Activate(CLSCTX_ALL, None).ok()?;
        let cur = v.GetMasterVolumeLevelScalar().ok()?;
        let next = (cur + delta).clamp(0.0, 1.0);
        if next > 0.0 {
            let _ = v.SetMute(false, std::ptr::null());
        }
        v.SetMasterVolumeLevelScalar(next, std::ptr::null()).ok()?;
        Some(next)
    }
}

fn endpoint_volume() -> Option<IAudioEndpointVolume> {
    unsafe { default_render().ok()?.Activate(CLSCTX_ALL, None).ok() }
}

/// Master volume (0..1) and mute state of the default output.
pub fn volume() -> Option<(f32, bool)> {
    let v = endpoint_volume()?;
    unsafe { Some((v.GetMasterVolumeLevelScalar().ok()?, v.GetMute().ok()?.as_bool())) }
}

pub fn set_volume(level: f32) {
    if let Some(v) = endpoint_volume() {
        unsafe {
            let _ = v.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null());
            if level > 0.0 {
                let _ = v.SetMute(false, std::ptr::null());
            }
        }
    }
}

pub fn toggle_mute() {
    if let Some(v) = endpoint_volume() {
        unsafe {
            if let Ok(m) = v.GetMute() {
                let _ = v.SetMute(!m.as_bool(), std::ptr::null());
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub default: bool,
}

unsafe fn pwstr_take(p: windows::core::PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const _));
    s
}

/// Active output devices, default first.
pub fn render_devices() -> Vec<Device> {
    let mut out = Vec::new();
    unsafe {
        let Ok(e) = enumerator() else { return out };
        let default_id = e.GetDefaultAudioEndpoint(eRender, eConsole).and_then(|d| d.GetId()).map(|p| pwstr_take(p)).unwrap_or_default();
        let Ok(col) = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else { return out };
        for i in 0..col.GetCount().unwrap_or(0) {
            let Ok(d) = col.Item(i) else { continue };
            let id = d.GetId().map(|p| pwstr_take(p)).unwrap_or_default();
            let name = d
                .OpenPropertyStore(STGM_READ)
                .and_then(|ps| ps.GetValue(&PKEY_Device_FriendlyName))
                .and_then(|v| PropVariantToStringAlloc(&v))
                .map(|p| pwstr_take(p))
                .unwrap_or_else(|_| "Unknown device".into());
            out.push(Device { default: id == default_id, id, name });
        }
    }
    out.sort_by_key(|d| !d.default);
    out
}

/// `IPolicyConfig`: the undocumented interface Windows' own sound settings
/// use to change the default endpoint. Stable since Windows 7; it is the only
/// way to switch the default output from an app.
#[allow(non_snake_case)]
mod policy {
    use windows::core::{GUID, HRESULT, PCWSTR};
    use windows::Win32::Media::Audio::{eCommunications, eConsole, eMultimedia, ERole};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    #[windows_core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    unsafe trait IPolicyConfig: windows_core::IUnknown {
        fn GetMixFormat(&self) -> HRESULT;
        fn GetDeviceFormat(&self) -> HRESULT;
        fn ResetDeviceFormat(&self) -> HRESULT;
        fn SetDeviceFormat(&self) -> HRESULT;
        fn GetProcessingPeriod(&self) -> HRESULT;
        fn SetProcessingPeriod(&self) -> HRESULT;
        fn GetShareMode(&self) -> HRESULT;
        fn SetShareMode(&self) -> HRESULT;
        fn GetPropertyValue(&self) -> HRESULT;
        fn SetPropertyValue(&self) -> HRESULT;
        fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
    }

    const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

    pub fn set_default(id: &[u16]) -> bool {
        unsafe {
            let Ok(pc) = CoCreateInstance::<_, IPolicyConfig>(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL) else {
                return false;
            };
            let mut ok = true;
            for role in [eConsole, eMultimedia, eCommunications] {
                ok &= pc.SetDefaultEndpoint(PCWSTR(id.as_ptr()), role).is_ok();
            }
            ok
        }
    }
}

/// Makes `id` the default output for all roles. Returns false on failure.
pub fn set_default(id: &str) -> bool {
    policy::set_default(&crate::sys::wide(id))
}