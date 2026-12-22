//! Event-driven system change alerts: volume/mute, brightness, lock keys
//! (Caps Lock, Num Lock, Win/Scroll Lock), default output device, and network.

use windows::core::{implement, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, PROPERTYKEY, WPARAM};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::*;
use windows::Win32::NetworkManagement::IpHelper::{
    CancelMibChangeNotify2, NotifyNetworkConnectivityHintChange,
};
use windows::Win32::Networking::WinSock::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::*;
use windows::Win32::System::Power::{
    RegisterPowerSettingNotification, UnregisterPowerSettingNotification, HPOWERNOTIFY,
    POWERBROADCAST_SETTING,
};
use windows::Win32::System::SystemServices::{
    GUID_CONSOLE_DISPLAY_STATE, GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL, VK_NUMLOCK, VK_SCROLL};
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, REGISTER_NOTIFICATION_FLAGS, RI_KEY_BREAK, WM_APP,
};

pub const WM_APP_SYSWATCH: u32 = WM_APP + 70;
pub const VOLUME: usize = 1;
pub const OUTPUT: usize = 2;
pub const NETWORK: usize = 3;

fn post(hwnd: isize, what: usize, lp: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_SYSWATCH, WPARAM(what), LPARAM(lp));
    }
}

pub fn pack_volume(level: f32, muted: bool) -> isize {
    (level.clamp(0.0, 1.0) * 1000.0).round() as isize | if muted { 1 << 16 } else { 0 }
}

