//! Live Windows notification hook that works **unpackaged** (portable `.exe`)
//! via Windows UI Automation (`IUIAutomation` + `IUIAutomation5`) AND also
//! supports the official packaged `UserNotificationListener` with live
//! `NotificationChanged` subscription when running with MSIX identity.
//!
//! Unpackaged path (zero MSIX required):
//! - Dedicated MTA COM worker thread (`islet-notif`) sleeps idle until Windows
//!   raises `UIA_Window_WindowOpenedEventId` or `UIA_NotificationEventId` from
//!   a shell toast host (`ShellExperienceHost.exe`, `explorer.exe`,
//!   `ShellHost.exe`, `NotificationCenterUI.exe`).
//! - Extracts `(app, title, body)` from the toast's UIA element tree
//!   (`AppNameText` / `TitleText` / `MessageText` / `NormalToastView` /
//!   `FlexibleNormalToastView`) or UIA notification announcement string.
//! - Suppresses the native Windows corner toast (`ShowWindowAsync(SW_HIDE)`)
//!   when the Notifications hook is enabled so notifications appear inside
//!   Islet instead (while still kept in Windows Notification Center history).
//! - Deduplicates bursts within 4 seconds so dual events never double-pop.

use crate::features::media::Art;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::core::{implement, w, Interface, Ref, Result, BSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, APPMODEL_ERROR_NO_PACKAGE, ERROR_INSUFFICIENT_BUFFER, HWND, LPARAM, RECT, SIZE,
    WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetMonitorInfoW, GetObjectW, MonitorFromWindow, ReleaseDC,
    BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation5, IUIAutomationElement,
    IUIAutomationEventHandler, IUIAutomationEventHandler_Impl,
    IUIAutomationNotificationEventHandler, IUIAutomationNotificationEventHandler_Impl,
    NotificationKind, NotificationProcessing, TreeScope_Descendants, TreeScope_Subtree,
    UIA_ControlTypePropertyId, UIA_TextControlTypeId, UIA_Window_WindowOpenedEventId,
    UIA_EVENT_ID,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItemImageFactory,
    SHCreateItemFromParsingName, SHGetKnownFolderItem, SHQueryUserNotificationState,
    KF_FLAG_DEFAULT, QUNS_ACCEPTS_NOTIFICATIONS, SIGDN_NORMALDISPLAY, SIIGBF_BIGGERSIZEOK,
    SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW,
    SetForegroundWindow, ShowWindow, ShowWindowAsync, GA_ROOT, SW_HIDE, SW_RESTORE, WM_APP,
};

pub const WM_APP_NOTIF: u32 = WM_APP + 84;

const DEDUP_WINDOW: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotifStatus {
    Active,
    ActiveUia,
    Disabled,
    Unavailable,
}

#[derive(Clone, Debug)]
pub struct NotifItem {
    pub id: String,
    pub app: String,
    pub title: String,
    pub body: String,
    pub icon: Option<Arc<Art>>,
    pub can_reply: bool,
    pub source_connector: Option<String>,
}

pub fn is_packaged() -> bool {
    let mut len = 0u32;
    let err = unsafe { GetCurrentPackageFullName(&mut len, Some(PWSTR::null())) };
    err != APPMODEL_ERROR_NO_PACKAGE && (err == ERROR_INSUFFICIENT_BUFFER || len > 0)
}

pub fn accepts_notifications() -> bool {
    unsafe {
        match SHQueryUserNotificationState() {
            Ok(state) => state == QUNS_ACCEPTS_NOTIFICATIONS,
            Err(_) => true,
        }
    }
}

struct DedupCache {
    recent: Vec<(String, Instant)>,
    next_id: u64,
}

impl DedupCache {
    fn new() -> Self {
        DedupCache { recent: Vec::new(), next_id: 1 }
    }

    fn accept(&mut self, app: &str, title: &str, body: &str, now: Instant) -> Option<String> {
        self.recent.retain(|(_, t)| now.saturating_duration_since(*t) < DEDUP_WINDOW);
        let key = format!(
            "{}|{}|{}",
            app.trim().to_ascii_lowercase(),
            title.trim().to_ascii_lowercase(),
            body.trim().to_ascii_lowercase()
        );
        if key == "||" || self.recent.iter().any(|(k, _)| k == &key) {
            return None;
        }
        self.recent.push((key, now));
        let id = format!("win-{}", self.next_id);
        self.next_id += 1;
        Some(id)
    }
}

struct SharedState {
    hwnd: isize,
    enabled: Arc<AtomicBool>,
    queue: Arc<Mutex<VecDeque<NotifItem>>>,
    dedup: Arc<Mutex<DedupCache>>,
    pid_cache: Arc<Mutex<HashMap<u32, bool>>>,
}

impl SharedState {
    fn emit(&self, app: String, title: String, body: String, explicit_icon: Option<Arc<Art>>) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        let app = if app.trim().is_empty() { "Notification".to_string() } else { app.trim().to_string() };
        let title = title.trim().to_string();
        let body = body.trim().to_string();
        if title.is_empty() && body.is_empty() {
            return;
        }
        let Some(id) = self.dedup.lock().ok().and_then(|mut d| d.accept(&app, &title, &body, Instant::now())) else {
            return;
        };
        let icon = explicit_icon.or_else(|| resolve_app_icon(&app));
        if let Ok(mut q) = self.queue.lock() {
            q.push_back(NotifItem {
                id,
                app,
                title,
                body,
                icon,
                can_reply: false,
                source_connector: None,
            });
        }
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_APP_NOTIF, WPARAM(0), LPARAM(0));
        }
    }

    fn is_toast_host_pid(&self, pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        if let Ok(cache) = self.pid_cache.lock() {
            if let Some(&v) = cache.get(&pid) {
                return v;
            }
        }
        let ok = process_exe_name(pid).is_some_and(|n| is_toast_host_exe(&n));
        if let Ok(mut cache) = self.pid_cache.lock() {
            if cache.len() > 256 {
                cache.clear();
            }
            cache.insert(pid, ok);
        }
        ok
    }
}

pub struct Notifications {
    base_status: NotifStatus,
    enabled: Arc<AtomicBool>,
    queue: Arc<Mutex<VecDeque<NotifItem>>>,
    stop: Arc<AtomicBool>,
    hwnd: isize,
}

impl Notifications {
    pub fn start(hwnd: HWND, initially_enabled: bool) -> Self {
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let enabled = Arc::new(AtomicBool::new(initially_enabled));
        let stop = Arc::new(AtomicBool::new(false));
        let dedup = Arc::new(Mutex::new(DedupCache::new()));
        let pid_cache = Arc::new(Mutex::new(HashMap::new()));
        let h = hwnd.0 as isize;

        let shared = Arc::new(SharedState {
            hwnd: h,
            enabled: enabled.clone(),
            queue: queue.clone(),
            dedup,
            pid_cache,
        });

        let base_status = if is_packaged() {
            let sh = shared.clone();
            let st = stop.clone();
            let _ = std::thread::Builder::new()
                .name("islet-notif-pkg".into())
                .stack_size(256 * 1024)
                .spawn(move || run_packaged_listener(sh, st));
            NotifStatus::Active
        } else {
            let ready = Arc::new(Mutex::new(None::<bool>));
            let ready2 = ready.clone();
            let sh = shared.clone();
            let st = stop.clone();
            let _ = std::thread::Builder::new()
                .name("islet-notif-uia".into())
                .stack_size(384 * 1024)
                .spawn(move || run_uia_listener(sh, st, ready2));
            // Wait briefly (up to 150ms) for CUIAutomation init confirmation.
            let t0 = Instant::now();
            let mut ok = true;
            while t0.elapsed() < Duration::from_millis(150) {
                if let Ok(g) = ready.lock() {
                    if let Some(v) = *g {
                        ok = v;
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            if ok { NotifStatus::ActiveUia } else { NotifStatus::Unavailable }
        };

        Notifications { base_status, enabled, queue, stop, hwnd: h }
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::SeqCst);
    }

    pub fn status(&self) -> NotifStatus {
        if !self.enabled.load(Ordering::Relaxed) {
            return NotifStatus::Disabled;
        }
        self.base_status
    }

    pub fn push(&self, item: NotifItem) {
        if let Ok(mut q) = self.queue.lock() {
            q.push_back(item);
        }
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_APP_NOTIF, WPARAM(0), LPARAM(0));
        }
    }

    /// Resolves the app icon off the UI thread and delivers a notification item via `WM_APP_NOTIF`.
    pub fn push_async(&self, id: String, app: String, title: String, body: String, source_connector: Option<String>) {
        if let Some(cached) = cached_app_icon(&app) {
            self.push(NotifItem { id, app, title, body, icon: cached, can_reply: false, source_connector });
            return;
        }
        let queue = self.queue.clone();
        let hwnd = self.hwnd;
        let _ = std::thread::Builder::new()
            .name("islet-notif-icon".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let icon = resolve_app_icon(&app);
                if let Ok(mut q) = queue.lock() {
                    q.push_back(NotifItem { id, app, title, body, icon, can_reply: false, source_connector });
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_NOTIF, WPARAM(0), LPARAM(0));
                }
            });
    }

    pub fn take_all(&self) -> Vec<NotifItem> {
        self.queue.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default()
    }
}