pub fn unpack_volume(lp: isize) -> (f32, bool) {
    ((lp & 0xFFFF) as f32 / 1000.0, lp & (1 << 16) != 0)
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeCallback {
    hwnd: isize,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        if let Some(d) = unsafe { data.as_ref() } {
            post(self.hwnd, VOLUME, pack_volume(d.fMasterVolume, d.bMuted.as_bool()));
        }
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceCallback {
    hwnd: isize,
}

impl IMMNotificationClient_Impl for DeviceCallback_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _id: &PCWSTR) -> windows::core::Result<()> {
        if flow == eRender && role == eConsole {
            post(self.hwnd, OUTPUT, 0);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

pub struct AudioWatch {
    hwnd: isize,
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
    volume: Option<(IAudioEndpointVolume, IAudioEndpointVolumeCallback)>,
}

impl AudioWatch {
    pub fn start(hwnd: HWND) -> Option<AudioWatch> {
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let client: IMMNotificationClient = DeviceCallback { hwnd: hwnd.0 as isize }.into();
            enumerator.RegisterEndpointNotificationCallback(&client).ok()?;
            let mut w = AudioWatch { hwnd: hwnd.0 as isize, enumerator, client, volume: None };
            w.rebind();
            Some(w)
        }
    }

    pub fn rebind(&mut self) {
        self.unbind();
        unsafe {
            let Ok(dev) = self.enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else { return };
            let Ok(v) = dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) else { return };
            let cb: IAudioEndpointVolumeCallback = VolumeCallback { hwnd: self.hwnd }.into();
            if v.RegisterControlChangeNotify(&cb).is_ok() {
                self.volume = Some((v, cb));
            }
        }
    }

    fn unbind(&mut self) {
        if let Some((v, cb)) = self.volume.take() {
            unsafe {
                let _ = v.UnregisterControlChangeNotify(&cb);
            }
        }
    }

    pub fn output_name(&self) -> Option<String> {
        unsafe {
            let dev = self.enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let v = dev.OpenPropertyStore(STGM_READ).ok()?.GetValue(&PKEY_Device_FriendlyName).ok()?;
            let p = PropVariantToStringAlloc(&v).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        }
    }
}

impl Drop for AudioWatch {
    fn drop(&mut self) {
        self.unbind();
        unsafe {
            let _ = self.enumerator.UnregisterEndpointNotificationCallback(&self.client);
        }
    }
}

pub fn is_headphones(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["headphone", "headset", "earbud", "buds", "airpods", "earphone"].iter().any(|k| n.contains(k))
}

pub struct BrightnessWatch(Vec<HPOWERNOTIFY>);

impl BrightnessWatch {
    pub fn start(hwnd: HWND) -> Option<BrightnessWatch> {
        let mut v = Vec::new();
        for g in [GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS, GUID_CONSOLE_DISPLAY_STATE] {
            if let Ok(h) = unsafe { RegisterPowerSettingNotification(HANDLE(hwnd.0), &g, REGISTER_NOTIFICATION_FLAGS(0)) } {
                v.push(h);
            }
        }
        (!v.is_empty()).then_some(BrightnessWatch(v))
    }
}

impl Drop for BrightnessWatch {
    fn drop(&mut self) {
        for h in self.0.drain(..) {
            unsafe {
                let _ = UnregisterPowerSettingNotification(h);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayNote {
    Brightness(u8),
    State,
}

/// # Safety
/// `lp` must come from `WM_POWERBROADCAST` / `PBT_POWERSETTINGCHANGE`.
pub unsafe fn display_note(lp: LPARAM) -> Option<DisplayNote> {
    let s = (lp.0 as *const POWERBROADCAST_SETTING).as_ref()?;
    if s.PowerSetting == GUID_CONSOLE_DISPLAY_STATE {
        return Some(DisplayNote::State);
    }
    if s.PowerSetting != GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS || s.DataLength < 4 {
        return None;
    }
    let v = std::ptr::read_unaligned(s.Data.as_ptr() as *const u32);
    Some(DisplayNote::Brightness(v.min(100) as u8))
}

// ---- Lock keys (Caps Lock, Num Lock, Win/Scroll Lock) ----------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockKey {
    Caps,
    Num,
    Win,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LockKeyEvent {
    pub key: LockKey,
    pub on: bool,
}

pub struct KeyWatch;

impl KeyWatch {
    pub fn start(hwnd: HWND) -> Option<KeyWatch> {
        let dev = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
        unsafe { RegisterRawInputDevices(&[dev], std::mem::size_of::<RAWINPUTDEVICE>() as u32).ok().map(|_| KeyWatch) }
    }
}

impl Drop for KeyWatch {
    fn drop(&mut self) {
        let dev = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_REMOVE, hwndTarget: HWND::default() };
        unsafe {
            let _ = RegisterRawInputDevices(&[dev], std::mem::size_of::<RAWINPUTDEVICE>() as u32);
        }
    }
}

/// Inspects `WM_INPUT` for lock key releases only; never records normal typing.
/// Callers must pass `WM_INPUT` to `DefWindowProcW` so Windows frees the buffer.
pub fn lock_key_in(lp: LPARAM) -> Option<LockKeyEvent> {
    unsafe {
        let mut ri = RAWINPUT::default();
        let mut size = std::mem::size_of::<RAWINPUT>() as u32;
        let got = GetRawInputData(
            HRAWINPUT(lp.0 as *mut _),
            RID_INPUT,
            Some(&mut ri as *mut _ as *mut _),
            &mut size,
            std::mem::size_of::<RAWINPUTHEADER>() as u32,
        );
        if got == u32::MAX || ri.header.dwType != RIM_TYPEKEYBOARD.0 {
            return None;
        }
        let k = ri.data.keyboard;
        if k.Flags as u32 & RI_KEY_BREAK == 0 {
            return None;
        }
        let (key, vk) = match k.VKey {
            v if v == VK_CAPITAL.0 => (LockKey::Caps, VK_CAPITAL.0 as i32),
            v if v == VK_NUMLOCK.0 => (LockKey::Num, VK_NUMLOCK.0 as i32),
            v if v == VK_SCROLL.0 => (LockKey::Win, VK_SCROLL.0 as i32),
            _ => return None,
        };
        Some(LockKeyEvent { key, on: GetKeyState(vk) & 1 != 0 })
    }
}

// ---- Network ---------------------------------------------------------------

pub struct NetWatch(HANDLE);

unsafe extern "system" fn on_hint(ctx: *const core::ffi::c_void, hint: NL_NETWORK_CONNECTIVITY_HINT) {
    post(ctx as isize, NETWORK, is_online(hint.ConnectivityLevel) as isize);
}

pub fn is_online(level: NL_NETWORK_CONNECTIVITY_LEVEL_HINT) -> bool {
    level == NetworkConnectivityLevelHintInternetAccess
        || level == NetworkConnectivityLevelHintConstrainedInternetAccess
}

impl NetWatch {
    pub fn start(hwnd: HWND) -> Option<NetWatch> {
        let mut h = HANDLE::default();
        unsafe {
            NotifyNetworkConnectivityHintChange(Some(on_hint), Some(hwnd.0 as *const _), false, &mut h)
                .ok()
                .ok()?
        };
        Some(NetWatch(h))
    }
}

impl Drop for NetWatch {
    fn drop(&mut self) {
        unsafe {
            let _ = CancelMibChangeNotify2(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_round_trips() {
        assert_eq!(unpack_volume(pack_volume(0.42, false)), (0.42, false));
        assert_eq!(unpack_volume(pack_volume(1.0, true)), (1.0, true));
    }

    #[test]
    fn headphones_detected() {
        assert!(is_headphones("Headphones (WH-1000XM4)"));
        assert!(!is_headphones("Speakers (Realtek)"));
    }

    #[test]
    fn online_hint_check() {
        assert!(is_online(NetworkConnectivityLevelHintInternetAccess));
        assert!(is_online(NetworkConnectivityLevelHintConstrainedInternetAccess));
        assert!(!is_online(NetworkConnectivityLevelHintLocalAccess));
    }
}