impl Drop for Notifications {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Best-effort focus of a visible desktop window whose title or executable matches `app_name`
/// (used when clicking `Open` on a Windows notification pill).
pub fn focus_app_window(app_name: &str) -> bool {
    let needle = app_name.trim().to_ascii_lowercase();
    if needle.is_empty() || needle == "notification" {
        return false;
    }
    struct Search {
        needle: String,
        found: HWND,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lp: LPARAM) -> windows::core::BOOL {
        let s = &mut *(lp.0 as *mut Search);
        if !IsWindowVisible(hwnd).as_bool() {
            return windows::core::BOOL(1);
        }
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(hwnd, &mut buf) as usize;
        if n > 0 {
            let title = String::from_utf16_lossy(&buf[..n]).to_ascii_lowercase();
            if title.contains(&s.needle) {
                s.found = hwnd;
                return windows::core::BOOL(0);
            }
        }
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if let Some(exe) = process_exe_name(pid) {
            let stem = exe.trim_end_matches(".exe").to_ascii_lowercase();
            if !stem.is_empty() && (stem == s.needle || s.needle.contains(&stem) || stem.contains(&s.needle)) {
                s.found = hwnd;
                return windows::core::BOOL(0);
            }
        }
        windows::core::BOOL(1)
    }

    let mut search = Search { needle, found: HWND::default() };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut search as *mut _ as isize));
        if !search.found.is_invalid() {
            if IsIconic(search.found).as_bool() {
                let _ = ShowWindow(search.found, SW_RESTORE);
            }
            let _ = SetForegroundWindow(search.found);
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Unpackaged UI Automation toast listener (Windows 10 & Windows 11)
// ---------------------------------------------------------------------------

#[implement(IUIAutomationEventHandler)]
struct ToastWindowHandler {
    uia: IUIAutomation,
    shared: Arc<SharedState>,
}

impl IUIAutomationEventHandler_Impl for ToastWindowHandler_Impl {
    fn HandleAutomationEvent(
        &self,
        sender: Ref<IUIAutomationElement>,
        eventid: UIA_EVENT_ID,
    ) -> Result<()> {
        if eventid != UIA_Window_WindowOpenedEventId || !self.shared.enabled.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(el) = sender.as_ref() else { return Ok(()) };
        let pid = unsafe { el.CurrentProcessId().unwrap_or(0) } as u32;
        if !self.shared.is_toast_host_pid(pid) {
            return Ok(());
        }

        let aid = unsafe { el.CurrentAutomationId().map(|b| b.to_string()).unwrap_or_default() };
        let name = unsafe { el.CurrentName().map(|b| b.to_string()).unwrap_or_default() };
        let cls = unsafe { el.CurrentClassName().map(|b| b.to_string()).unwrap_or_default() };

        let dedicated_host = process_exe_name(pid).is_some_and(|n| is_dedicated_toast_host_exe(&n));
        if !looks_like_toast_container(&aid, &name, &cls, dedicated_host) {
            return Ok(());
        }

        // XAML text bindings sometimes finish populating ~15-30ms after WindowOpened.
        let mut parsed = extract_uia_toast(&self.uia, el);
        if parsed.is_none() {
            std::thread::sleep(Duration::from_millis(30));
            parsed = extract_uia_toast(&self.uia, el);
        }

        let Some((app, title, body)) = parsed else { return Ok(()) };

        // Suppress the native Windows corner popup so the notification shows in Islet instead.
        let raw_hwnd = unsafe { el.CurrentNativeWindowHandle().unwrap_or_default() };
        if let Some(toast_hwnd) = resolve_toast_hwnd(raw_hwnd, pid) {
            unsafe {
                let _ = ShowWindowAsync(toast_hwnd, SW_HIDE);
            }
        } else {
            hide_visible_toast_popup();
        }

        self.shared.emit(app, title, body, None);
        Ok(())
    }
}

#[implement(IUIAutomationNotificationEventHandler)]
struct ToastNotifHandler {
    uia: IUIAutomation,
    shared: Arc<SharedState>,
}

impl IUIAutomationNotificationEventHandler_Impl for ToastNotifHandler_Impl {
    fn HandleNotificationEvent(
        &self,
        sender: Ref<IUIAutomationElement>,
        _kind: NotificationKind,
        _processing: NotificationProcessing,
        displaystring: &BSTR,
        _activityid: &BSTR,
    ) -> Result<()> {
        if !self.shared.enabled.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(el) = sender.as_ref() else { return Ok(()) };
        let pid = unsafe { el.CurrentProcessId().unwrap_or(0) } as u32;
        if !self.shared.is_toast_host_pid(pid) {
            return Ok(());
        }
        let text = displaystring.to_string();
        let parsed = parse_uia_notification_string(&text)
            .or_else(|| extract_from_element_or_ancestors(&self.uia, el));
        let Some((app, title, body)) = parsed else {
            return Ok(());
        };
        let raw_hwnd = find_hwnd_in_ancestors(&self.uia, el);
        if let Some(toast_hwnd) = resolve_toast_hwnd(raw_hwnd, pid) {
            unsafe {
                let _ = ShowWindowAsync(toast_hwnd, SW_HIDE);
            }
        } else {
            hide_visible_toast_popup();
        }
        self.shared.emit(app, title, body, None);
        Ok(())
    }
}

fn run_uia_listener(shared: Arc<SharedState>, stop: Arc<AtomicBool>, ready: Arc<Mutex<Option<bool>>>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let uia: Result<IUIAutomation> = unsafe {
        CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
            .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
    };
    let Ok(uia) = uia else {
        if let Ok(mut g) = ready.lock() {
            *g = Some(false);
        }
        unsafe { CoUninitialize() };
        return;
    };

    let Ok(root) = (unsafe { uia.GetRootElement() }) else {
        if let Ok(mut g) = ready.lock() {
            *g = Some(false);
        }
        unsafe { CoUninitialize() };
        return;
    };

    let win_handler: IUIAutomationEventHandler = ToastWindowHandler {
        uia: uia.clone(),
        shared: shared.clone(),
    }
    .into();
    let added_win = unsafe {
        uia.AddAutomationEventHandler(
            UIA_Window_WindowOpenedEventId,
            &root,
            TreeScope_Subtree,
            None,
            &win_handler,
        )
        .is_ok()
    };

    let mut _notif_handler: Option<IUIAutomationNotificationEventHandler> = None;
    let mut added_notif = false;
    if let Ok(uia5) = uia.cast::<IUIAutomation5>() {
        let nh: IUIAutomationNotificationEventHandler = ToastNotifHandler {
            uia: uia.clone(),
            shared: shared.clone(),
        }
        .into();
        if unsafe { uia5.AddNotificationEventHandler(&root, TreeScope_Subtree, None, &nh).is_ok() } {
            _notif_handler = Some(nh);
            added_notif = true;
        }
    }

    if let Ok(mut g) = ready.lock() {
        *g = Some(added_win || added_notif);
    }
    if !added_win && !added_notif {
        unsafe { CoUninitialize() };
        return;
    }

    // Keep COM apartment + handlers alive until app exit (zero CPU while parked).
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(500));
    }

    unsafe {
        let _ = uia.RemoveAllEventHandlers();
        CoUninitialize();
    }
}

fn extract_from_element_or_ancestors(
    uia: &IUIAutomation,
    el: &IUIAutomationElement,
) -> Option<(String, String, String)> {
    if let Some(res) = extract_uia_toast(uia, el) {
        return Some(res);
    }
    let walker = unsafe { uia.ControlViewWalker().ok()? };
    let mut cur = el.clone();
    for _ in 0..4 {
        let Ok(parent) = (unsafe { walker.GetParentElement(&cur) }) else { break };
        if let Some(res) = extract_uia_toast(uia, &parent) {
            return Some(res);
        }
        cur = parent;
    }
    None
}

fn find_hwnd_in_ancestors(uia: &IUIAutomation, el: &IUIAutomationElement) -> HWND {
    if let Ok(h) = unsafe { el.CurrentNativeWindowHandle() } {
        if !h.is_invalid() {
            return h;
        }
    }
    let Ok(walker) = (unsafe { uia.ControlViewWalker() }) else {
        return HWND::default();
    };
    let mut cur = el.clone();
    for _ in 0..5 {
        let Ok(parent) = (unsafe { walker.GetParentElement(&cur) }) else { break };
        if let Ok(h) = unsafe { parent.CurrentNativeWindowHandle() } {
            if !h.is_invalid() {
                return h;
            }
        }
        cur = parent;
    }
    HWND::default()
}

fn extract_uia_toast(uia: &IUIAutomation, root: &IUIAutomationElement) -> Option<(String, String, String)> {
    let text_var = VARIANT::from(UIA_TextControlTypeId.0);
    let cond = unsafe { uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &text_var).ok()? };
    let arr = unsafe { root.FindAll(TreeScope_Descendants, &cond).ok()? };
    let len = unsafe { arr.Length().unwrap_or(0) };
    if len <= 0 {
        return None;
    }

    let mut app = String::new();
    let mut title = String::new();
    let mut body = String::new();
    let mut fallback: Vec<String> = Vec::new();
    let mut saw_toast_marker = false;

    let root_aid = unsafe { root.CurrentAutomationId().map(|b| b.to_string()).unwrap_or_default() };
    let root_cls = unsafe { root.CurrentClassName().map(|b| b.to_string()).unwrap_or_default() };
    if root_aid.contains("Toast") || root_cls.contains("Toast") {
        saw_toast_marker = true;
    }

    for i in 0..len.min(24) {
        let Ok(item) = (unsafe { arr.GetElement(i) }) else { continue };
        let aid = unsafe { item.CurrentAutomationId().map(|b| b.to_string()).unwrap_or_default() };
        let txt = unsafe { item.CurrentName().map(|b| b.to_string()).unwrap_or_default() };
        let txt = txt.trim().to_string();
        if txt.is_empty() || is_chrome_boilerplate(&txt) {
            continue;
        }
        match aid.as_str() {
            "AppNameText" | "AppName" | "AttributionText" => {
                saw_toast_marker = true;
                if app.is_empty() {
                    app = txt;
                }
            }
            "TitleText" | "HeaderText" => {
                saw_toast_marker = true;
                if title.is_empty() {
                    title = txt;
                }
            }
            "MessageText" | "BodyText" | "BodyText1" | "BodyText2" => {
                saw_toast_marker = true;
                if body.is_empty() {
                    body = txt;
                } else if body.len() < 120 {
                    body.push(' ');
                    body.push_str(&txt);
                }
            }
            _ => {
                if !fallback.contains(&txt) {
                    fallback.push(txt);
                }
            }
        }
    }

    // Also allow classic `"New notification"` CoreWindows or trees containing a NormalToastView /
    // FlexibleNormalToastView descendant even when inner Text nodes lack AutomationIds.
    let root_name = unsafe { root.CurrentName().map(|b| b.to_string()).unwrap_or_default() };
    if !saw_toast_marker
        && !root_name.to_ascii_lowercase().contains("notification")
        && has_toast_view_descendant(uia, root)
    {
        saw_toast_marker = true;
    }
    if !saw_toast_marker && !root_name.to_ascii_lowercase().contains("notification") {
        return None;
    }

    if title.is_empty() && body.is_empty() {
        let mut iter = fallback.into_iter();
        if app.is_empty() {
            if let Some(first) = iter.next() {
                if let Some(second) = iter.next() {
                    app = first;
                    title = second;
                    body = iter.next().unwrap_or_default();
                } else {
                    title = first;
                }
            }
        } else {
            title = iter.next().unwrap_or_default();
            body = iter.next().unwrap_or_default();
        }
    }

    if title.is_empty() && body.is_empty() {
        return None;
    }
    if app.is_empty() {
        app = "Notification".into();
    }
    Some((app, title, body))
}

/// Strictly verifies that `raw` resolves to a compact, non-foreground toast popup
/// window owned by a shell toast host (never Start Menu, Action Center, or apps).
fn resolve_toast_hwnd(raw: HWND, expected_pid: u32) -> Option<HWND> {
    if raw.is_invalid() {
        return None;
    }
    unsafe {
        let root = GetAncestor(raw, GA_ROOT);
        let hwnd = if root.is_invalid() { raw } else { root };
        if !IsWindowVisible(hwnd).as_bool() || GetForegroundWindow() == hwnd {
            return None;
        }
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || (expected_pid != 0 && pid != expected_pid && !process_exe_name(pid).is_some_and(|n| is_toast_host_exe(&n))) {
            return None;
        }
        let mut cls_buf = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut cls_buf) as usize;
        let cls = String::from_utf16_lossy(&cls_buf[..n]);
        if cls != "Windows.UI.Core.CoreWindow" && cls != "XamlExplorerHostIslandWindow" {
            return None;
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return None;
        }
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return None;
        }
        let dpi = GetDpiForWindow(hwnd);
        is_toast_rect(
            r.right - r.left,
            r.bottom - r.top,
            dpi,
            mi.rcMonitor.right - mi.rcMonitor.left,
            mi.rcMonitor.bottom - mi.rcMonitor.top,
        )
        .then_some(hwnd)
    }
}

/// Fallback toast popup suppressor used when `UIA_NotificationEventId` arrives
/// from an element without a direct HWND (hides only visible compact `"New notification"`
/// `CoreWindow` popups owned by the Windows shell).
fn hide_visible_toast_popup() {
    let mut prev = HWND::default();
    loop {
        let Ok(hwnd) = (unsafe {
            FindWindowExW(None, Some(prev), w!("Windows.UI.Core.CoreWindow"), w!("New notification"))
        }) else {
            break;
        };
        if hwnd.is_invalid() {
            break;
        }
        if let Some(valid) = resolve_toast_hwnd(hwnd, 0) {
            unsafe {
                let _ = ShowWindowAsync(valid, SW_HIDE);
            }
        }
        prev = hwnd;
    }
}

fn has_toast_view_descendant(uia: &IUIAutomation, root: &IUIAutomationElement) -> bool {
    use windows::Win32::UI::Accessibility::UIA_AutomationIdPropertyId;
    for id in ["NormalToastView", "FlexibleNormalToastView", "ToastCenter", "ToastView"] {
        let v = VARIANT::from(BSTR::from(id));
        if let Ok(cond) = unsafe { uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &v) } {
            if unsafe { root.FindFirst(TreeScope_Descendants, &cond) }.is_ok() {
                return true;
            }
        }
    }
    false
}

pub fn is_dedicated_toast_host_exe(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "shellexperiencehost.exe"
            | "shellhost.exe"
            | "notificationcenterui.exe"
            | "notificationcenter.exe"
            | "notificationsuxbroker.exe"
    )
}

pub fn is_toast_host_exe(name: &str) -> bool {
    is_dedicated_toast_host_exe(name) || name.eq_ignore_ascii_case("explorer.exe")
}

pub fn looks_like_toast_container(aid: &str, name: &str, cls: &str, dedicated_host: bool) -> bool {
    let al = aid.to_ascii_lowercase();
    let nl = name.to_ascii_lowercase();
    if al.contains("toast") {
        return true;
    }
    if nl.contains("new notification") {
        return true;
    }
    // Reject File Explorer windows and known non-toast shell panes immediately.
    if cls == "CabinetWClass"
        || cls == "Shell_TrayWnd"
        || cls == "Progman"
        || cls == "WorkerW"
        || nl == "start"
        || nl == "search"
        || nl == "quick settings"
        || nl == "notification center"
        || nl == "action center"
        || nl == "volume control"
    {
        return false;
    }
    let is_xaml_host = cls == "Windows.UI.Core.CoreWindow" || cls == "XamlExplorerHostIslandWindow";
    if !is_xaml_host {
        return false;
    }
    if nl.contains("notification") || al.contains("notification") {
        return true;
    }
    // Dedicated shell host CoreWindow whose XAML bindings haven't set CurrentName yet:
    // allow downstream `extract_uia_toast` to verify toast markers inside its subtree.
    dedicated_host && nl.is_empty()
}

pub fn is_toast_rect(w_px: i32, h_px: i32, dpi: u32, mon_w_px: i32, mon_h_px: i32) -> bool {
    if w_px <= 0 || h_px <= 0 || mon_w_px <= 0 || mon_h_px <= 0 {
        return false;
    }
    let d = dpi.max(96) as i64;
    let w_log = (w_px as i64 * 96) / d;
    let h_log = (h_px as i64 * 96) / d;
    let mon_h_log = (mon_h_px as i64 * 96) / d;
    // Windows 10/11 toast banners are ~364x100..364x360 logical px; full Action Center spans >50% screen height.
    (220..=520).contains(&w_log) && (60..=440).contains(&h_log) && h_log * 2 < mon_h_log
}

fn is_chrome_boilerplate(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "new notification"
            | "dismiss"
            | "close"
            | "settings"
            | "notification settings"
            | "more options"
            | "expand"
            | "collapse"
            | "now"
    )
}

/// Parses Windows UIA notification announcement strings like:
/// - `"New notification from Slack, Maya, Are we still on for 3?"`
/// - `"New notification from WhatsApp: Alex, Running 5m late"`
pub fn parse_uia_notification_string(raw: &str) -> Option<(String, String, String)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    let rest = if let Some(idx) = lower.find("new notification from ") {
        &s[idx + "new notification from ".len()..]
    } else {
        let idx = lower.find("notification from ")?;
        &s[idx + "notification from ".len()..]
    };
    let parts: Vec<&str> = rest.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        [] => None,
        [only] => {
            if let Some((a, b)) = only.split_once(':') {
                Some((a.trim().into(), b.trim().into(), String::new()))
            } else {
                Some(("Notification".into(), (*only).into(), String::new()))
            }
        }
        [a, b] => Some(((*a).into(), (*b).into(), String::new())),
        [a, b, tail @ ..] => Some(((*a).into(), (*b).into(), tail.join(", "))),
    }
}

fn process_full_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let proc_h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()? };
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(proc_h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
    }
    .is_ok();
    unsafe {
        let _ = CloseHandle(proc_h);
    }
    if !ok || len == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

fn process_exe_name(pid: u32) -> Option<String> {
    let path = process_full_path(pid)?;
    path.rsplit(['\\', '/']).next().map(str::to_string)
}

// ---------------------------------------------------------------------------
// App icon resolver (FOLDERID_AppsFolder + running exe fallback + cache)
// ---------------------------------------------------------------------------

static ICON_CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<Art>>>>> = OnceLock::new();

fn icon_cache() -> &'static Mutex<HashMap<String, Option<Arc<Art>>>> {
    ICON_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn normalize_app_key(app_name: &str) -> String {
    let k = app_name.trim().to_ascii_lowercase();
    match k.as_str() {
        "windows defender" | "windows defender antivirus" => "windows security".into(),
        "explorer" => "file explorer".into(),
        _ => k,
    }
}

fn cached_app_icon(app_name: &str) -> Option<Option<Arc<Art>>> {
    let key = normalize_app_key(app_name);
    icon_cache().lock().ok()?.get(&key).cloned()
}

/// Resolves the Windows application icon for `app_name` as a premultiplied-BGRA
/// `Art` bitmap (`64x64`), cached in memory by app name.
///
/// 1. Searches Windows' virtual `shell:AppsFolder` (covers UWP/Store/MSIX apps,
///    Start Menu Win32 apps, and PWAs by exact/fuzzy display name).
/// 2. Falls back to matching a running visible desktop window's executable icon
///    (covers portable `.exe` apps not registered in Start Menu).
pub fn resolve_app_icon(app_name: &str) -> Option<Arc<Art>> {
    let key = normalize_app_key(app_name);
    if key.is_empty() || key == "notification" {
        return None;
    }
    if let Ok(cache) = icon_cache().lock() {
        if let Some(hit) = cache.get(&key) {
            return hit.clone();
        }
    }

    // Run Shell icon extraction on a dedicated short-lived STA apartment if COM
    // is not already STA on the caller thread, ensuring Shell/UWP handlers work
    // reliably even when invoked from MTA UIA/WinRT listener threads.
    let key_clone = key.clone();
    let art = resolve_app_icon_sta(&key_clone).map(Arc::new);

    if let Ok(mut cache) = icon_cache().lock() {
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.insert(key, art.clone());
    }
    art
}

fn resolve_app_icon_sta(needle: &str) -> Option<Art> {
    // Try initializing STA directly; if this thread is already MTA (RPC_E_CHANGED_MODE),
    // execute the lookup on a brief STA worker thread so Shell image factories succeed.
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if hr.is_ok() {
        let out = resolve_app_icon_here(needle);
        unsafe { CoUninitialize() };
        return out;
    }
    let needle = needle.to_string();
    std::thread::Builder::new()
        .name("islet-icon-sta".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let out = resolve_app_icon_here(&needle);
            if hr.is_ok() {
                unsafe { CoUninitialize() };
            }
            out
        })
        .ok()
        .and_then(|h| h.join().ok())
        .flatten()
}

fn resolve_app_icon_here(needle: &str) -> Option<Art> {
    apps_folder_icon(needle, 64).or_else(|| running_window_icon(needle, 64))
}

fn score_app_match(needle: &str, candidate: &str) -> Option<usize> {
    let c = candidate.trim().to_ascii_lowercase();
    if c.is_empty() || needle.is_empty() {
        return None;
    }
    if c == needle {
        return Some(0);
    }
    if needle.len() >= 3 {
        if c.starts_with(needle) || c.ends_with(needle) {
            return Some(10 + c.len());
        }
        if c.contains(needle) {
            return Some(100 + c.len());
        }
        if c.len() >= 3 && needle.contains(&c) {
            return Some(200 + (needle.len() - c.len()));
        }
    }
    None
}

fn apps_folder_icon(needle: &str, px: i32) -> Option<Art> {
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None).ok()?;
        let enumerator: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems).ok()?;

        let mut best: Option<(usize, IShellItem)> = None;
        loop {
            let mut batch: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0u32;
            if enumerator.Next(&mut batch, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = batch[0].take() else { continue };
            let Ok(pw) = item.GetDisplayName(SIGDN_NORMALDISPLAY) else { continue };
            let display = pw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pw.0 as *const _));

            if let Some(score) = score_app_match(needle, &display) {
                let replace = best.as_ref().is_none_or(|(s, _)| score < *s);
                if replace {
                    best = Some((score, item));
                    if score == 0 {
                        break;
                    }
                }
            }
        }

        let (_, item) = best?;
        let factory: IShellItemImageFactory = item.cast().ok()?;
        let hb = factory
            .GetImage(SIZE { cx: px, cy: px }, SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK)
            .or_else(|_| factory.GetImage(SIZE { cx: px, cy: px }, SIIGBF_ICONONLY))
            .ok()?;
        let art = hbitmap_to_premul_art(hb);
        let _ = DeleteObject(hb.into());
        art
    }
}

fn running_window_icon(needle: &str, px: i32) -> Option<Art> {
    struct Search {
        needle: String,
        exe_path: Option<String>,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lp: LPARAM) -> windows::core::BOOL {
        let s = &mut *(lp.0 as *mut Search);
        if !IsWindowVisible(hwnd).as_bool() {
            return windows::core::BOOL(1);
        }
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if let Some(full) = process_full_path(pid) {
            let exe = full.rsplit(['\\', '/']).next().unwrap_or("");
            let stem = exe.trim_end_matches(".exe").trim_end_matches(".EXE").to_ascii_lowercase();
            let mut matched = score_app_match(&s.needle, &stem).is_some();
            if !matched {
                let mut buf = [0u16; 256];
                let n = GetWindowTextW(hwnd, &mut buf) as usize;
                if n > 0 {
                    let title = String::from_utf16_lossy(&buf[..n]).to_ascii_lowercase();
                    if title.contains(&s.needle) {
                        matched = true;
                    }
                }
            }
            if matched {
                s.exe_path = Some(full);
                return windows::core::BOOL(0);
            }
        }
        windows::core::BOOL(1)
    }

    let mut search = Search { needle: needle.to_string(), exe_path: None };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut search as *mut _ as isize));
    }
    let path = search.exe_path?;
    shell_path_icon(Path::new(&path), px)
}

fn shell_path_icon(path: &Path, px: i32) -> Option<Art> {
    let w = crate::sys::wide(&path.to_string_lossy());
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(windows::core::PCWSTR(w.as_ptr()), None).ok()?;
        let hb = factory
            .GetImage(SIZE { cx: px, cy: px }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)
            .or_else(|_| factory.GetImage(SIZE { cx: px, cy: px }, SIIGBF_RESIZETOFIT))
            .ok()?;
        let art = hbitmap_to_premul_art(hb);
        let _ = DeleteObject(hb.into());
        art
    }
}

/// Converts a 32-bit GDI `HBITMAP` into premultiplied BGRA `Art` for Direct2D.
unsafe fn hbitmap_to_premul_art(hb: HBITMAP) -> Option<Art> {
    let mut bm = BITMAP::default();
    if GetObjectW(hb.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _)) == 0 {
        return None;
    }
    let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
    if w <= 0 || h <= 0 {
        return None;
    }
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut px = vec![0u8; (w * h * 4) as usize];
    let dc = GetDC(None);
    let rows = GetDIBits(dc, hb, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
    ReleaseDC(None, dc);
    if rows == 0 {
        return None;
    }
    if px.chunks_exact(4).all(|p| p[3] == 0) {
        // Legacy 24-bit icon without alpha channel -> make opaque.
        for p in px.chunks_exact_mut(4) {
            p[3] = 255;
        }
    } else if px.chunks_exact(4).any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]) {
        // Straight BGRA -> premultiply so D2D1_ALPHA_MODE_PREMULTIPLIED has zero edge halos.
        for p in px.chunks_exact_mut(4) {
            let a = p[3] as u16;
            p[0] = ((p[0] as u16 * a + 127) / 255) as u8;
            p[1] = ((p[1] as u16 * a + 127) / 255) as u8;
            p[2] = ((p[2] as u16 * a + 127) / 255) as u8;
        }
    }
    Some(Art { w: w as u32, h: h as u32, px })
}

// ---------------------------------------------------------------------------
// Packaged WinRT UserNotificationListener (live NotificationChanged subscription)
// ---------------------------------------------------------------------------

fn run_packaged_listener(shared: Arc<SharedState>, stop: Arc<AtomicBool>) {
    use std::collections::HashSet;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::Management::{
        UserNotificationListener, UserNotificationListenerAccessStatus,
    };
    use windows::UI::Notifications::{NotificationKinds, UserNotificationChangedEventArgs};

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let Ok(listener) = UserNotificationListener::Current() else {
        unsafe { CoUninitialize() };
        return;
    };
    let Ok(op) = listener.RequestAccessAsync() else {
        unsafe { CoUninitialize() };
        return;
    };
    let Ok(access) = op.join() else {
        unsafe { CoUninitialize() };
        return;
    };
    if access != UserNotificationListenerAccessStatus::Allowed {
        unsafe { CoUninitialize() };
        return;
    }

    let seen = Arc::new(Mutex::new(HashSet::<u32>::new()));
    // Seed currently existing notifications so we don't replay stale history on startup.
    if let Ok(list) = listener.GetNotificationsAsync(NotificationKinds::Toast).and_then(|o| o.join()) {
        if let Ok(n) = list.Size() {
            if let Ok(mut s) = seen.lock() {
                for i in 0..n {
                    if let Ok(item) = list.GetAt(i) {
                        if let Ok(id) = item.Id() {
                            s.insert(id);
                        }
                    }
                }
            }
        }
    }

    let sh2 = shared.clone();
    let seen2 = seen.clone();
    let token = listener.NotificationChanged(&TypedEventHandler::<
        UserNotificationListener,
        UserNotificationChangedEventArgs,
    >::new(move |sender, _| {
        if !sh2.enabled.load(Ordering::Relaxed) || !accepts_notifications() {
            return Ok(());
        }
        let Some(l) = sender.as_ref() else { return Ok(()) };
        let Ok(list) = l.GetNotificationsAsync(NotificationKinds::Toast).and_then(|o| o.join()) else {
            return Ok(());
        };
        let Ok(size) = list.Size() else { return Ok(()) };
        for i in 0..size {
            let Ok(n) = list.GetAt(i) else { continue };
            let Ok(id) = n.Id() else { continue };
            if let Ok(mut s) = seen2.lock() {
                if !s.insert(id) {
                    continue;
                }
            }
            let display_info = n.AppInfo().and_then(|a| a.DisplayInfo()).ok();
            let app = display_info
                .as_ref()
                .and_then(|d| d.DisplayName().ok())
                .map(|s| s.to_string())
                .unwrap_or_else(|| "Notification".into());
            let logo = display_info
                .as_ref()
                .and_then(|d| d.GetLogo(windows::Foundation::Size { Width: 64.0, Height: 64.0 }).ok())
                .and_then(|r| r.cast::<windows::Storage::Streams::IRandomAccessStreamReference>().ok())
                .and_then(|r| crate::features::media::decode_art(&r, 64).ok())
                .map(Arc::new);
            let (title, body) = extract_toast_text(&n);
            sh2.emit(app, title, body, logo);
        }
        Ok(())
    }));

    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(500));
    }
    if let Ok(tok) = token {
        let _ = listener.RemoveNotificationChanged(tok);
    }
    unsafe { CoUninitialize() };
}

fn extract_toast_text(n: &windows::UI::Notifications::UserNotification) -> (String, String) {
    let Ok(notif) = n.Notification() else { return (String::new(), String::new()) };
    let Ok(visual) = notif.Visual() else { return (String::new(), String::new()) };
    let Ok(bindings) = visual.Bindings() else { return (String::new(), String::new()) };
    let Ok(count) = bindings.Size() else { return (String::new(), String::new()) };
    for i in 0..count {
        let Ok(b) = bindings.GetAt(i) else { continue };
        let Ok(texts) = b.GetTextElements() else { continue };
        let n_txt = texts.Size().unwrap_or(0);
        let t0 = if n_txt > 0 {
            texts.GetAt(0).and_then(|e| e.Text()).map(|s| s.to_string()).unwrap_or_default()
        } else {
            String::new()
        };
        let t1 = if n_txt > 1 {
            texts.GetAt(1).and_then(|e| e.Text()).map(|s| s.to_string()).unwrap_or_default()
        } else {
            String::new()
        };
        return (t0, t1);
    }
    (String::new(), String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packaged_check_does_not_panic() {
        let _ = is_packaged();
    }

    #[test]
    fn parses_windows_uia_notification_announcements() {
        assert_eq!(
            parse_uia_notification_string("New notification from Slack, Maya, Are we still on for 3?"),
            Some(("Slack".into(), "Maya".into(), "Are we still on for 3?".into()))
        );
        assert_eq!(
            parse_uia_notification_string("New notification from WhatsApp, Alex"),
            Some(("WhatsApp".into(), "Alex".into(), String::new()))
        );
        assert_eq!(parse_uia_notification_string("Volume 64%"), None);
    }

    #[test]
    fn dedup_drops_duplicate_bursts_within_window() {
        let mut d = DedupCache::new();
        let t0 = Instant::now();
        assert!(d.accept("Slack", "Maya", "Hello", t0).is_some());
        assert!(d.accept("slack", "maya", "hello", t0 + Duration::from_millis(200)).is_none());
        assert!(d.accept("Slack", "Maya", "Hello", t0 + Duration::from_secs(5)).is_some());
    }

    #[test]
    fn toast_filters_reject_non_toast_windows() {
        assert!(is_toast_host_exe("ShellExperienceHost.exe"));
        assert!(is_toast_host_exe("NotificationsUXBroker.exe"));
        assert!(is_toast_host_exe("NotificationCenter.exe"));
        assert!(is_toast_host_exe("Explorer.EXE"));
        assert!(!is_toast_host_exe("chrome.exe"));
        assert!(looks_like_toast_container("FlexibleNormalToastView", "", "Windows.UI.Core.CoreWindow", true));
        assert!(looks_like_toast_container("", "New notification", "Windows.UI.Core.CoreWindow", true));
        assert!(looks_like_toast_container("", "", "Windows.UI.Core.CoreWindow", true));
        assert!(!looks_like_toast_container("", "Quick Settings", "Windows.UI.Core.CoreWindow", true));
        assert!(!looks_like_toast_container("", "Notification Center", "Windows.UI.Core.CoreWindow", true));
        assert!(!looks_like_toast_container("", "Downloads - File Explorer", "CabinetWClass", false));
        // 364x140 toast at 125% DPI on 1920x1200 matches; full Action Center (400x900) does NOT!
        assert!(is_toast_rect(455, 175, 120, 1920, 1200));
        assert!(!is_toast_rect(500, 1000, 120, 1920, 1200));
    }

    #[test]
    fn resolves_installed_windows_app_icon_from_sta_and_mta() {
        // Test from MTA thread (same apartment as UIA / WinRT listeners).
        let handle = std::thread::spawn(|| {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let art = resolve_app_icon("Settings")
                .or_else(|| resolve_app_icon("File Explorer"))
                .or_else(|| resolve_app_icon("Notepad"))
                .or_else(|| {
                    // Fallback for headless Windows Server CI runners without Store AppsFolder entries.
                    let windir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
                    shell_path_icon(&std::path::PathBuf::from(windir).join("explorer.exe"), 64).map(Arc::new)
                });
            unsafe { CoUninitialize() };
            art
        });
        let art = handle.join().unwrap().expect("expected to resolve at least one built-in Windows app icon");
        assert!(art.w >= 16 && art.h >= 16);
        assert_eq!(art.px.len(), (art.w * art.h * 4) as usize);
        // Verify premultiplied alpha invariant (R,G,B <= A).
        assert!(art.px.chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]));
        // Verify non-blank icon (at least some visible pixels).
        assert!(art.px.chunks_exact(4).any(|p| p[3] > 32));
    }
}
