//! Main application loop, single-instance CLI, OS watchers, and view routing
//! for the clean-slate Islet 0.2 rewrite.

use crate::core::activity::{Input as FsmInput, Machine};
use crate::core::config::{AccentMode, Config, ReduceMotion, Trigger};
use crate::features::ai_limits::{
    self, load_local_quotas, merge_providers, select_capsule_pin, AntigravityUsage, ProviderQuota,
};
use crate::features::audio;
use crate::features::battery::{self, Watch as BatteryWatch};
use crate::features::calendar::{next_upcoming, CalEvent, Calendar, Ymd};
use crate::features::claude_usage::{self, ClaudeUsage};
use crate::features::connectors::{self, Connectors, Event as ConnEvent, Handoff, IsletState, WidgetSpec};
use crate::features::dnd::{self, Incoming};
use crate::features::game_mode::{self, fullscreen_on};
use crate::features::lyrics::{self, Lyrics, LyricsTrack};
use crate::features::media::{self, Cmd as MediaCmd, Media};
use crate::features::notifications::{self, Notifications};
use crate::features::osd::Suppressor as OsdSuppressor;
use crate::features::privacy;
use crate::features::share::{self, Event as ShareEvent, Share};
use crate::features::system_actions;
use crate::features::system_watch::{self, AudioWatch, BrightnessWatch, DisplayNote, KeyWatch, LockKey, NetWatch};
use crate::features::tempstore::{Item as TrayItem, Payload, Store};
use crate::render::anim::{smoothstep, NotchAnim};
use crate::render::hero::{expanded_art_anchor, expanded_title_anchor};
use crate::render::icons::Icon;
use crate::render::text::Text;
use crate::render::{color, tint, LayerDef, Renderer, G_COMPACT, G_OPEN};
use crate::sys;
use crate::tray::{self, Tray};
use crate::ui::navbar::{hit_main_navbar, main_tab_x, tab_slot_size};
use crate::ui::views::{
    ai, calendar, capsule, connector, controls, music, pill, privacy as privacy_view, settings,
    tray as tray_view,
};
use crate::ui::{expanded_padding, expanded_size, nav_height, NavTab, Theme, MAIN_TABS};
use crate::window::{self, Placement};
use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Devices::Radios::RadioKind;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
};
use windows::Win32::System::Com::CoInitializeEx;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Threading::{
    CancelWaitableTimer, CreateMutexW, CreateWaitableTimerExW, SetWaitableTimer,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, ReleaseCapture, SetCapture, TrackMouseEvent, UnregisterHotKey,
    HOT_KEY_MODIFIERS, TME_LEAVE, TRACKMOUSEEVENT, VK_LEFT, VK_RIGHT, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const HOTKEY_ID: i32 = 1;
const TIMER_HOVER: usize = 1;
const TIMER_COLLAPSE: usize = 2;
const TIMER_PILL: usize = 3;
const TIMER_TRAY: usize = 4;
const TIMER_BRIGHT: usize = 5;
const TIMER_NET: usize = 6;
const TIMER_TRIM: usize = 7;
const TIMER_CLOCK: usize = 8;
const TIMER_MEDIA_IDLE: usize = 9;
const TIMER_COPY_FEEDBACK: usize = 10;
const MEDIA_IDLE_MS: u32 = 6_000;
const COPYDATA_CLI: usize = 0x4953_4C32;
const AI_METER_SECS: f32 = 0.48;
const EXPAND_MORPH_SECS: f32 = 0.42;
const COMPACT_MORPH_SECS: f32 = 0.36;
const HERO_MORPH_IN_SECS: f32 = 0.32;
const HERO_MORPH_OUT_SECS: f32 = 0.22;
const PILL_SHAPE_MORPH_SECS: f32 = 0.28;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragKind {
    Volume,
    Brightness,
    Seek,
    TrayItem { id: u64, start: (i32, i32) },
    TrayAll { start: (i32, i32) },
}

struct PendingDragOut {
    hwnd: HWND,
    obj: windows::Win32::System::Com::IDataObject,
    ids: Vec<u64>,
}

fn now_ms() -> u64 {
    (sys::qpc() as f64 * 1000.0 / sys::qpc_freq()) as u64
}

fn downloads_dir(cfg: &Config) -> PathBuf {
    if let Some(d) = &cfg.share_dir {
        return PathBuf::from(d);
    }
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let p = PathBuf::from(home).join("Downloads");
        if p.exists() {
            return p;
        }
    }
    std::env::temp_dir()
}

pub unsafe extern "system" fn snapshot_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wp, lp)
}

pub fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--snapshot") {
        unsafe {
            let _ = CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        let dir = args.get(1).cloned().unwrap_or_else(|| "snapshots".into());
        crate::snapshot::run(std::path::Path::new(&dir));
        return;
    }
    let cli_cmd = args.first().map(String::as_str);

    // Single-instance guard; forward CLI flags to existing window if already running.
    let _mutex = unsafe { CreateMutexW(None, false, w!("Local\\IsletNotchV2")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if let Some(cmd) = cli_cmd {
            forward_cli(cmd);
        }
        return;
    }

    unsafe {
        let _ = OleInitialize(None);
        let _ = CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }

    let cfg = Config::load().unwrap_or_default();
    let hwnd = match window::create(Some(wndproc)) {
        Ok(h) => h,
        Err(e) => {
            sys::fatal(&format!("Failed to create notch window: {e:?}"));
            return;
        }
    };

    let placement = window::compute_placement(&cfg);
    window::apply_placement(hwnd, &placement);

    let mut renderer = match Renderer::new(hwnd, (placement.w, placement.h), placement.scale, cfg.render_backend) {
        Ok(r) => r,
        Err(e) => {
            sys::fatal(&format!("Failed to initialize Direct3D/DirectComposition: {e:?}"));
            return;
        }
    };
    let _ = renderer.set_glass(cfg.glass);
    let text = match Text::new() {
        Ok(t) => t,
        Err(e) => {
            sys::fatal(&format!("Failed to initialize DirectWrite: {e:?}"));
            return;
        }
    };

    let mut app = App::new(hwnd, placement, cfg, renderer, text);
    if let Some(cmd) = cli_cmd {
        app.apply_cli(cmd);
    }
    app.redraw_all();
    window::set_region(hwnd, &app.placement, app.anim.size(), Some((app.cfg.hover_zone_width, app.cfg.hover_zone_height)));
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetTimer(Some(hwnd), TIMER_TRIM, 2500, None);
    }
    window::raise(hwnd);
    let _ = app.renderer.repaint_all();
    sys::trim_working_set();
    crate::log!(
        "startup ok: backend={} placement={:?} tray_added={} fullscreen={}",
        app.renderer.backend_name,
        app.placement,
        app.tray_icon.is_added(),
        app.fullscreen
    );
    app.update_frame_timer();

    let frame_timer = app.frame_timer;
    let cfg_watch = app.cfg_watch;
    let privacy_handles = app
        .privacy_watch
        .as_ref()
        .map(|w| w.handles())
        .unwrap_or_default();
    APP.with(|cell| *cell.borrow_mut() = Some(app));

    // Zero-idle-cost event-driven loop: blocks infinitely when nothing animates.
    unsafe {
        let mut msg = MSG::default();
        loop {
            let frames_on = APP.with(|cell| {
                cell.try_borrow().ok().and_then(|g| g.as_ref().map(|a| a.frames_on)).unwrap_or(false)
            });
            let mut handles: Vec<HANDLE> = Vec::with_capacity(2 + privacy_handles.len());
            let timer_idx = if frames_on && !frame_timer.is_invalid() {
                let idx = handles.len() as u32;
                handles.push(frame_timer);
                Some(idx)
            } else {
                None
            };
            let cfg_idx = if !cfg_watch.is_invalid() {
                let idx = handles.len() as u32;
                handles.push(cfg_watch);
                Some(idx)
            } else {
                None
            };
            let priv_base = handles.len() as u32;
            handles.extend_from_slice(&privacy_handles);
            let wait = MsgWaitForMultipleObjectsEx(
                if handles.is_empty() { None } else { Some(&handles) },
                INFINITE,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
            if timer_idx.is_some_and(|i| wait.0 == WAIT_OBJECT_0.0 + i) {
                let mut quit = false;
                APP.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(a) = guard.as_mut() {
                            a.poll_privacy();
                            a.on_frame_tick();
                            quit = a.should_quit;
                        }
                    }
                });
                if quit {
                    break;
                }
            } else if cfg_idx.is_some_and(|i| wait.0 == WAIT_OBJECT_0.0 + i) {
                let _ = FindNextChangeNotification(cfg_watch);
                APP.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(a) = guard.as_mut() {
                            a.reload_config();
                        }
                    }
                });
            } else if wait.0 >= WAIT_OBJECT_0.0 + priv_base
                && wait.0 < WAIT_OBJECT_0.0 + priv_base + privacy_handles.len() as u32
            {
                APP.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(a) = guard.as_mut() {
                            if let Some(w) = &a.privacy_watch {
                                let next = w.rearm_and_scan();
                                a.apply_privacy_usage(next);
                            }
                        }
                    }
                });
            }
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    if !cfg_watch.is_invalid() {
                        let _ = FindCloseChangeNotification(cfg_watch);
                    }
                    return;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if !cfg_watch.is_invalid() {
            let _ = FindCloseChangeNotification(cfg_watch);
        }
    }
}

fn forward_cli(cmd: &str) {
    unsafe {
        let Ok(target) = FindWindowW(window::CLASS, PCWSTR::null()) else { return };
        if target.0.is_null() {
            return;
        }
        let bytes = cmd.as_bytes();
        let cds = COPYDATASTRUCT {
            dwData: COPYDATA_CLI,
            cbData: bytes.len() as u32,
            lpData: bytes.as_ptr() as *mut _,
        };
        let _ = SendMessageW(target, WM_COPYDATA, Some(WPARAM(0)), Some(LPARAM(&cds as *const _ as isize)));
    }
}

struct App {
    hwnd: HWND,
    placement: Placement,
    cfg: Config,
    renderer: Renderer,
    text: Text,
    tray_icon: Tray,
    fsm: Machine,
    anim: NotchAnim,
    frame_timer: HANDLE,
    frames_on: bool,
    cfg_watch: HANDLE,
    last_frame_qpc: i64,
    last_shimmer_qpc: i64,
    last_viz_qpc: i64,
    last_lyric_qpc: i64,
    last_music_sec: u64,
    last_refresh: u64,
    gold_phase: f32,
    audio_meter: Option<IAudioMeterInformation>,
    viz_bars: [f32; 4],
    viz_phase: f32,
    viz_dirty: bool,
    body_color: D2D1_COLOR_F,
    target_body: D2D1_COLOR_F,
    tab: NavTab,
    last_main_tab: NavTab,
    ai_sub: usize,
    settings_sub: usize,
    ai_meter_start: Option<Instant>,
    music_lyrics_compact: bool,
    cal_year: i32,
    cal_month: u32,
    cal_selected: Ymd,
    drag_over: bool,
    dragging: Option<DragKind>,
    paused: bool,
    fullscreen: bool,
    suppress_hover_until: Option<Instant>,
    eye_offset: (f32, f32),
    blink_until: Option<Instant>,
    pill: Option<pill::PillContent>,
    pill_share_id: Option<u64>,
    pill_notif_id: Option<String>,
    pill_notif_app: Option<String>,
    clock_str: String,
    media_idle_hidden: bool,
    media_idle_armed: bool,
    pending_brightness: Option<u8>,
    bright_baseline_seen: bool,
    bright_dim_until: Option<Instant>,
    self_vol_until: Option<Instant>,
    self_bright_until: Option<Instant>,
    pending_net: Option<bool>,
    should_quit: bool,
    // Features & zero-lock per-frame caches
    media: Option<Media>,
    cached_media: media::Snapshot,
    lyrics: Option<Lyrics>,
    cached_lyrics: LyricsTrack,
    calendar: Option<Calendar>,
    cached_calendar: Vec<CalEvent>,
    antigravity: Option<AntigravityUsage>,
    claude: Option<ClaudeUsage>,
    local_quotas: Vec<ProviderQuota>,
    connector_quotas: Vec<ProviderQuota>,
    cached_providers: Vec<ProviderQuota>,
    notifications: Notifications,
    connectors: Option<Connectors>,
    active_widget: Option<WidgetSpec>,
    active_widget_client: Option<u64>,
    active_widget_from_capsule: bool,
    widget_expires: Option<Instant>,
    v1_capsule_id: Option<String>,
    v1_capsule_text: Option<String>,
    v1_capsule_ring: Option<f32>,
    v1_capsule_client: Option<u64>,
    audio_watch: Option<AudioWatch>,
    bright_watch: Option<BrightnessWatch>,
    key_watch: Option<KeyWatch>,
    net_watch: Option<NetWatch>,
    osd: Option<OsdSuppressor>,
    battery_notes: battery::Notifications,
    battery_watch: BatteryWatch,
    privacy_watch: Option<privacy::Watcher>,
    privacy_usage: privacy::Usage,
    game_watch: game_mode::Watch,
    _drop_target: Option<windows::Win32::System::Ole::IDropTarget>,
    store: Store,
    png_files: Vec<(u64, PathBuf)>,
    tray_copied: Option<u64>,
    share: Option<Share>,
    radios: system_actions::Radios,
    brightness_val: f32,
    volume_val: f32,
    volume_muted: bool,
    dark_mode: bool,
    open_dirty: bool,
    sub_dirty: bool,
    nav_dirty: bool,
    page_morph_dir: Option<f32>,
    sub_morph_dir: Option<f32>,
    compact_dirty: bool,
    compact_morph: bool,
    lock_dynamic_dirty: bool,
    lock_dynamic_morph: bool,
    last_track_key: String,
    track_spin_start: Option<Instant>,
    /// Optical morph blur envelope for island expand (`true`) and compact (`false`).
    expand_morph: Option<(Instant, bool)>,
    /// Optical morph blur envelope for resting hero album art appearing (`true`) / dissolving (`false`).
    hero_morph: Option<(Instant, bool)>,
    last_cap_has_art: bool,
    last_cap_kind: u8,
    pill_shape_morph: Option<Instant>,
    region_settled: bool,
    hero_leaving_music: bool,
    was_open_vis: bool,
}

impl App {
    fn new(hwnd: HWND, placement: Placement, cfg: Config, renderer: Renderer, text: Text) -> Self {
        let dpi = (placement.scale * 96.0).round() as u32;
        let tray_icon = Tray::new(hwnd, dpi);
        let fsm = Machine::new(cfg.expand_trigger == Trigger::Hover);
        let anim = NotchAnim::new(cfg.idle_width, cfg.idle_height);

        let frame_timer = unsafe {
            CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
            .unwrap_or_default()
        };
        let cfg_watch = Config::dir()
            .and_then(|dir| {
                let _ = std::fs::create_dir_all(&dir);
                let wd = sys::wide(&dir.to_string_lossy());
                unsafe {
                    FindFirstChangeNotificationW(
                        PCWSTR(wd.as_ptr()),
                        false,
                        FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME,
                    )
                    .ok()
                }
            })
            .unwrap_or_default();

        let media = cfg.media.then(|| Media::start(hwnd, 172));
        let lyrics = cfg.lyrics_enabled.then(|| Lyrics::start(hwnd));
        let calendar = Some(Calendar::start(hwnd, cfg.calendar_feeds.clone()));
        let cached_calendar = calendar.as_ref().map(Calendar::snapshot).unwrap_or_default();
        let antigravity = cfg
            .ai_enabled
            .then(|| AntigravityUsage::start(hwnd, cfg.antigravity_session_limit, cfg.antigravity_weekly_limit))
            .flatten();
        let claude = cfg
            .ai_enabled
            .then(|| {
                ClaudeUsage::start(
                    hwnd,
                    claude_usage::Settings {
                        session_limit: cfg.claude_session_limit,
                        weekly_limit: cfg.claude_weekly_limit,
                        live: cfg.claude_oauth,
                    },
                )
            })
            .flatten();
        let local_quotas = load_local_quotas();
        let notifications = Notifications::start(hwnd, cfg.hooks.notifications);
        let connectors = cfg
            .connectors
            .then(|| {
                Connectors::start(
                    hwnd,
                    IsletState {
                        media_active: false,
                        glass: cfg.glass,
                        bulk_mode: cfg.bulk_mode,
                        available_capsule_width: 112,
                        reduce_motion: cfg.effective_reduce_motion(),
                    },
                )
            })
            .flatten();

        let audio_watch = AudioWatch::start(hwnd);
        let bright_watch = BrightnessWatch::start(hwnd);
        let key_watch = KeyWatch::start(hwnd);
        let net_watch = NetWatch::start(hwnd);
        let osd = if cfg.hooks.hide_system_osd { OsdSuppressor::start() } else { None };
        let battery_notes = battery::subscribe(hwnd);
        let battery_watch = BatteryWatch::new(cfg.battery_low, cfg.battery_critical);
        let privacy_watch = privacy::Watcher::new();
        let privacy_usage = privacy_watch.as_ref().map(|w| w.rearm_and_scan()).unwrap_or_default();
        let game_watch = game_mode::Watch::start(hwnd);
        dnd::clean_tray_dir();
        let _drop_target = dnd::DropTarget::register(hwnd, dnd::tray_dir()).ok();
        let ttl_ms = cfg.tray_ttl_min.map(|m| m as u64 * 60_000);
        let store = Store::new(ttl_ms, crate::features::tempstore::MEM_CAP);
        let share = if cfg.share {
            Share::start(hwnd, downloads_dir(&cfg), cfg.share_auto_accept).ok()
        } else {
            None
        };

        let (volume_val, volume_muted) = audio::volume().unwrap_or((0.5, false));
        let brightness_val = system_actions::brightness(hwnd).unwrap_or(75) as f32 / 100.0;
        let dark_mode = system_actions::dark_mode();
        system_actions::radios_async(hwnd, None);

        if let Some(hk) = cfg.hotkey {
            unsafe {
                let _ = RegisterHotKey(Some(hwnd), HOTKEY_ID, HOT_KEY_MODIFIERS(hk.mods), hk.vk);
            }
        }

        let today = Ymd::today();
        let now = sys::qpc();
        let mut a = App {
            hwnd,
            placement,
            cfg,
            renderer,
            text,
            tray_icon,
            fsm,
            anim,
            frame_timer,
            frames_on: false,
            cfg_watch,
            last_frame_qpc: now,
            last_shimmer_qpc: now,
            last_viz_qpc: now,
            last_lyric_qpc: now,
            last_music_sec: u64::MAX,
            last_refresh: 0,
            gold_phase: 0.0,
            audio_meter: None,
            viz_bars: [0.0; 4],
            viz_phase: 0.0,
            viz_dirty: true,
            body_color: color::BODY,
            target_body: color::BODY,
            tab: NavTab::Music,
            last_main_tab: NavTab::Music,
            ai_sub: 0,
            settings_sub: 0,
            ai_meter_start: None,
            music_lyrics_compact: false,
            cal_year: today.year,
            cal_month: today.month,
            cal_selected: today,
            drag_over: false,
            dragging: None,
            paused: false,
            fullscreen: false,
            suppress_hover_until: None,
            eye_offset: (0.0, 0.0),
            blink_until: None,
            pill: None,
            pill_share_id: None,
            pill_notif_id: None,
            pill_notif_app: None,
            clock_str: sys::clock_strings().0,
            media_idle_hidden: false,
            media_idle_armed: false,
            pending_brightness: None,
            bright_baseline_seen: false,
            bright_dim_until: None,
            self_vol_until: None,
            self_bright_until: None,
            pending_net: None,
            should_quit: false,
            media,
            cached_media: media::Snapshot::default(),
            lyrics,
            cached_lyrics: LyricsTrack::default(),
            calendar,
            cached_calendar,
            antigravity,
            claude,
            local_quotas,
            connector_quotas: Vec::new(),
            cached_providers: Vec::new(),
            notifications,
            connectors,
            active_widget: None,
            active_widget_client: None,
            active_widget_from_capsule: false,
            widget_expires: None,
            v1_capsule_id: None,
            v1_capsule_text: None,
            v1_capsule_ring: None,
            v1_capsule_client: None,
            audio_watch,
            bright_watch,
            key_watch,
            net_watch,
            osd,
            battery_notes,
            battery_watch,
            privacy_watch,
            privacy_usage,
            game_watch,
            _drop_target,
            store,
            png_files: Vec::new(),
            tray_copied: None,
            share,
            radios: system_actions::Radios::default(),
            brightness_val,
            volume_val,
            volume_muted,
            dark_mode,
            open_dirty: true,
            sub_dirty: true,
            nav_dirty: true,
            page_morph_dir: None,
            sub_morph_dir: None,
            compact_dirty: true,
            compact_morph: false,
            lock_dynamic_dirty: false,
            lock_dynamic_morph: false,
            last_track_key: String::new(),
            track_spin_start: None,
            expand_morph: None,
            hero_morph: None,
            last_cap_has_art: false,
            last_cap_kind: 0,
            pill_shape_morph: None,
            region_settled: false,
            hero_leaving_music: false,
            was_open_vis: false,
        };
        a.rebuild_providers();
        a.sync_sub_targets(true);
        a.sync_target(true);
        a.arm_clock_timer();
        a
    }

    fn arm_clock_timer(&self) {
        unsafe {
            if self.cfg.idle_clock {
                let _ = SetTimer(Some(self.hwnd), TIMER_CLOCK, sys::ms_to_next_minute(), None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_CLOCK);
            }
        }
    }

    fn theme(&self) -> Theme {
        Theme {
            accent: self.cfg.accent_mode,
            gold_phase: self.gold_phase,
            bulk: self.cfg.bulk_mode,
            glass: self.renderer.is_glass(),
            reduce_motion: self.cfg.effective_reduce_motion(),
        }
    }

    fn rebuild_providers(&mut self) {
        let ag = self.antigravity.as_ref().map(AntigravityUsage::usage).unwrap_or_default();
        let cl = self.claude.as_ref().map(ClaudeUsage::usage).unwrap_or_default();
        self.cached_providers = merge_providers(
            &ag,
            (self.cfg.antigravity_session_limit, self.cfg.antigravity_weekly_limit),
            &cl,
            (self.cfg.claude_session_limit, self.cfg.claude_weekly_limit),
            &self.local_quotas,
            &self.connector_quotas,
        );
    }

    fn poll_privacy(&mut self) {
        let next = self.privacy_watch.as_ref().and_then(|w| w.poll_if_signaled());
        if let Some(u) = next {
            self.apply_privacy_usage(u);
        }
    }

    fn apply_privacy_usage(&mut self, next: privacy::Usage) {
        if next != self.privacy_usage {
            self.privacy_usage = next;
            self.open_dirty = true;
            self.nav_dirty = true;
            self.compact_dirty = true;
            self.sync_target(false);
            self.render_frame();
        }
    }

    fn capsule_state(&self) -> capsule::CapsuleState {
        let m = &self.cached_media;
        let timer = self
            .active_widget
            .as_ref()
            .and_then(|w| (!w.value.is_empty()).then(|| w.value.clone()))
            .or_else(|| self.v1_capsule_text.clone());
        let cam = self.cfg.privacy && !self.privacy_usage.cam.is_empty();
        let mic = self.cfg.privacy && !self.privacy_usage.mic.is_empty();
        let ai_pin = select_capsule_pin(&self.cached_providers, self.cfg.ai_pin)
            .filter(|p| p.has_data())
            .map(|p| (p.name.clone(), p.ring_label(1.0), p.session_bar_frac()));
        if m.active && !self.media_idle_hidden {
            return capsule::CapsuleState::Music {
                title: if m.title.is_empty() { "Playing".into() } else { m.title.clone() },
                playing: m.playing,
                secondary_timer: timer,
                ai_pin: ai_pin.map(|(_, lbl, frac)| (lbl, frac)),
                cam,
                mic,
            };
        }
        if let Some(val) = timer {
            let title = self
                .active_widget
                .as_ref()
                .map(|w| w.title.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Timer".into());
            let progress = self
                .active_widget
                .as_ref()
                .and_then(|w| w.progress)
                .or(self.v1_capsule_ring);
            return capsule::CapsuleState::Connector {
                title,
                value: val,
                progress,
                ai_pin: ai_pin.map(|(_, lbl, frac)| (lbl, frac)),
                cam,
                mic,
            };
        }
        if let Some((ev, mins)) = next_upcoming(&self.cached_calendar) {
            return capsule::CapsuleState::Calendar { title: ev.title, mins_until: mins, cam, mic };
        }
        if let Some((name, label, frac)) = ai_pin {
            return capsule::CapsuleState::AiPin { name, label, frac, cam, mic };
        }
        if !self.store.is_empty() {
            return capsule::CapsuleState::Tray { count: self.store.len(), cam, mic };
        }
        capsule::CapsuleState::Idle { cam, mic }
    }

    fn desired_size(&self) -> (f32, f32) {
        if let Some(p) = &self.pill {
            return p.size();
        }
        if self.fsm.mode().is_open() {
            return expanded_size(self.cfg.bulk_mode);
        }
        (capsule::capsule_width(&self.capsule_state()), self.cfg.idle_height)
    }

    fn sync_sub_targets(&mut self, instant: bool) {
        let snap = instant || self.cfg.effective_reduce_motion();
        match self.tab {
            NavTab::Ai => {
                let (sx, sw) = ai::sub_nav_slot(self.cfg.bulk_mode, self.ai_sub);
                self.anim.set_sub_target(sx, sw, snap);
            }
            NavTab::Settings => {
                let (sx, sw) = settings::sub_nav_slot(self.cfg.bulk_mode, self.settings_sub);
                self.anim.set_sub_target(sx, sw, snap);
            }
            _ => {}
        }
        let (ax, aw) = settings::accent_seg_slot(self.cfg.bulk_mode, self.cfg.accent_mode);
        self.anim.set_accent_target(ax, aw, snap);
    }

    fn ai_meter_progress(&self) -> f32 {
        if self.cfg.effective_reduce_motion() {
            return 1.0;
        }
        let Some(t0) = self.ai_meter_start else { return 1.0 };
        let raw = (t0.elapsed().as_secs_f32() / AI_METER_SECS).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - raw).powi(3);
        0.18 + 0.82 * ease
    }

    fn ai_meter_active(&self) -> bool {
        !self.cfg.effective_reduce_motion()
            && self.ai_meter_start.is_some_and(|t| t.elapsed().as_secs_f32() < AI_METER_SECS + 0.03)
    }

    fn expand_morph_active(&self) -> bool {
        !self.cfg.effective_reduce_motion()
            && self.pill.is_none()
            && self.expand_morph.is_some_and(|(t, expanding)| {
                let dur = if expanding { EXPAND_MORPH_SECS } else { COMPACT_MORPH_SECS };
                t.elapsed().as_secs_f32() < dur + 0.02
            })
    }

    fn hero_morph_active(&self) -> bool {
        !self.cfg.effective_reduce_motion()
            && self.hero_morph.is_some_and(|(t, entering)| {
                let dur = if entering { HERO_MORPH_IN_SECS } else { HERO_MORPH_OUT_SECS };
                t.elapsed().as_secs_f32() < dur + 0.02
            })
    }

    fn pill_shape_morph_active(&self) -> bool {
        !self.cfg.effective_reduce_motion()
            && self.pill_shape_morph.is_some_and(|t| t.elapsed().as_secs_f32() < PILL_SHAPE_MORPH_SECS + 0.02)
    }

    fn viz_active(&self) -> bool {
        (self.cached_media.active && self.cached_media.playing)
            || self.viz_bars.iter().any(|&b| b > 0.015)
    }

    fn tab_has_liquid_fill(&self) -> bool {
        match self.tab {
            NavTab::Music | NavTab::Controls | NavTab::Ai | NavTab::Settings | NavTab::Connector => true,
            NavTab::Tray => !self.store.is_empty(),
            NavTab::Calendar => !self.cached_calendar.is_empty(),
            NavTab::SettingsChooser | NavTab::Privacy => false,
        }
    }

    fn sync_target(&mut self, instant: bool) {
        let cs = self.capsule_state();
        let has_act = !matches!(cs, capsule::CapsuleState::Idle { cam: false, mic: false }) || self.pill.is_some();
        self.fsm.handle(FsmInput::ActivitiesChanged(has_act));
        let actionable = self.pill.as_ref().is_some_and(pill::PillContent::is_actionable);
        self.fsm.handle(FsmInput::ActionablePill(actionable));

        let (tw, th) = self.desired_size();
        let instant = instant || self.cfg.effective_reduce_motion();
        let prev_target = self.anim.target();
        self.anim.set_target(tw, th, instant);
        if (prev_target.0 - tw).abs() > 0.5 || (prev_target.1 - th).abs() > 0.5 || instant {
            self.update_transition_region();
        }

        if let Some(idx) = MAIN_TABS.iter().position(|&t| t == self.tab) {
            let (slot_w, _) = tab_slot_size(self.cfg.bulk_mode);
            self.anim.set_tab_target(main_tab_x(self.cfg.bulk_mode, idx), slot_w, instant);
        }

        if let Some(conn) = &self.connectors {
            let m_active = self.cached_media.active;
            conn.update_state(IsletState {
                media_active: m_active,
                glass: self.renderer.is_glass(),
                bulk_mode: self.cfg.bulk_mode,
                available_capsule_width: if m_active { 112 } else { 180 },
                reduce_motion: self.cfg.effective_reduce_motion(),
            });
        }
        self.update_frame_timer();
    }

    /// Sets the OS hit-test region ONCE for a size transition covering both current
    /// and target footprints + blur headroom (never per-frame during springs, so DWM
    /// commits never race with `SetWindowRgn` and hover zone never drops out mid-expand).
    fn update_transition_region(&mut self) {
        let (cw, ch) = self.anim.size();
        let (tw, th) = self.anim.target();
        let zone = Some((self.cfg.hover_zone_width, self.cfg.hover_zone_height));
        if self.anim.body_in_flight() {
            self.region_settled = false;
            window::set_region(
                self.hwnd,
                &self.placement,
                (cw.max(tw) + 40.0, ch.max(th) + 24.0),
                zone,
            );
        } else {
            self.settle_region();
        }
    }

    /// Tightens the OS click-through region ONCE after a morph settles.
    fn settle_region(&mut self) {
        let (tw, th) = self.anim.target();
        let zone = (!self.fsm.mode().is_open()).then_some((self.cfg.hover_zone_width, self.cfg.hover_zone_height));
        window::set_region(self.hwnd, &self.placement, (tw, th), zone);
        self.region_settled = true;
    }

    fn needs_frames(&self) -> bool {
        if self.cfg.effective_reduce_motion() {
            return false;
        }
        // Only shimmer liquid gold when OPEN and on a page that actually renders liquid gold!
        let liquid = self.cfg.accent_mode == AccentMode::Liquid
            && self.fsm.mode().is_open()
            && self.pill.is_none()
            && self.tab_has_liquid_fill();
        let spin = self.track_spin_start.is_some_and(|t| t.elapsed() < Duration::from_millis(620));
        let blink = self.blink_until.is_some_and(|t| Instant::now() < t);
        let tint_moving = (self.body_color.r - self.target_body.r).abs() > 0.004
            || (self.body_color.g - self.target_body.g).abs() > 0.004
            || (self.body_color.b - self.target_body.b).abs() > 0.004;
        self.anim.body_in_flight()
            || !self.anim.settled()
            || self.expand_morph_active()
            || self.hero_morph_active()
            || self.pill_shape_morph_active()
            || liquid
            || spin
            || blink
            || tint_moving
            || self.viz_active()
            || self.ai_meter_active()
            || self.renderer.morphing()
    }

    fn update_frame_timer(&mut self) {
        if self.frame_timer.is_invalid() {
            return;
        }
        let want = self.needs_frames() && !self.fullscreen && !self.paused;
        unsafe {
            if want && !self.frames_on {
                self.frames_on = true;
                self.last_frame_qpc = sys::qpc();
                self.last_refresh = 0;
                let period_ms = (sys::frame_period_ms() / 2).max(4) as i64;
                let due: i64 = -period_ms * 10_000;
                let _ = SetWaitableTimer(self.frame_timer, &due, period_ms as i32, None, None, false);
            } else if !want && self.frames_on {
                self.frames_on = false;
                let _ = CancelWaitableTimer(self.frame_timer);
            }
        }
    }

    fn step_visualizer(&mut self, dt: f32, now_qpc: i64) {
        let playing = self.cached_media.active && self.cached_media.playing;
        if playing && self.audio_meter.is_none() {
            self.audio_meter = audio::meter();
        } else if !playing && self.audio_meter.is_some() && !self.viz_active() {
            self.audio_meter = None;
        }

        let amp = if playing {
            match &self.audio_meter {
                Some(meter) => {
                    let raw = audio::peak(meter);
                    if raw > 0.003 {
                        raw.powf(0.52).clamp(0.08, 1.0)
                    } else {
                        // Gentle low idle pulse while playing silence/intro so user sees live state
                        0.12
                    }
                }
                None => 0.55,
            }
        } else {
            0.0
        };

        if playing {
            self.viz_phase = (self.viz_phase + dt).rem_euclid(1000.0);
        }

        const WEIGHTS: [f32; 4] = [0.76, 1.0, 0.88, 0.64];
        const FREQS: [f32; 4] = [7.4, 11.2, 9.1, 6.3];
        const PHASES: [f32; 4] = [0.0, 1.7, 3.1, 4.6];
        let mut changed = false;
        for i in 0..4 {
            let target = if playing {
                let wave = 0.52 + 0.48 * (self.viz_phase * FREQS[i] + PHASES[i]).sin().abs();
                (amp * WEIGHTS[i] * wave).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let rate = if target > self.viz_bars[i] { 26.0 } else { 8.0 };
            let k = 1.0 - (-dt * rate).exp();
            let prev = self.viz_bars[i];
            self.viz_bars[i] += (target - prev) * k;
            if self.viz_bars[i] < 0.01 && target == 0.0 {
                self.viz_bars[i] = 0.0;
            }
            if (self.viz_bars[i] - prev).abs() > 0.005 {
                changed = true;
            }
        }

        // Throttle tiny visualizer layer repaints to ~30 Hz (33ms) -> near-zero CPU!
        let viz_ms = (now_qpc - self.last_viz_qpc) as f64 * 1000.0 / sys::qpc_freq();
        if changed && viz_ms >= 33.0 {
            self.last_viz_qpc = now_qpc;
            self.viz_dirty = true;
        }
    }

    fn on_frame_tick(&mut self) {
        if let Some((refresh, _)) = sys::vblank() {
            if refresh == self.last_refresh {
                return;
            }
            self.last_refresh = refresh;
        }
        let now = sys::qpc();
        let dt = (((now - self.last_frame_qpc) as f64 / sys::qpc_freq()) as f32).clamp(0.001, 0.04);
        self.last_frame_qpc = now;

        // Check TTL expiration on connected widget
        if let Some(exp) = self.widget_expires {
            if Instant::now() >= exp {
                self.active_widget = None;
                self.widget_expires = None;
                self.open_dirty = true;
                self.nav_dirty = true;
                self.compact_dirty = true;
                self.sync_target(false);
            }
        }

        self.anim.step(dt);
        let in_flight = self.anim.body_in_flight() || self.expand_morph_active();
        let morphing = self.renderer.morphing();

        if self.fsm.mode().is_open() {
            if !self.anim.tab_x.settled() || !self.anim.tab_w.settled() {
                self.nav_dirty = true;
            }
            if !self.anim.sub_x.settled() || !self.anim.sub_w.settled() {
                self.sub_dirty = true;
            }
            // Never block AI meter sweep behind `in_flight` — smoothly animate 0% -> target
            // right while expanding instead of freezing at 0% and flashing at the end!
            if let Some(t0) = self.ai_meter_start {
                if !self.cfg.effective_reduce_motion() {
                    self.open_dirty = true;
                    if t0.elapsed().as_secs_f32() >= AI_METER_SECS {
                        self.ai_meter_start = None;
                    }
                } else {
                    self.ai_meter_start = None;
                }
            }
            if !in_flight && (!self.anim.accent_x.settled() || !self.anim.accent_w.settled()) {
                self.open_dirty = true;
            }
        }

        // Smooth meter pill bar spring (zero blur!)
        if matches!(self.pill, Some(pill::PillContent::Meter { .. })) && !self.anim.pill_meter.settled() {
            self.compact_dirty = true;
        }

        // Live Core Audio visualizer (updates only a tiny 26x22 / 24x28 GPU layer at 30 Hz!)
        self.step_visualizer(dt, now);

        // Music time/lyrics updates (NEVER 120 Hz full-page redraws!):
        // - With lyrics visible: 15 Hz (66ms) for smooth karaoke sweep
        // - Player only: 1 Hz (only when the mm:ss second changes!)
        if self.cached_media.active
            && self.cached_media.playing
            && self.fsm.mode().is_open()
            && self.pill.is_none()
            && self.tab == NavTab::Music
            && !in_flight
            && !morphing
        {
            let pos = self.cached_media.position_now();
            let lyrics_visible = (self.cfg.bulk_mode || self.music_lyrics_compact) && !self.cached_lyrics.lines.is_empty();
            if lyrics_visible {
                let lms = (now - self.last_lyric_qpc) as f64 * 1000.0 / sys::qpc_freq();
                if lms >= 66.0 {
                    self.last_lyric_qpc = now;
                    self.open_dirty = true;
                }
            } else {
                let sec = pos.floor() as u64;
                if sec != self.last_music_sec {
                    self.last_music_sec = sec;
                    self.open_dirty = true;
                }
            }
        }

        // Seamless periodic liquid gold shimmer: ONLY when open, settled (not springing/morphing), at 20 Hz (50ms) over a 7.5s seamless loop!
        if self.cfg.accent_mode == AccentMode::Liquid
            && !self.cfg.effective_reduce_motion()
            && self.fsm.mode().is_open()
            && self.pill.is_none()
            && !in_flight
            && !morphing
            && self.tab_has_liquid_fill()
        {
            let elapsed_ms = (now - self.last_shimmer_qpc) as f64 * 1000.0 / sys::qpc_freq();
            if elapsed_ms >= 50.0 {
                self.last_shimmer_qpc = now;
                self.gold_phase = (self.gold_phase + (elapsed_ms as f32 / 7500.0)).rem_euclid(1.0);
                self.open_dirty = true;
            }
        }

        // Album tint smooth blend
        if (self.body_color.r - self.target_body.r).abs() > 0.002
            || (self.body_color.g - self.target_body.g).abs() > 0.002
            || (self.body_color.b - self.target_body.b).abs() > 0.002
        {
            self.body_color = tint::mix(self.body_color, self.target_body, (dt * 4.5).clamp(0.0, 1.0));
            let _ = self.renderer.set_body(self.body_color);
        }

        self.render_frame();

        if !self.needs_frames() {
            let _ = self.renderer.set_shape_blur(0.0);
            let _ = self.renderer.set_group_blur(G_OPEN, 0.0);
            let _ = self.renderer.set_group_blur(G_COMPACT, 0.0);
            let _ = self.renderer.hero_blur(0.0);
            let _ = self.renderer.hero_title_place(0.0, 0.0, 1.0, 0.0);
            let _ = self.renderer.hero_title_blur(0.0);
            self.expand_morph = None;
            self.hero_morph = None;
            self.hero_leaving_music = false;
            self.pill_shape_morph = None;
            self.track_spin_start = None;
            self.ai_meter_start = None;
            if !self.region_settled {
                self.settle_region();
            }
            if let Err(_e) = self.renderer.commit() {
                crate::log!("commit failed: {_e:?}");
            }
            self.update_frame_timer();
        }
    }

    fn redraw_all(&mut self) {
        self.open_dirty = true;
        self.sub_dirty = true;
        self.nav_dirty = true;
        self.compact_dirty = true;
        self.viz_dirty = true;
        self.render_frame();
    }

    fn render_frame(&mut self) {
        let (w, h) = self.anim.size();
        let (_, open_h) = expanded_size(self.cfg.bulk_mode);
        let open_t = ((h - self.cfg.idle_height) / (open_h - self.cfg.idle_height)).clamp(0.0, 1.0);
        let reduce = self.cfg.effective_reduce_motion();
        let is_open = self.fsm.mode().is_open() && self.pill.is_none();

        // 0-ms GPU-composited body + Glass HostBackdropBrush clip + auto-hide lift
        if let Err(_e) = self.renderer.set_shape(w, h) {
            crate::log!("set_shape failed: {_e:?}");
        }
        let lift = if self.cfg.auto_hide && !self.fsm.mode().is_open() && self.pill.is_none() {
            (self.cfg.idle_height - 4.0).max(0.0)
        } else {
            0.0
        };
        let _ = self.renderer.set_lift(lift);
        self.renderer.glass_visible(!self.fullscreen && !self.paused);

        // Tighten click-through region ONCE after body spring settles (never per-frame!).
        if !self.region_settled && !self.anim.body_in_flight() && !self.expand_morph_active() {
            self.settle_region();
        }

        // Open content (fixed target dimensions — ZERO reflow jitter while springing!)
        if !is_open && open_t < 0.02 && self.was_open_vis && !self.expand_morph_active() {
            // Clear any lingering morph ghost after collapse so next open is 100% clean!
            self.renderer.clear_morphs(G_OPEN);
            self.was_open_vis = false;
        } else if is_open {
            self.was_open_vis = true;
        }

        let show_open_viz = is_open && self.tab == NavTab::Music && (self.cfg.bulk_mode || !self.music_lyrics_compact);
        if is_open && (self.open_dirty || self.sub_dirty || self.nav_dirty || (self.viz_dirty && show_open_viz)) {
            let page = self.open_dirty;
            let sub = self.sub_dirty;
            let nav = self.nav_dirty;
            let viz = self.viz_dirty || page;
            let morph_dir = if reduce {
                self.page_morph_dir = None;
                None
            } else {
                self.page_morph_dir.take()
            };
            let sub_morph = if reduce {
                self.sub_morph_dir = None;
                None
            } else {
                self.sub_morph_dir.take()
            };
            self.draw_open_surface(nav, sub, page, viz, sub_morph, morph_dir);
            self.open_dirty = false;
            self.sub_dirty = false;
            self.nav_dirty = false;
            if show_open_viz {
                self.viz_dirty = false;
            }
        }

        // Compact capsule OR active pill surface — ALWAYS anchored to exact compact width!
        let cap_state = self.capsule_state();
        let cap_kind = cap_state.kind_id();
        if self.pill.is_none() && cap_kind != self.last_cap_kind {
            if !is_open && !reduce {
                self.compact_morph = true;
                self.pill_shape_morph = Some(Instant::now());
            }
            self.compact_dirty = true;
            self.last_cap_kind = cap_kind;
        }
        let cap_w = capsule::capsule_width(&cap_state);
        let compact_w = self.pill.as_ref().map(|p| p.size().0).unwrap_or(cap_w);
        let show_cap_viz = self.pill.is_none() && !is_open && cap_state.shows_visualizer();

        if self.compact_dirty || self.lock_dynamic_dirty || (self.viz_dirty && show_cap_viz) {
            let full = self.compact_dirty;
            let cm = std::mem::take(&mut self.compact_morph) && !reduce;
            let ld = std::mem::take(&mut self.lock_dynamic_dirty);
            let ldm = std::mem::take(&mut self.lock_dynamic_morph) && !reduce;
            let viz = self.viz_dirty || full;
            self.draw_compact_surface(&cap_state, compact_w, full, cm.then_some(0.0), ld, ldm.then_some(0.0), viz);
            self.compact_dirty = false;
            if show_cap_viz {
                self.viz_dirty = false;
            }
        }

        // Gentle silhouette blur pulse during pill / resting-state swaps (Idle/Music <-> Caps/Vol/Bright)
        let mut pill_sb = 0.0f32;
        if let Some(t0) = self.pill_shape_morph {
            let raw = (t0.elapsed().as_secs_f32() / PILL_SHAPE_MORPH_SECS).clamp(0.0, 1.0);
            if raw >= 0.995 || reduce {
                self.pill_shape_morph = None;
            } else if !self.renderer.is_glass() {
                pill_sb = (std::f32::consts::PI * raw).sin() * 5.0;
            }
        }

        let cap_has_art = self.pill.is_none() && self.cached_media.active && !self.media_idle_hidden;
        let exp_has_art = self.pill.is_none()
            && self.tab == NavTab::Music
            && !(!self.cfg.bulk_mode && self.music_lyrics_compact)
            && self.cached_media.active;
        let music_choreo = !reduce && cap_has_art && exp_has_art;

        // Optical morph-blur envelopes for island EXPANSION, COMPACTION, and PILL transitions.
        // Overlapping smoothstep crossfades + calibrated blur (`<= 7.2px` logical) ensure
        // combined luminance NEVER dips into a black void on any tab.
        let (open_alpha, open_blur, open_dy, open_scale, rest_alpha, rest_blur, rest_scale, shape_blur, hero_title_alpha) =
            if self.pill.is_some() {
                self.expand_morph = None;
                let (oa, ob, os) = if !reduce && self.was_open_vis {
                    if let Some(t0) = self.pill_shape_morph {
                        let o_out = (t0.elapsed().as_secs_f32() / 0.18).clamp(0.0, 1.0);
                        let a = (1.0 - smoothstep(0.0, 1.0, o_out)) * smoothstep(0.04, 0.45, open_t);
                        let b = if a <= 0.01 { 0.0 } else { smoothstep(0.0, 1.0, o_out) * 7.5 };
                        (a, b, 1.0 - 0.05 * o_out)
                    } else {
                        (0.0, 0.0, 1.0)
                    }
                } else {
                    (0.0, 0.0, 1.0)
                };
                (oa, ob, 0.0, os, 1.0, 0.0, 1.0, pill_sb, 0.0)
            } else if reduce {
                self.expand_morph = None;
                if is_open {
                    (1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0)
                } else {
                    (0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 1.0, 0.0, 0.0)
                }
            } else if let Some((t0, expanding)) = self.expand_morph {
                let elapsed = t0.elapsed().as_secs_f32();
                let dur = if expanding { EXPAND_MORPH_SECS } else { COMPACT_MORPH_SECS };
                let raw = (elapsed / dur).clamp(0.0, 1.0);
                let done = raw >= 0.995;
                if done {
                    self.expand_morph = None;
                }
                if expanding {
                    let c_end = if music_choreo { 0.30 } else { 0.44 };
                    let c_fade = smoothstep(0.02, c_end, raw);
                    let ra = if done { 0.0 } else { 1.0 - c_fade };
                    let rb = if ra <= 0.01 { 0.0 } else { c_fade * 6.2 };
                    let rs = 1.0 - c_fade * 0.05;

                    let (oa, ob, ody, os, hta) = if done {
                        (1.0, 0.0, 0.0, 1.0, 0.0)
                    } else if music_choreo {
                        // Travelling cover + title launch with smooth ease-in + dynamic blur
                        // while the expanded player morph-blurs seamlessly around them (zero black void!).
                        let a = smoothstep(0.06, 0.56, raw);
                        let b = if a <= 0.01 {
                            0.0
                        } else {
                            (1.0 - smoothstep(0.04, 0.92, raw)).powf(1.2) * 7.2
                        };
                        let in_e = smoothstep(0.0, 0.85, raw);
                        let ta = smoothstep(0.0, 0.14, raw) * (1.0 - smoothstep(0.46, 0.76, raw));
                        (a, b, (1.0 - in_e) * -7.0, 0.955 + 0.045 * in_e, ta)
                    } else {
                        // Non-Music tabs overlap G_COMPACT cleanly so luminance never dips dark!
                        let a = smoothstep(0.02, 0.48, raw);
                        let b = if a <= 0.01 {
                            0.0
                        } else {
                            (1.0 - smoothstep(0.02, 0.90, raw)).powf(1.2) * 7.2
                        };
                        let in_e = smoothstep(0.0, 0.85, raw);
                        (a, b, (1.0 - in_e) * -7.0, 0.95 + 0.05 * in_e, 0.0)
                    };
                    (oa, ob, ody, os, ra, rb, rs, pill_sb, hta)
                } else {
                    let o_fade = smoothstep(0.0, 0.48, raw);
                    let oa = if done { 0.0 } else { 1.0 - o_fade };
                    let ob = if oa <= 0.01 { 0.0 } else { o_fade * 7.0 };
                    let ody = -6.0 * o_fade;
                    let os = 1.0 - 0.05 * o_fade;
                    let ra = if done { 1.0 } else { smoothstep(0.18, 0.78, raw) };
                    let rb = if done || ra <= 0.01 {
                        0.0
                    } else {
                        (1.0 - smoothstep(0.18, 0.95, raw)).powf(1.2) * 6.5
                    };
                    let rs = if done { 1.0 } else { 0.95 + 0.05 * smoothstep(0.18, 0.90, raw) };
                    let hta = if done || !music_choreo {
                        0.0
                    } else {
                        smoothstep(0.0, 0.16, raw) * (1.0 - smoothstep(0.68, 0.92, raw))
                    };
                    (oa, ob, ody, os, ra, rb, rs, pill_sb, hta)
                }
            } else if is_open {
                (1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0)
            } else {
                (0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 1.0, pill_sb, 0.0)
            };

        if let Err(_e) = self.renderer.set_shape_blur(shape_blur) {
            crate::log!("set_shape_blur failed: {_e:?}");
        }
        let _ = self.renderer.group_opacity(G_OPEN, open_alpha);
        if let Err(_e) = self.renderer.set_group_blur(G_OPEN, open_blur) {
            crate::log!("set_group_blur(OPEN) failed: {_e:?}");
        }
        let _ = self.renderer.group_transform(G_OPEN, 0.0, open_dy, open_scale);

        let _ = self.renderer.group_opacity(G_COMPACT, rest_alpha);
        if let Err(_e) = self.renderer.set_group_blur(G_COMPACT, rest_blur) {
            crate::log!("set_group_blur(COMPACT) failed: {_e:?}");
        }
        let _ = self.renderer.group_transform(G_COMPACT, 0.0, 0.0, rest_scale);

        // Matched-geometry Hero Album Art + Travelling Track Title!
        if cap_has_art != self.last_cap_has_art {
            self.last_cap_has_art = cap_has_art;
            if !is_open && !reduce && self.expand_morph.is_none() {
                self.hero_morph = Some((Instant::now(), cap_has_art));
            }
        }

        let (hm_alpha, hm_blur, hm_scale, hm_active) = if let Some((t0, entering)) = self.hero_morph {
            if reduce || is_open || self.expand_morph.is_some() {
                self.hero_morph = None;
                (1.0, 0.0, 1.0, false)
            } else {
                let dur = if entering { HERO_MORPH_IN_SECS } else { HERO_MORPH_OUT_SECS };
                let raw = (t0.elapsed().as_secs_f32() / dur).clamp(0.0, 1.0);
                if raw >= 0.995 {
                    self.hero_morph = None;
                    (if entering { 1.0 } else { 0.0 }, 0.0, 1.0, false)
                } else if entering {
                    let a = smoothstep(0.04, 0.68, raw);
                    let b = (1.0 - smoothstep(0.04, 0.95, raw)).powf(1.2) * 7.5;
                    let sc = 0.86 + 0.14 * smoothstep(0.0, 0.90, raw);
                    (a, b, sc, true)
                } else {
                    let fade = smoothstep(0.0, 0.85, raw);
                    let a = 1.0 - fade;
                    let b = fade * 7.5;
                    let sc = 1.0 - 0.14 * fade;
                    (a, b, sc, true)
                }
            }
        } else {
            (1.0, 0.0, 1.0, false)
        };

        if cap_has_art || exp_has_art || (hm_active && self.cached_media.active) {
            let (ex, ey, es, er) = expanded_art_anchor(self.cfg.bulk_mode);
            let art = self.cached_media.art.clone();
            let _ = self.renderer.hero_art(art.as_ref(), es, er);
            let cap_x = -cap_w * 0.5 + 13.0;
            let cap_y = 7.0;
            let cap_s = 20.0;
            let cap_r = 10.0;
            let spin_deg = if open_t < 0.15 {
                self.track_spin_start
                    .map(|ts| {
                        let p = (ts.elapsed().as_secs_f32() / 0.58).clamp(0.0, 1.0);
                        (1.0 - (1.0 - p).powi(3)) * 360.0
                    })
                    .unwrap_or(0.0)
            } else {
                0.0
            };

            // Blend physical zero-jerk FluidSpring progress with smoothstep for pronounced
            // ease-in + buttery deceleration, and apply kinetic mid-flight blur while moving.
            let ease_t = open_t * 0.45 + smoothstep(0.0, 1.0, open_t) * 0.55;
            let body_moving = !reduce && (self.anim.body_in_flight() || self.expand_morph.is_some());
            let motion_bell = if body_moving {
                (std::f32::consts::PI * ease_t).sin().max(0.0).powf(0.85)
            } else {
                0.0
            };

            if cap_has_art && exp_has_art && !hm_active {
                if is_open && !body_moving {
                    if let Some((ia, ib, idx)) = self.renderer.layer_morph_state(G_OPEN, 2) {
                        // Entering Music via tab switch (or track change): travel in lockstep with Layer 2!
                        let _ = self.renderer.hero_place(ex + idx, ey, es, er, ia, 0.0);
                        let _ = self.renderer.hero_blur(ib);
                    } else {
                        let _ = self.renderer.hero_place(ex, ey, es, er, 1.0, spin_deg);
                        let _ = self.renderer.hero_blur(0.0);
                    }
                } else {
                    let ax = cap_x + (ex - cap_x) * ease_t;
                    let ay = cap_y + (ey - cap_y) * ease_t;
                    let asz = cap_s + (es - cap_s) * ease_t;
                    let ar = cap_r + (er - cap_r) * ease_t;
                    let _ = self.renderer.hero_place(ax, ay, asz, ar, 1.0, spin_deg);
                    let _ = self.renderer.hero_blur(motion_bell * 4.5);
                }
            } else if is_open && !exp_has_art && self.hero_leaving_music {
                if let Some((oa, ob, odx)) = self.renderer.layer_morph_out_state(G_OPEN, 2) {
                    // Leaving Music via tab switch: glide & blur cover art out with the page!
                    let _ = self.renderer.hero_place(ex + odx, ey, es, er, oa, 0.0);
                    let _ = self.renderer.hero_blur(ob);
                } else {
                    self.hero_leaving_music = false;
                    let _ = self.renderer.hero_place(0.0, 0.0, 20.0, 10.0, 0.0, 0.0);
                    let _ = self.renderer.hero_blur(0.0);
                }
            } else if cap_has_art || hm_active {
                let s = cap_s * hm_scale;
                let dx = (cap_s - s) * 0.5;
                let alpha = if hm_active { hm_alpha } else { rest_alpha };
                let blur = if hm_active { hm_blur } else { rest_blur };
                let _ = self.renderer.hero_place(cap_x + dx, cap_y + dx, s, s * 0.5, alpha, spin_deg);
                let _ = self.renderer.hero_blur(blur);
            } else {
                let _ = self.renderer.hero_place(ex, ey, es, er, open_alpha, 0.0);
                let _ = self.renderer.hero_blur(open_blur);
            }

            // Travelling Track Title glides with matching ease-in + dynamic motion blur!
            if music_choreo && hero_title_alpha > 0.005 {
                let title = if self.cached_media.title.is_empty() {
                    "Playing"
                } else {
                    self.cached_media.title.as_str()
                };
                let (ex_tx, ex_ty, ex_tw) = expanded_title_anchor(self.cfg.bulk_mode);
                let _ = self.renderer.hero_title_set(&mut self.text, title, self.cfg.bulk_mode, ex_tw);
                let cap_tx = -cap_w * 0.5 + 41.0;
                let cap_ty = 9.0;
                let cap_scale = if self.cfg.bulk_mode { 0.70 } else { 0.76 };
                let tx = cap_tx + (ex_tx - cap_tx) * ease_t;
                let ty = cap_ty + (ex_ty - cap_ty) * ease_t;
                let sc = cap_scale + (1.0 - cap_scale) * ease_t;
                let _ = self.renderer.hero_title_place(tx, ty, sc, hero_title_alpha);
                let _ = self.renderer.hero_title_blur(motion_bell * 3.8);
            } else {
                let _ = self.renderer.hero_title_place(0.0, 0.0, 1.0, 0.0);
                let _ = self.renderer.hero_title_blur(0.0);
            }
        } else {
            self.hero_leaving_music = false;
            let _ = self.renderer.hero_place(0.0, 0.0, 20.0, 10.0, 0.0, 0.0);
            let _ = self.renderer.hero_blur(0.0);
            let _ = self.renderer.hero_title_place(0.0, 0.0, 1.0, 0.0);
            let _ = self.renderer.hero_title_blur(0.0);
        }

        // Advance morphs BEFORE commit so frame 0 already has active blur + slide (zero stale flash!)
        let _ = self.renderer.step_morphs();
        if let Err(_e) = self.renderer.commit() {
            crate::log!("commit failed: {_e:?}");
        }
        if self.needs_frames() && !self.frames_on {
            self.update_frame_timer();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_open_surface(
        &mut self,
        nav: bool,
        sub: bool,
        page: bool,
        viz: bool,
        sub_morph_dir: Option<f32>,
        morph_dir: Option<f32>,
    ) {
        let theme = self.theme();
        let (ew, eh) = expanded_size(theme.bulk);
        let (_, pad_t, _) = expanded_padding(theme.bulk);
        let nav_cut = (pad_t + nav_height(theme.bulk) - 6.0).max(46.0);
        let tab = self.tab;
        let has_sub = matches!(tab, NavTab::Ai | NavTab::Settings);
        let body_top = match tab {
            NavTab::Ai => ai::body_top(theme.bulk),
            NavTab::Settings => settings::body_top(theme.bulk),
            _ => nav_cut,
        };
        let pill_x = self.anim.tab_x.pos;
        let pill_w = self.anim.tab_w.pos;
        let sub_x = self.anim.sub_x.pos;
        let sub_w = self.anim.sub_w.pos;
        let accent_x = self.anim.accent_x.pos;
        let accent_w = self.anim.accent_w.pos;
        let meter_t = self.ai_meter_progress();
        let pos_sec = self.cached_media.position_now();
        let conn_label = self
            .active_widget
            .as_ref()
            .map(|w| w.value.as_str())
            .filter(|s| !s.is_empty())
            .or(self.v1_capsule_text.as_deref())
            .map(str::to_string);
        let show_privacy = self.cfg.privacy;
        let cam_on = show_privacy && !self.privacy_usage.cam.is_empty();
        let mic_on = show_privacy && !self.privacy_usage.mic.is_empty();
        let ctrl_st = controls::ControlState {
            volume: self.volume_val,
            muted: self.volume_muted,
            brightness: self.brightness_val,
            wifi: self.radios.wifi.unwrap_or(true),
            bluetooth: self.radios.bluetooth.unwrap_or(false),
            dark_mode: self.dark_mode,
            glass: self.renderer.is_glass(),
            bulk: self.cfg.bulk_mode,
            eyes: self.cfg.googly_eyes,
        };
        let notif_status = self.notifications.status();
        let music_lyrics_compact = self.music_lyrics_compact;
        let viz_bars = self.viz_bars;
        let cal_year = self.cal_year;
        let cal_month = self.cal_month;
        let cal_selected = self.cal_selected;
        let today = Ymd::today();
        let drag_over = self.drag_over;
        let tray_drag = match self.dragging {
            Some(DragKind::TrayItem { id, .. }) => Some(tray_view::TrayDragTarget::Item(id)),
            Some(DragKind::TrayAll { .. }) => Some(tray_view::TrayDragTarget::All),
            _ => None,
        };
        let tray_copied = self.tray_copied;
        let now = now_ms();

        let media = &self.cached_media;
        let lyr = &self.cached_lyrics;
        let cal_evs = &self.cached_calendar;
        let provs = &self.cached_providers;
        let cfg = &self.cfg;
        let ai_sub = self.ai_sub;
        let settings_sub = self.settings_sub;
        let cam_apps = &self.privacy_usage.cam;
        let mic_apps = &self.privacy_usage.mic;
        let widget = self.active_widget.as_ref();
        let store = &self.store;
        let text = &mut self.text;

        // Layer 0: Main top navbar (NEVER blurs)
        if nav {
            let nav_def = LayerDef::new(0.0, 0.0, ew, nav_cut + 2.0, false);
            let _ = self.renderer.draw_layer(G_OPEN, 0, (-ew * 0.5, 0.0), nav_def, None, |dc, r| {
                crate::ui::navbar::draw_main_navbar(
                    dc,
                    r,
                    text,
                    &theme,
                    tab,
                    pill_x,
                    pill_w,
                    conn_label.as_deref(),
                    show_privacy,
                    cam_on,
                    mic_on,
                );
                Ok(())
            });
            let _ = self.renderer.layer_opacity(G_OPEN, 0, 1.0);
        }

        // Layer 1: Stationary sub-header for AI & Settings (NEVER blurs when switching sub-tabs!)
        if has_sub {
            if sub {
                let sub_def = LayerDef::new(0.0, nav_cut, ew, (body_top - nav_cut + 2.0).max(1.0), false);
                let _ = self.renderer.draw_layer(G_OPEN, 1, (-ew * 0.5, 0.0), sub_def, sub_morph_dir, |dc, r| {
                    match tab {
                        NavTab::Ai => ai::draw_sub_header(dc, r, text, &theme, provs, ai_sub, sub_x, sub_w, cfg.ai_pin),
                        NavTab::Settings => settings::draw_sub_header(dc, r, text, &theme, settings_sub, sub_x, sub_w),
                        _ => {}
                    }
                    Ok(())
                });
                let _ = self.renderer.layer_opacity(G_OPEN, 1, 1.0);
            }
        } else if sub || page {
            if let Some(dir) = sub_morph_dir.or(morph_dir) {
                let _ = self.renderer.morph_out_layer(G_OPEN, 1, dir);
            } else {
                self.renderer.clear_layer(G_OPEN, 1);
            }
        }

        // Layer 2: Page body (cropped below sub-header on AI/Settings -> ONLY this blurs on sub-tab switch!)
        if page {
            let page_def = LayerDef::new(0.0, body_top, ew, (eh - body_top).max(1.0), false);
            let _ = self.renderer.draw_layer(G_OPEN, 2, (-ew * 0.5, 0.0), page_def, morph_dir, |dc, r| {
                match tab {
                    NavTab::Music => music::draw(dc, r, text, &theme, media, lyr, pos_sec, music_lyrics_compact, None),
                    NavTab::Calendar => calendar::draw(dc, r, text, &theme, cal_year, cal_month, cal_selected, today, cal_evs),
                    NavTab::Ai => ai::draw_body(dc, r, text, &theme, provs, ai_sub, meter_t, cfg.ai_pin),
                    NavTab::Tray => tray_view::draw(
                        dc,
                        r,
                        text,
                        &theme,
                        store,
                        now,
                        tray_view::TrayUiState { drag_over, dragging: tray_drag, copied_id: tray_copied },
                    ),
                    NavTab::Controls => controls::draw(dc, r, text, &theme, &ctrl_st),
                    NavTab::SettingsChooser => settings::draw_chooser(dc, r, text, &theme),
                    NavTab::Settings => settings::draw_body(
                        dc,
                        r,
                        text,
                        &theme,
                        cfg,
                        settings_sub,
                        accent_x,
                        accent_w,
                        notif_status,
                    ),
                    NavTab::Privacy => privacy_view::draw(dc, r, text, &theme, cam_apps, mic_apps),
                    NavTab::Connector => connector::draw(dc, r, text, &theme, widget),
                }
                Ok(())
            });
            let _ = self.renderer.layer_opacity(G_OPEN, 2, 1.0);
        }

        // Layer 3: Dedicated tiny 24x28 GPU layer for the live Music visualizer
        let show_viz = tab == NavTab::Music && (theme.bulk || !music_lyrics_compact);
        if show_viz {
            if viz {
                let vr = music::visualizer_rect(theme.bulk);
                let vdef = LayerDef::new(vr[0], vr[1], vr[2], vr[3], false);
                let viz_morph = if page { morph_dir } else { None };
                let _ = self.renderer.draw_layer(G_OPEN, 3, (-ew * 0.5, 0.0), vdef, viz_morph, |dc, _r| {
                    music::draw_visualizer(dc, &theme, theme.bulk, viz_bars);
                    Ok(())
                });
                let _ = self.renderer.layer_opacity(G_OPEN, 3, 1.0);
            }
            self.renderer.trim_layers(G_OPEN, 4);
        } else if let Some(dir) = morph_dir {
            let _ = self.renderer.morph_out_layer(G_OPEN, 3, dir);
            self.renderer.trim_layers(G_OPEN, 4);
        } else {
            self.renderer.trim_layers(G_OPEN, 3);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_compact_surface(
        &mut self,
        cs: &capsule::CapsuleState,
        w: f32,
        full: bool,
        morph_dir: Option<f32>,
        lock_dyn: bool,
        lock_dyn_morph: Option<f32>,
        viz: bool,
    ) {
        let theme = self.theme();
        let pill_opt = self.pill.clone();
        let h = pill_opt.as_ref().map(|p| p.size().1).unwrap_or(self.cfg.idle_height);
        let googly = self.cfg.googly_eyes;
        let idle_clock = self.cfg.idle_clock.then(|| self.clock_str.clone());
        let eye_off = self.eye_offset;
        let blink = self
            .blink_until
            .map(|t| {
                let left = t.saturating_duration_since(Instant::now()).as_secs_f32() / 0.14;
                left.clamp(0.0, 1.0)
            })
            .unwrap_or(0.0);
        let viz_bars = self.viz_bars;
        let smooth_meter = self.anim.pill_meter_val();
        let text = &mut self.text;

        if let Some(pill::PillContent::Lock { label, on }) = &pill_opt {
            // Split Lock pill into 2 layers:
            // Layer 0 = static label text (never blurs on ON/OFF toggle)
            // Layer 1 = lock emblem + ON/OFF badge (morph-blurs in place on toggle!)
            let def = LayerDef::new(-w * 0.5, 0.0, w, h, false);
            if full {
                let _ = self.renderer.draw_layer(G_COMPACT, 0, (0.0, 0.0), def, morph_dir, |dc, r| {
                    pill::draw_lock_label(dc, r, text, label);
                    Ok(())
                });
                let _ = self.renderer.layer_opacity(G_COMPACT, 0, 1.0);
            }
            if full || lock_dyn {
                let dyn_m = if full { morph_dir } else { lock_dyn_morph };
                let _ = self.renderer.draw_layer(G_COMPACT, 1, (0.0, 0.0), def, dyn_m, |dc, r| {
                    pill::draw_lock_dynamic(dc, r, text, &theme, *on);
                    Ok(())
                });
                let _ = self.renderer.layer_opacity(G_COMPACT, 1, 1.0);
            }
            self.renderer.trim_layers(G_COMPACT, 2);
            return;
        }

        if full {
            let def = LayerDef::new(-w * 0.5, 0.0, w, h, false);
            let _ = self.renderer.draw_layer(G_COMPACT, 0, (0.0, 0.0), def, morph_dir, |dc, r| {
                if let Some(p) = &pill_opt {
                    pill::draw_with_meter(dc, r, text, &theme, p, Some(smooth_meter));
                } else {
                    capsule::draw(dc, r, text, &theme, cs, w, googly, idle_clock.as_deref(), eye_off, blink, None);
                }
                Ok(())
            });
            let _ = self.renderer.layer_opacity(G_COMPACT, 0, 1.0);
        }

        if pill_opt.is_none() && cs.shows_visualizer() {
            if viz {
                let vr = capsule::visualizer_rect(w);
                let vdef = LayerDef::new(vr[0], vr[1], vr[2], vr[3], false);
                // When returning from a pill or switching capsule kind, morph-blur the visualizer IN too!
                let viz_morph = if full { morph_dir } else { None };
                let _ = self.renderer.draw_layer(G_COMPACT, 1, (0.0, 0.0), vdef, viz_morph, |dc, _r| {
                    capsule::draw_visualizer(dc, &theme, w, viz_bars);
                    Ok(())
                });
                let _ = self.renderer.layer_opacity(G_COMPACT, 1, 1.0);
            }
            self.renderer.trim_layers(G_COMPACT, 2);
        } else {
            // Smoothly morph-blur OUT any prior Layer 1 (e.g. Lock emblem/ON-OFF or Music visualizer)
            // instead of hard-vanishing it!
            if morph_dir.is_some() {
                let _ = self.renderer.morph_out_layer(G_COMPACT, 1, 0.0);
                self.renderer.trim_layers(G_COMPACT, 2);
            } else {
                self.renderer.trim_layers(G_COMPACT, 1);
            }
        }
    }

    fn show_pill(&mut self, p: pill::PillContent, duration_ms: u32) {
        let same_meter = self.pill.as_ref().is_some_and(|old| old.same_meter_kind(&p));
        let same_lock = self.pill.as_ref().is_some_and(|old| old.same_lock_label(&p));

        if let pill::PillContent::Meter { value, .. } = &p {
            self.anim.set_pill_meter(*value, !same_meter || self.cfg.effective_reduce_motion());
        }

        if same_meter {
            // Volume / Brightness value change: ZERO blur morph, just silky bar glide!
            self.pill = Some(p);
            self.compact_dirty = true;
            self.compact_morph = false;
        } else if same_lock {
            // Caps / Num / Win Lock already visible: morph-blur ONLY the emblem & ON/OFF badge!
            self.pill = Some(p);
            self.lock_dynamic_dirty = true;
            self.lock_dynamic_morph = true;
        } else {
            // Fresh pill appearing or switching to a different pill type -> full Apple blur combine!
            self.pill = Some(p);
            self.compact_dirty = true;
            self.compact_morph = true;
            self.lock_dynamic_dirty = false;
            self.lock_dynamic_morph = false;
            if !self.cfg.effective_reduce_motion() {
                self.pill_shape_morph = Some(Instant::now());
            }
        }

        self.sync_target(false);
        unsafe {
            if duration_ms > 0 {
                let _ = SetTimer(Some(self.hwnd), TIMER_PILL, duration_ms, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_PILL);
            }
        }
    }

    fn dismiss_pill(&mut self) {
        self.pill = None;
        self.pill_share_id = None;
        self.pill_notif_id = None;
        self.pill_notif_app = None;
        unsafe { let _ = KillTimer(Some(self.hwnd), TIMER_PILL); }
        self.compact_dirty = true;
        self.compact_morph = true;
        self.viz_dirty = true;
        if !self.cfg.effective_reduce_motion() {
            self.pill_shape_morph = Some(Instant::now());
        }
        self.sync_target(false);
    }

    fn switch_tab(&mut self, next: NavTab) {
        if self.tab == next {
            return;
        }
        let prev = self.tab;
        let dir = if next.order() >= prev.order() { 1.0 } else { -1.0 };
        self.hero_leaving_music = prev == NavTab::Music
            && next != NavTab::Music
            && self.cached_media.active
            && !(!self.cfg.bulk_mode && self.music_lyrics_compact)
            && !self.cfg.effective_reduce_motion();
        if MAIN_TABS.contains(&next) {
            self.last_main_tab = next;
        }
        self.tab = next;
        self.open_dirty = true;
        self.sub_dirty = true;
        self.page_morph_dir = Some(dir);
        self.sub_morph_dir = Some(dir);
        self.nav_dirty = true;
        self.viz_dirty = true;
        self.sync_sub_targets(true);
        if next == NavTab::Ai {
            self.ai_meter_start = Some(Instant::now());
            if let Some(ag) = &self.antigravity {
                ag.refresh();
            }
            if let Some(c) = &self.claude {
                c.refresh();
            }
        }
        self.sync_target(false);
        self.render_frame();
    }

    fn toggle_bulk(&mut self) {
        self.cfg.bulk_mode = !self.cfg.bulk_mode;
        Config::save_value("layout", "bulk_mode", if self.cfg.bulk_mode { "true" } else { "false" });
        // Clear any old-width ghost so a 480px ghost never flashes off-center inside 680px!
        self.renderer.clear_morphs(G_OPEN);
        self.sync_sub_targets(true);
        self.open_dirty = true;
        self.sub_dirty = true;
        self.nav_dirty = true;
        self.viz_dirty = true;
        self.page_morph_dir = Some(0.0);
        self.sub_morph_dir = None;
        self.sync_target(false);
    }

    fn apply_cli(&mut self, cmd: &str) {
        match cmd {
            "--toggle" => self.feed_fsm(FsmInput::Toggle),
            "--expand" => self.feed_fsm(FsmInput::Expand),
            "--collapse" => self.feed_fsm(FsmInput::Collapse),
            "--quit" => self.should_quit = true,
            "--hold-clipboard" => self.hold_clipboard(),
            "--tray" => { self.tab = NavTab::Tray; self.feed_fsm(FsmInput::Expand); }
            "--controls" => { self.tab = NavTab::Controls; self.feed_fsm(FsmInput::Expand); }
            "--ai" => {
                self.tab = NavTab::Ai;
                self.sync_sub_targets(true);
                self.ai_meter_start = Some(Instant::now());
                self.feed_fsm(FsmInput::Expand);
            }
            "--calendar" => { self.tab = NavTab::Calendar; self.feed_fsm(FsmInput::Expand); }
            "--custom" => { self.tab = NavTab::Connector; self.feed_fsm(FsmInput::Expand); }
            "--bulk" => self.toggle_bulk(),
            _ => {}
        }
    }

    fn on_mode_changed(&mut self) {
        let now_open = self.fsm.mode().is_open();
        self.hero_leaving_music = false;
        if now_open {
            // Ensure no stale tab morph ghost can flash when expanding!
            self.renderer.clear_morphs(G_OPEN);
            self.open_dirty = true;
            self.sub_dirty = true;
            self.nav_dirty = true;
            self.viz_dirty = true;
        } else {
            self.compact_dirty = true;
            self.viz_dirty = true;
        }
        if self.pill.is_none() && !self.cfg.effective_reduce_motion() {
            self.expand_morph = Some((Instant::now(), now_open));
        }
        if now_open && self.tab == NavTab::Ai {
            self.ai_meter_start = Some(Instant::now());
            if let Some(ag) = &self.antigravity {
                ag.refresh();
            }
            if let Some(c) = &self.claude {
                c.refresh();
            }
        }
        self.sync_target(false);
    }

    fn feed_fsm(&mut self, input: FsmInput) {
        if matches!(input, FsmInput::PointerEnter | FsmInput::HoverDwell) {
            if let Some(until) = self.suppress_hover_until {
                if Instant::now() < until {
                    return;
                }
            }
        }
        let fx = self.fsm.handle(input);
        unsafe {
            if fx.cancel_hover { let _ = KillTimer(Some(self.hwnd), TIMER_HOVER); }
            if fx.arm_hover {
                let delay = self.cfg.hover_delay_ms;
                if delay == 0 {
                    let fx2 = self.fsm.handle(FsmInput::HoverDwell);
                    if fx2.mode_changed {
                        self.on_mode_changed();
                    }
                } else {
                    let _ = SetTimer(Some(self.hwnd), TIMER_HOVER, delay, None);
                }
            }
            if fx.cancel_collapse { let _ = KillTimer(Some(self.hwnd), TIMER_COLLAPSE); }
            if fx.arm_collapse { let _ = SetTimer(Some(self.hwnd), TIMER_COLLAPSE, self.cfg.collapse_delay_ms, None); }
        }
        if fx.mode_changed {
            self.on_mode_changed();
        }
    }

    fn hold_clipboard(&mut self) {
        let incoming = dnd::read_clipboard(&dnd::tray_dir());
        self.add_tray_incoming(incoming);
    }

    fn add_tray_incoming(&mut self, incoming: Vec<Incoming>) {
        let now = now_ms();
        for item in incoming {
            let res = match item {
                Incoming::Path { path, dir } => {
                    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("File").to_string();
                    self.store.add(None, Payload::File { path, dir }, name, None, now)
                }
                Incoming::Text(s) => {
                    let label: String = s.lines().next().unwrap_or("Text").chars().take(40).collect();
                    self.store.add(None, Payload::Text(s), label, None, now)
                }
                Incoming::Png(png) => {
                    self.store.add(None, Payload::Image { png }, "Image".into(), None, now)
                }
                Incoming::Owned(path) => {
                    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("File").to_string();
                    self.store.add(None, Payload::Owned { path }, name, None, now)
                }
            };
            if let Ok((_, evicted)) = res {
                for ev in evicted {
                    self.cleanup_tray_item(ev);
                }
            }
        }
        self.arm_tray_timer();
        self.open_dirty = true;
        self.compact_dirty = true;
        self.sync_target(false);
    }

    fn cleanup_tray_item(&mut self, it: TrayItem) {
        if let Payload::Owned { path } = &it.payload {
            if let Some(dir) = path.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        self.png_files.retain(|(id, p)| {
            if *id == it.id {
                if let Some(dir) = p.parent() {
                    let _ = std::fs::remove_dir_all(dir);
                }
                false
            } else {
                true
            }
        });
    }

    fn tray_png_file(&mut self, id: u64) -> Option<PathBuf> {
        if let Some((_, p)) = self.png_files.iter().find(|(i, _)| *i == id) {
            if p.exists() {
                return Some(p.clone());
            }
        }
        let png = match self.store.get(id).map(|i| &i.payload) {
            Some(Payload::Image { png }) => png.clone(),
            _ => return None,
        };
        let p = dnd::materialize_png(&dnd::tray_dir(), &png)?;
        self.png_files.retain(|(i, _)| *i != id);
        self.png_files.push((id, p.clone()));
        Some(p)
    }

    /// Builds a Windows OLE `IDataObject` for drag-out or clipboard copy.
    /// - Single file/folder/virtual file -> real Shell file object (`CF_HDROP` + `Preferred DropEffect = COPY`).
    /// - Single image: clipboard uses bitmap/PNG data; drag-out materializes an actual `Image.png` file.
    /// - Single text -> `CF_UNICODETEXT`.
    /// - Multiple items -> multi-file Shell object (`files_object`) containing all file & materialized image paths.
    fn tray_data_object(
        &mut self,
        ids: &[u64],
        for_clipboard: bool,
    ) -> Option<windows::Win32::System::Com::IDataObject> {
        let items: Vec<(u64, Payload)> = ids
            .iter()
            .filter_map(|id| self.store.get(*id).filter(|i| !i.missing).map(|i| (i.id, i.payload.clone())))
            .collect();
        if let [(_, Payload::Text(s))] = items.as_slice() {
            return dnd::text_object(s).ok();
        }
        if let (true, [(_, Payload::Image { png })]) = (for_clipboard, items.as_slice()) {
            return dnd::image_object(png).ok();
        }
        let mut paths = Vec::new();
        for (id, payload) in &items {
            match payload {
                Payload::File { path, .. } | Payload::Owned { path } => {
                    if path.exists() {
                        paths.push(path.clone());
                    } else if let Some(it) = self.store.get_mut(*id) {
                        it.missing = true;
                    }
                }
                Payload::Image { .. } => {
                    if let Some(p) = self.tray_png_file(*id) {
                        paths.push(p);
                    }
                }
                Payload::Text(_) => {}
            }
        }
        if paths.is_empty() {
            return None;
        }
        dnd::files_object(&paths).ok()
    }

    fn copy_tray_ids(&mut self, ids: &[u64], badge_id: u64) {
        if let Some(obj) = self.tray_data_object(ids, true) {
            if dnd::set_clipboard(&obj) {
                self.tray_copied = Some(badge_id);
                unsafe {
                    let _ = SetTimer(Some(self.hwnd), TIMER_COPY_FEEDBACK, 1300, None);
                }
                self.open_dirty = true;
            }
        }
    }

    fn finish_tray_drag(&mut self, ids: Vec<u64>, _effect: windows::Win32::System::Ole::DROPEFFECT) {
        // Explorer can perform either a standard or optimized Move (returning DROPEFFECT_MOVE or
        // DROPEFFECT_NONE after moving the file). Remove any dragged item whose source path moved away.
        let mut removed_any = false;
        for id in ids {
            let moved_away = self
                .store
                .get(id)
                .and_then(|it| it.payload.path())
                .is_some_and(|p| !p.exists());
            if moved_away {
                if let Some(it) = self.store.remove(id) {
                    self.cleanup_tray_item(it);
                    removed_any = true;
                }
            }
        }
        if removed_any {
            self.arm_tray_timer();
        }
        // If the cursor ended outside the notch (dropped onto Desktop/Explorer), let it collapse cleanly.
        let mut pt = POINT::default();
        let mut rc = RECT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_ok() && GetWindowRect(self.hwnd, &mut rc).is_ok() {
                let inside = pt.x >= rc.left && pt.x < rc.right && pt.y >= rc.top && pt.y < rc.bottom;
                if !inside {
                    self.feed_fsm(FsmInput::PointerLeave);
                }
            }
        }
        self.open_dirty = true;
        self.compact_dirty = true;
        self.sync_target(false);
        self.render_frame();
    }

    fn arm_tray_timer(&self) {
        if let Some(ms) = self.store.next_deadline(now_ms()) {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_TRAY, ms.clamp(500, 60_000) as u32, None);
            }
        }
    }

    fn set_user_volume(&mut self, v: f32) {
        self.volume_val = v;
        self.volume_muted = false;
        self.self_vol_until = Some(Instant::now() + Duration::from_millis(650));
        audio::set_volume(v);
    }

    fn set_user_brightness(&mut self, v: f32) {
        self.brightness_val = v;
        self.self_bright_until = Some(Instant::now() + Duration::from_millis(900));
        self.pending_brightness = None;
        unsafe { let _ = KillTimer(Some(self.hwnd), TIMER_BRIGHT); }
        system_actions::set_brightness(self.hwnd, (v * 100.0).round() as u8);
    }

    fn handle_left_down(&mut self, px: i32, py: i32) {
        if !self.fsm.mode().is_open() || self.pill.is_some() {
            return;
        }
        let lx = (px as f32 / self.placement.scale) - crate::window::CANVAS_W * 0.5;
        let ly = py as f32 / self.placement.scale;
        let (ew, _) = expanded_size(self.cfg.bulk_mode);
        let vx = lx + ew * 0.5;
        let vy = ly;

        match self.tab {
            NavTab::Controls => {
                if let Some(cmd) = controls::hit_slider(vx, vy, self.cfg.bulk_mode) {
                    match cmd {
                        controls::CtrlCmd::SetVolume(v) => {
                            self.dragging = Some(DragKind::Volume);
                            self.set_user_volume(v);
                        }
                        controls::CtrlCmd::SetBrightness(v) => {
                            self.dragging = Some(DragKind::Brightness);
                            self.set_user_brightness(v);
                        }
                        _ => {}
                    }
                    unsafe { SetCapture(self.hwnd); }
                    self.open_dirty = true;
                    self.render_frame();
                }
            }
            NavTab::Music => {
                if let Some(ratio) = music::hit_seek(vx, vy, self.cfg.bulk_mode, self.music_lyrics_compact) {
                    self.dragging = Some(DragKind::Seek);
                    if self.cached_media.duration > 0.0 {
                        if let Some(md) = &self.media {
                            md.send(MediaCmd::Seek(ratio as f64 * self.cached_media.duration));
                        }
                    }
                    unsafe { SetCapture(self.hwnd); }
                    self.open_dirty = true;
                    self.render_frame();
                }
            }
            NavTab::Tray => {
                if let Some(target) = tray_view::hit_drag(vx, vy, self.cfg.bulk_mode, &self.store) {
                    self.dragging = Some(match target {
                        tray_view::TrayDragTarget::Item(id) => DragKind::TrayItem { id, start: (px, py) },
                        tray_view::TrayDragTarget::All => DragKind::TrayAll { start: (px, py) },
                    });
                    unsafe { SetCapture(self.hwnd); }
                    self.open_dirty = true;
                    self.render_frame();
                }
            }
            _ => {}
        }
    }

    fn handle_drag_move(&mut self, px: i32, py: i32) -> Option<PendingDragOut> {
        let kind = self.dragging?;
        let lx = (px as f32 / self.placement.scale) - crate::window::CANVAS_W * 0.5;
        let (ew, _) = expanded_size(self.cfg.bulk_mode);
        let vx = lx + ew * 0.5;
        match kind {
            DragKind::Volume => {
                let v = controls::slider_ratio_vol(vx, self.cfg.bulk_mode);
                self.set_user_volume(v);
            }
            DragKind::Brightness => {
                let v = controls::slider_ratio_bright(vx, self.cfg.bulk_mode);
                self.set_user_brightness(v);
            }
            DragKind::Seek => {
                let ratio = music::seek_ratio(vx, self.cfg.bulk_mode);
                if self.cached_media.duration > 0.0 {
                    if let Some(md) = &self.media {
                        md.send(MediaCmd::Seek(ratio as f64 * self.cached_media.duration));
                    }
                }
            }
            DragKind::TrayItem { id, start } => {
                let thresh = (5.0 * self.placement.scale).round().max(4.0) as i32;
                if (px - start.0).abs() >= thresh || (py - start.1).abs() >= thresh {
                    self.dragging = None;
                    unsafe { let _ = ReleaseCapture(); }
                    self.open_dirty = true;
                    self.render_frame();
                    let ids = vec![id];
                    if let Some(obj) = self.tray_data_object(&ids, false) {
                        return Some(PendingDragOut { hwnd: self.hwnd, obj, ids });
                    }
                }
                return None;
            }
            DragKind::TrayAll { start } => {
                let thresh = (5.0 * self.placement.scale).round().max(4.0) as i32;
                if (px - start.0).abs() >= thresh || (py - start.1).abs() >= thresh {
                    self.dragging = None;
                    unsafe { let _ = ReleaseCapture(); }
                    self.open_dirty = true;
                    self.render_frame();
                    let ids: Vec<u64> = self.store.items().iter().map(|i| i.id).collect();
                    if let Some(obj) = self.tray_data_object(&ids, false) {
                        return Some(PendingDragOut { hwnd: self.hwnd, obj, ids });
                    }
                }
                return None;
            }
        }
        self.open_dirty = true;
        self.render_frame();
        None
    }

    fn handle_left_click(&mut self, px: i32, py: i32) {
        if let Some(kind) = self.dragging.take() {
            unsafe { let _ = ReleaseCapture(); }
            match kind {
                DragKind::Volume => {
                    self.self_vol_until = Some(Instant::now() + Duration::from_millis(650));
                }
                DragKind::Brightness => {
                    self.self_bright_until = Some(Instant::now() + Duration::from_millis(900));
                }
                DragKind::TrayItem { id, .. } => {
                    self.copy_tray_ids(&[id], id);
                    self.open_dirty = true;
                    self.render_frame();
                }
                DragKind::TrayAll { .. } => {
                    let ids: Vec<u64> = self.store.items().iter().map(|i| i.id).collect();
                    if !ids.is_empty() {
                        self.copy_tray_ids(&ids, 0);
                    }
                    self.open_dirty = true;
                    self.render_frame();
                }
                DragKind::Seek => {}
            }
            return;
        }
        let lx = (px as f32 / self.placement.scale) - crate::window::CANVAS_W * 0.5;
        let ly = py as f32 / self.placement.scale;

        if let Some(p) = self.pill.clone() {
            if let Some(cmd) = pill::hit_test(lx, ly, &p) {
                match cmd {
                    pill::PillCmd::Dismiss => self.dismiss_pill(),
                    pill::PillCmd::Primary => {
                        if let Some(id) = self.pill_share_id {
                            if let Some(s) = &self.share {
                                s.respond(id, true);
                            }
                        } else if let Some(app) = self.pill_notif_app.clone() {
                            let _ = notifications::focus_app_window(&app);
                        }
                        self.dismiss_pill();
                    }
                    pill::PillCmd::Secondary => {
                        if let Some(id) = self.pill_share_id {
                            if let Some(s) = &self.share {
                                s.respond(id, false);
                            }
                        }
                        self.dismiss_pill();
                    }
                }
                self.render_frame();
                return;
            }
        }

        if !self.fsm.mode().is_open() {
            if self.cfg.googly_eyes && !self.cfg.idle_clock && matches!(self.capsule_state(), capsule::CapsuleState::Idle { .. }) {
                self.blink_until = Some(Instant::now() + Duration::from_millis(140));
                self.update_frame_timer();
            }
            self.feed_fsm(FsmInput::Click);
            self.render_frame();
            return;
        }

        let (ew, _) = expanded_size(self.cfg.bulk_mode);
        let vx = lx + ew * 0.5;
        let vy = ly;

        if let Some(next_tab) = hit_main_navbar(
            vx,
            vy,
            self.cfg.bulk_mode,
            self.active_widget.is_some() || self.v1_capsule_text.is_some(),
            self.cfg.privacy,
        ) {
            if (next_tab == NavTab::SettingsChooser && matches!(self.tab, NavTab::SettingsChooser | NavTab::Settings))
                || (next_tab == NavTab::Privacy && self.tab == NavTab::Privacy)
                || (next_tab == NavTab::Connector && self.tab == NavTab::Connector)
            {
                self.switch_tab(self.last_main_tab);
            } else {
                self.switch_tab(next_tab);
            }
            return;
        }

        match self.tab {
            NavTab::Music => {
                let pos = self.cached_media.position_now();
                if let Some(cmd) = music::hit_test(
                    vx,
                    vy,
                    self.cfg.bulk_mode,
                    self.music_lyrics_compact,
                    &self.cached_lyrics,
                    pos,
                    &self.cached_media,
                ) {
                    match cmd {
                        music::MusicCmd::Prev => if let Some(md) = &self.media { md.send(MediaCmd::Prev); },
                        music::MusicCmd::TogglePlay => if let Some(md) = &self.media { md.send(MediaCmd::Toggle); },
                        music::MusicCmd::Next => if let Some(md) = &self.media { md.send(MediaCmd::Next); },
                        music::MusicCmd::SeekRatio(f) => {
                            if self.cached_media.duration > 0.0 {
                                if let Some(md) = &self.media { md.send(MediaCmd::Seek(f as f64 * self.cached_media.duration)); }
                            }
                        }
                        music::MusicCmd::SeekMs(ms) => {
                            if let Some(md) = &self.media { md.send(MediaCmd::Seek(ms as f64 / 1000.0)); }
                        }
                        music::MusicCmd::ToggleLyrics => {
                            self.music_lyrics_compact = !self.music_lyrics_compact;
                            self.page_morph_dir = Some(0.0);
                            self.viz_dirty = true;
                            self.open_dirty = true;
                        }
                        music::MusicCmd::OpenDevices => {
                            let devs = audio::render_devices();
                            let items: Vec<(u32, String)> = devs.iter().enumerate().map(|(i, d)| (i as u32 + 1, d.name.clone())).collect();
                            let refs: Vec<(u32, &str, bool)> = items.iter().map(|(id, n)| (*id, n.as_str(), true)).collect();
                            let mut pt = POINT { x: px, y: py };
                            unsafe { let _ = ClientToScreen(self.hwnd, &mut pt); }
                            let chosen = tray::popup(self.hwnd, pt, &refs);
                            if chosen > 0 {
                                if let Some(dev) = devs.get((chosen - 1) as usize) {
                                    audio::set_default(&dev.id);
                                }
                            }
                        }
                        music::MusicCmd::NextSession => {
                            if let Some(md) = &self.media { md.send(MediaCmd::Cycle); }
                        }
                    }
                    self.open_dirty = true;
                    self.render_frame();
                }
            }
            NavTab::Calendar => {
                if let Some(cmd) = calendar::hit_test(
                    vx,
                    vy,
                    self.cfg.bulk_mode,
                    self.cal_year,
                    self.cal_month,
                    self.cal_selected,
                    &self.cached_calendar,
                ) {
                    match cmd {
                        calendar::CalCmd::PrevMonth => {
                            let d = Ymd { year: self.cal_year, month: self.cal_month, day: 1 }.add_months(-1);
                            self.cal_year = d.year; self.cal_month = d.month;
                            self.page_morph_dir = Some(-1.0);
                        }
                        calendar::CalCmd::NextMonth => {
                            let d = Ymd { year: self.cal_year, month: self.cal_month, day: 1 }.add_months(1);
                            self.cal_year = d.year; self.cal_month = d.month;
                            self.page_morph_dir = Some(1.0);
                        }
                        calendar::CalCmd::SelectDay(d) => self.cal_selected = d,
                        calendar::CalCmd::Join(url) => sys::open_uri(&url),
                        calendar::CalCmd::QuickAdd => {
                            if let Some(c) = &self.calendar {
                                c.add_local_event(self.cal_selected, Some(10 * 60), "New event");
                                self.cached_calendar = c.snapshot();
                            }
                        }
                    }
                    self.open_dirty = true;
                    self.render_frame();
                }
            }
            NavTab::Ai => {
                if let Some(cmd) = ai::hit_test(vx, vy, self.cfg.bulk_mode, self.ai_sub, self.cfg.ai_pin, &self.cached_providers) {
                    match cmd {
                        ai::AiCmd::SelectTab(i) => {
                            if i != self.ai_sub {
                                let dir = if i > self.ai_sub { 1.0 } else { -1.0 };
                                self.ai_sub = i;
                                // ONLY blur Layer 2 (body); Layer 1 (Antigravity/Claude/Codex/All sub-nav) stays razor-sharp!
                                self.sub_dirty = true;
                                self.sub_morph_dir = None;
                                self.page_morph_dir = Some(dir);
                                self.ai_meter_start = Some(Instant::now());
                                self.sync_sub_targets(false);
                                self.update_frame_timer();
                            }
                        }
                        ai::AiCmd::SetPin(p) => {
                            self.cfg.ai_pin = p;
                            Config::save_value("ai", "pin", &format!("\"{}\"", p.as_str()));
                            self.sub_dirty = true;
                            self.sub_morph_dir = None;
                            self.sync_target(false);
                        }
                    }
                    self.open_dirty = true;
                    self.compact_dirty = true;
                    self.render_frame();
                }
            }
            NavTab::Tray => {
                if let Some(cmd) = tray_view::hit_test(vx, vy, self.cfg.bulk_mode, &self.store) {
                    match cmd {
                        tray_view::TrayCmd::HoldClipboard => self.hold_clipboard(),
                        tray_view::TrayCmd::ClearAll => {
                            for it in self.store.clear() {
                                self.cleanup_tray_item(it);
                            }
                            self.sync_target(false);
                        }
                        tray_view::TrayCmd::TogglePin(id) => {
                            self.store.toggle_pin(id, now_ms());
                            self.arm_tray_timer();
                        }
                        tray_view::TrayCmd::RemoveItem(id) => {
                            if let Some(it) = self.store.remove(id) {
                                self.cleanup_tray_item(it);
                            }
                            self.arm_tray_timer();
                            self.sync_target(false);
                        }
                        tray_view::TrayCmd::CopyItem(id) => self.copy_tray_ids(&[id], id),
                    }
                    self.open_dirty = true;
                    self.compact_dirty = true;
                    self.render_frame();
                }
            }
            NavTab::Controls => {
                if let Some(cmd) = controls::hit_test(vx, vy, self.cfg.bulk_mode) {
                    match cmd {
                        controls::CtrlCmd::SetVolume(v) => self.set_user_volume(v),
                        controls::CtrlCmd::SetBrightness(v) => self.set_user_brightness(v),
                        controls::CtrlCmd::ToggleWifi => system_actions::radios_async(self.hwnd, Some(RadioKind::WiFi)),
                        controls::CtrlCmd::ToggleBluetooth => system_actions::radios_async(self.hwnd, Some(RadioKind::Bluetooth)),
                        controls::CtrlCmd::ToggleDark => {
                            self.dark_mode = !self.dark_mode;
                            system_actions::set_dark_mode(self.dark_mode);
                        }
                        controls::CtrlCmd::ToggleGlass => {
                            self.cfg.glass = !self.cfg.glass;
                            let _ = self.renderer.set_glass(self.cfg.glass);
                            Config::save_value("style", "glass", if self.cfg.glass { "true" } else { "false" });
                            self.sync_target(false);
                        }
                        controls::CtrlCmd::ToggleBulk => self.toggle_bulk(),
                        controls::CtrlCmd::ToggleEyes => {
                            self.cfg.googly_eyes = !self.cfg.googly_eyes;
                            Config::save_value("style", "googly_eyes", if self.cfg.googly_eyes { "true" } else { "false" });
                        }
                        controls::CtrlCmd::Snip => system_actions::screenshot(),
                        controls::CtrlCmd::Lock => system_actions::lock(),
                        controls::CtrlCmd::Sleep => system_actions::sleep(),
                    }
                    self.open_dirty = true;
                    self.compact_dirty = true;
                    self.render_frame();
                }
            }
            NavTab::SettingsChooser => {
                if let Some(cmd) = settings::hit_test_chooser(vx, vy, self.cfg.bulk_mode) {
                    match cmd {
                        settings::ChooserCmd::OpenIslet => self.switch_tab(NavTab::Settings),
                        settings::ChooserCmd::OpenWindows => {
                            system_actions::settings();
                            self.feed_fsm(FsmInput::Collapse);
                            self.render_frame();
                        }
                    }
                }
            }
            NavTab::Settings => {
                if let Some(cmd) = settings::hit_test(vx, vy, self.cfg.bulk_mode, self.settings_sub) {
                    self.apply_settings_cmd(cmd);
                    self.open_dirty = true;
                    self.compact_dirty = true;
                    self.render_frame();
                }
            }
            NavTab::Connector => {
                if let Some(hit) = connector::hit_test(vx, vy, self.cfg.bulk_mode, self.active_widget.as_ref()) {
                    if let Some(c) = &self.connectors {
                        c.send_action(&hit.connector_id, &hit.action_id);
                    }
                    if hit.handoff == Handoff::CollapseAndFocus {
                        self.suppress_hover_until = Some(Instant::now() + Duration::from_millis(550));
                        self.feed_fsm(FsmInput::Collapse);
                        self.render_frame();
                    }
                }
            }
            NavTab::Privacy => {}
        }
    }

    fn apply_settings_cmd(&mut self, cmd: settings::SettingsCmd) {
        match cmd {
            settings::SettingsCmd::Back => {
                self.switch_tab(NavTab::SettingsChooser);
            }
            settings::SettingsCmd::SelectTab(i) => {
                if i != self.settings_sub {
                    let dir = if i > self.settings_sub { 1.0 } else { -1.0 };
                    self.settings_sub = i;
                    // ONLY blur Layer 2 (settings grid); Layer 1 (Style/Hooks/Feel/Links sub-nav) stays sharp!
                    self.sub_dirty = true;
                    self.sub_morph_dir = None;
                    self.page_morph_dir = Some(dir);
                    self.sync_sub_targets(false);
                    self.update_frame_timer();
                }
            }
            settings::SettingsCmd::SetAccent(m) => {
                self.cfg.accent_mode = m;
                Config::save_value("style", "accent", &format!("\"{}\"", m.as_str()));
                self.sync_sub_targets(false);
                self.nav_dirty = true;
                self.sub_dirty = true;
                self.sub_morph_dir = None;
                self.viz_dirty = true;
                self.update_frame_timer();
            }
            settings::SettingsCmd::ToggleGlass => {
                self.cfg.glass = !self.cfg.glass;
                let _ = self.renderer.set_glass(self.cfg.glass);
                Config::save_value("style", "glass", if self.cfg.glass { "true" } else { "false" });
            }
            settings::SettingsCmd::ToggleAlbumTint => {
                self.cfg.album_tint = !self.cfg.album_tint;
                if !self.cfg.album_tint {
                    self.target_body = color::BODY;
                }
                Config::save_value("style", "album_tint", if self.cfg.album_tint { "true" } else { "false" });
            }
            settings::SettingsCmd::ToggleEyes => {
                self.cfg.googly_eyes = !self.cfg.googly_eyes;
                Config::save_value("style", "googly_eyes", if self.cfg.googly_eyes { "true" } else { "false" });
            }
            settings::SettingsCmd::ToggleIdleClock => {
                self.cfg.idle_clock = !self.cfg.idle_clock;
                Config::save_value("style", "idle_clock", if self.cfg.idle_clock { "true" } else { "false" });
                self.clock_str = sys::clock_strings().0;
                self.arm_clock_timer();
                if self.pill.is_none() {
                    self.compact_morph = true;
                }
            }
            settings::SettingsCmd::ToggleBulk => self.toggle_bulk(),
            settings::SettingsCmd::ToggleHookVolume => {
                self.cfg.hooks.volume = !self.cfg.hooks.volume;
                Config::save_value("hooks", "volume", if self.cfg.hooks.volume { "true" } else { "false" });
            }
            settings::SettingsCmd::ToggleHookBrightness => {
                self.cfg.hooks.brightness = !self.cfg.hooks.brightness;
                Config::save_value("hooks", "brightness", if self.cfg.hooks.brightness { "true" } else { "false" });
            }
            settings::SettingsCmd::ToggleHookKbLight => {
                self.cfg.hooks.keyboard_light = !self.cfg.hooks.keyboard_light;
                Config::save_value("hooks", "keyboard_light", if self.cfg.hooks.keyboard_light { "true" } else { "false" });
            }
            settings::SettingsCmd::ToggleHookLockKeys => {
                self.cfg.hooks.lock_keys = !self.cfg.hooks.lock_keys;
                Config::save_value("hooks", "lock_keys", if self.cfg.hooks.lock_keys { "true" } else { "false" });
            }
            settings::SettingsCmd::ToggleHookNotifications => {
                self.cfg.hooks.notifications = !self.cfg.hooks.notifications;
                self.notifications.set_enabled(self.cfg.hooks.notifications);
                Config::save_value("hooks", "notifications", if self.cfg.hooks.notifications { "true" } else { "false" });
            }
            settings::SettingsCmd::ToggleHideOsd => {
                self.cfg.hooks.hide_system_osd = !self.cfg.hooks.hide_system_osd;
                self.osd = if self.cfg.hooks.hide_system_osd { OsdSuppressor::start() } else { None };
                Config::save_value("hooks", "hide_system_osd", if self.cfg.hooks.hide_system_osd { "true" } else { "false" });
            }
            settings::SettingsCmd::ToggleHoverOpen => {
                let next = self.cfg.expand_trigger != Trigger::Hover;
                self.cfg.expand_trigger = if next { Trigger::Hover } else { Trigger::Click };
                self.fsm.set_hover_expands(next);
                Config::save_value("feel", "hover_expands", if next { "true" } else { "false" });
            }
            settings::SettingsCmd::ToggleAutoHide => {
                self.cfg.auto_hide = !self.cfg.auto_hide;
                Config::save_value("feel", "auto_hide", if self.cfg.auto_hide { "true" } else { "false" });
            }
            settings::SettingsCmd::ToggleHideFullscreen => {
                self.cfg.hide_fullscreen = !self.cfg.hide_fullscreen;
                Config::save_value("feel", "hide_fullscreen", if self.cfg.hide_fullscreen { "true" } else { "false" });
            }
            settings::SettingsCmd::ToggleReduceMotion => {
                let next_on = !self.cfg.effective_reduce_motion();
                self.cfg.reduce_motion = if next_on { ReduceMotion::On } else { ReduceMotion::Off };
                Config::save_value("feel", "reduce_motion", if next_on { "true" } else { "false" });
                self.sync_target(next_on);
            }
            settings::SettingsCmd::ToggleLyrics => {
                self.cfg.lyrics_enabled = !self.cfg.lyrics_enabled;
                self.lyrics = self.cfg.lyrics_enabled.then(|| Lyrics::start(self.hwnd));
                Config::save_value("lyrics", "enabled", if self.cfg.lyrics_enabled { "true" } else { "false" });
            }
            settings::SettingsCmd::ReloadCalendar => {
                if let Some(c) = &self.calendar {
                    c.reload(self.cfg.calendar_feeds.clone());
                }
            }
            settings::SettingsCmd::OpenConfig => {
                if let Some(dir) = Config::dir() {
                    let _ = std::fs::create_dir_all(&dir);
                    let path = dir.join("config.toml");
                    sys::open_uri(&path.to_string_lossy());
                }
            }
        }
    }

    fn on_media_update(&mut self) {
        self.cached_media = self.media.as_ref().map(Media::snapshot).unwrap_or_default();
        let m = &self.cached_media;
        let key = lyrics::track_key(&m.title, &m.artist);
        let track_changed = key != self.last_track_key;
        if track_changed {
            let had_track = !self.last_track_key.is_empty();
            self.last_track_key = key.clone();
            if m.active && had_track && !self.cfg.effective_reduce_motion() {
                self.track_spin_start = Some(Instant::now());
                if self.pill.is_none() {
                    self.compact_morph = true;
                }
                if self.fsm.mode().is_open() && self.tab == NavTab::Music {
                    self.page_morph_dir = Some(0.0);
                }
            }
            if let Some(l) = &self.lyrics {
                l.request(&m.title, &m.artist, m.duration);
            }
            if self.cfg.album_tint && m.active {
                if let Some(art) = &m.art {
                    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
                    for chunk in art.px.chunks_exact(16) {
                        b += chunk[0] as u64;
                        g += chunk[1] as u64;
                        r += chunk[2] as u64;
                        n += 1;
                    }
                    if n > 0 {
                        let col = D2D1_COLOR_F {
                            r: r as f32 / (n as f32 * 255.0),
                            g: g as f32 / (n as f32 * 255.0),
                            b: b as f32 / (n as f32 * 255.0),
                            a: 1.0,
                        };
                        self.target_body = tint::body(col);
                    }
                }
            } else {
                self.target_body = color::BODY;
            }
        }
        // After MEDIA_IDLE_MS with all media paused/stopped, smoothly return the resting notch to Idle!
        if m.active && m.playing {
            if self.media_idle_armed {
                unsafe { let _ = KillTimer(Some(self.hwnd), TIMER_MEDIA_IDLE); }
                self.media_idle_armed = false;
            }
            if self.media_idle_hidden {
                self.media_idle_hidden = false;
                if self.pill.is_none() {
                    self.compact_morph = true;
                }
            }
            if self.audio_meter.is_none() {
                self.audio_meter = audio::meter();
            }
        } else if m.active {
            if track_changed && self.media_idle_hidden {
                self.media_idle_hidden = false;
            }
            if !self.media_idle_hidden && !self.media_idle_armed {
                self.media_idle_armed = true;
                unsafe { let _ = SetTimer(Some(self.hwnd), TIMER_MEDIA_IDLE, MEDIA_IDLE_MS, None); }
            }
        } else {
            if self.media_idle_armed {
                unsafe { let _ = KillTimer(Some(self.hwnd), TIMER_MEDIA_IDLE); }
                self.media_idle_armed = false;
            }
            self.media_idle_hidden = false;
        }
        self.open_dirty = true;
        self.compact_dirty = true;
        self.viz_dirty = true;
        self.sync_target(false);
        self.render_frame();
    }

    fn on_connector_events(&mut self) {
        let events = match &self.connectors {
            Some(c) => c.take_events(),
            None => return,
        };
        let mut quotas_changed = false;
        for ev in events {
            match ev {
                ConnEvent::Hello { client_id, .. } => {
                    if let Some(c) = &self.connectors {
                        c.send_welcome(client_id);
                    }
                }
                ConnEvent::Widget { client_id, spec } => {
                    if let Some(c) = &self.connectors {
                        c.set_owner(&spec.id, client_id);
                    }
                    if spec.template == "quota" {
                        let q = ProviderQuota {
                            id: spec.id.clone(),
                            name: spec.title.clone(),
                            session_left_pct: spec.progress.map(|p| (p * 100.0).clamp(0.0, 100.0)),
                            weekly_left_pct: None,
                            session_tokens: 0,
                            weekly_tokens: 0,
                            session_reset: spec.subtitle.clone(),
                            weekly_reset: "—".into(),
                            status: "Connector".into(),
                            source: "connector".into(),
                        };
                        if let Some(s) = self.connector_quotas.iter_mut().find(|p| p.id == q.id) {
                            *s = q;
                        } else {
                            self.connector_quotas.push(q);
                        }
                        quotas_changed = true;
                    } else {
                        let same = self.active_widget.as_ref().is_some_and(|w| w.id == spec.id);
                        self.widget_expires = spec.ttl_ms.map(|ms| Instant::now() + Duration::from_millis(ms));
                        self.active_widget = Some(spec);
                        self.active_widget_client = Some(client_id);
                        self.active_widget_from_capsule = false;
                        if !same && self.pill.is_none() {
                            self.compact_morph = true;
                        }
                    }
                    self.open_dirty = true;
                    self.nav_dirty = true;
                    self.compact_dirty = true;
                    self.sync_target(false);
                }
                ConnEvent::Notification { id, app, title, body, .. } => {
                    if self.cfg.hooks.notifications {
                        self.notifications.push_async(id, app, title, body, Some("connector".into()));
                    }
                }
                ConnEvent::Command { client_id, cmd } => match cmd {
                    connectors::scene::Command::Scene { scene, open } => {
                        if let Some(c) = &self.connectors {
                            c.set_owner(&scene.id, client_id);
                        }
                        let spec = connectors::widget_from_v1_scene(
                            &scene,
                            self.v1_capsule_text.as_deref(),
                            self.v1_capsule_ring,
                        );
                        let same = self.active_widget.as_ref().is_some_and(|w| w.id == spec.id);
                        self.active_widget = Some(spec);
                        self.active_widget_client = Some(client_id);
                        self.active_widget_from_capsule = false;
                        if !same && self.pill.is_none() {
                            self.compact_morph = true;
                        }
                        self.open_dirty = true;
                        self.nav_dirty = true;
                        self.compact_dirty = true;
                        self.sync_target(false);
                        self.apply_open_cmd(open);
                    }
                    connectors::scene::Command::Capsule { id, capsule } => {
                        if let Some(c) = &self.connectors {
                            c.set_owner(&id, client_id);
                        }
                        if let Some(spec) = capsule {
                            let (txt, ring) = connectors::capsule_summary(&spec);
                            let same = self.v1_capsule_id.as_deref() == Some(id.as_str())
                                || self.active_widget.as_ref().is_some_and(|w| w.id == id);
                            self.v1_capsule_id = Some(id.clone());
                            self.v1_capsule_text = txt.clone();
                            self.v1_capsule_ring = ring;
                            self.v1_capsule_client = Some(client_id);

                            if let Some(w) = &mut self.active_widget {
                                if w.id == id || self.active_widget_from_capsule {
                                    if let Some(t) = txt {
                                        w.value = t;
                                    }
                                    if ring.is_some() {
                                        w.progress = ring;
                                    }
                                }
                            } else if let Some(t) = txt {
                                self.active_widget = Some(WidgetSpec {
                                    id,
                                    template: "timer".into(),
                                    title: "Timer".into(),
                                    subtitle: "External app".into(),
                                    value: t,
                                    progress: ring,
                                    actions: Vec::new(),
                                    ttl_ms: None,
                                });
                                self.active_widget_client = Some(client_id);
                                self.active_widget_from_capsule = true;
                            }
                            if !same && self.pill.is_none() {
                                self.compact_morph = true;
                            }
                        } else {
                            if self.v1_capsule_id.as_deref() == Some(id.as_str()) {
                                self.v1_capsule_id = None;
                                self.v1_capsule_text = None;
                                self.v1_capsule_ring = None;
                                self.v1_capsule_client = None;
                            }
                            if self.active_widget.as_ref().is_some_and(|w| w.id == id) && self.active_widget_from_capsule {
                                self.active_widget = None;
                                self.active_widget_client = None;
                                self.active_widget_from_capsule = false;
                            }
                            if self.pill.is_none() {
                                self.compact_morph = true;
                            }
                        }
                        self.open_dirty = true;
                        self.nav_dirty = true;
                        self.compact_dirty = true;
                        self.sync_target(false);
                    }
                    connectors::scene::Command::Alert { alert: Some(al), .. } => {
                        let label = if let Some((val, _)) = &al.value {
                            format!("{} {val}", al.title)
                        } else if !al.detail.is_empty() {
                            format!("{} · {}", al.title, al.detail)
                        } else {
                            al.title
                        };
                        self.show_pill(
                            pill::PillContent::Status { icon: al.icon, label },
                            al.dismiss_ms.unwrap_or(2800),
                        );
                    }
                    connectors::scene::Command::Alert { alert: None, .. } => {
                        self.dismiss_pill();
                    }
                    connectors::scene::Command::Remove { id } => {
                        if self.active_widget.as_ref().is_some_and(|w| w.id == id) {
                            self.active_widget = None;
                            self.active_widget_client = None;
                            self.active_widget_from_capsule = false;
                            self.widget_expires = None;
                        }
                        if self.v1_capsule_id.as_deref() == Some(id.as_str()) {
                            self.v1_capsule_id = None;
                            self.v1_capsule_text = None;
                            self.v1_capsule_ring = None;
                            self.v1_capsule_client = None;
                        }
                        if self.tab == NavTab::Connector && self.active_widget.is_none() {
                            self.tab = self.last_main_tab;
                        }
                        if self.pill.is_none() {
                            self.compact_morph = true;
                        }
                        self.open_dirty = true;
                        self.nav_dirty = true;
                        self.compact_dirty = true;
                        self.sync_target(false);
                    }
                    connectors::scene::Command::Control { action } => {
                        self.apply_open_cmd(Some(action));
                    }
                    connectors::scene::Command::Ping => {}
                },
                ConnEvent::Disconnected { client_id } => {
                    let mut changed = false;
                    if self.active_widget_client == Some(client_id) {
                        self.active_widget = None;
                        self.active_widget_client = None;
                        self.active_widget_from_capsule = false;
                        self.widget_expires = None;
                        changed = true;
                    }
                    if self.v1_capsule_client == Some(client_id) {
                        self.v1_capsule_id = None;
                        self.v1_capsule_text = None;
                        self.v1_capsule_ring = None;
                        self.v1_capsule_client = None;
                        changed = true;
                    }
                    if changed {
                        if self.tab == NavTab::Connector && self.active_widget.is_none() {
                            self.tab = self.last_main_tab;
                        }
                        if self.pill.is_none() {
                            self.compact_morph = true;
                        }
                        self.open_dirty = true;
                        self.nav_dirty = true;
                        self.compact_dirty = true;
                        self.sync_target(false);
                    }
                }
            }
        }
        if quotas_changed {
            self.rebuild_providers();
        }
        self.render_frame();
    }

    fn apply_open_cmd(&mut self, open: Option<connectors::scene::OpenCmd>) {
        match open {
            Some(connectors::scene::OpenCmd::Expand | connectors::scene::OpenCmd::Pin) => {
                self.feed_fsm(FsmInput::Expand);
            }
            Some(connectors::scene::OpenCmd::Collapse) => {
                self.feed_fsm(FsmInput::Collapse);
            }
            Some(connectors::scene::OpenCmd::Toggle) => {
                self.feed_fsm(FsmInput::Toggle);
            }
            Some(connectors::scene::OpenCmd::Custom) => {
                self.tab = NavTab::Connector;
                self.feed_fsm(FsmInput::Expand);
            }
            None => {}
        }
    }

    fn reload_config(&mut self) {
        let Ok(new_cfg) = Config::load() else { return };
        let glass_changed = new_cfg.glass != self.cfg.glass;
        let osd_changed = new_cfg.hooks.hide_system_osd != self.cfg.hooks.hide_system_osd;
        let auto_changed = new_cfg.autostart != self.cfg.autostart;
        let cal_changed = new_cfg.calendar_feeds != self.cfg.calendar_feeds;
        let album_tint_off = !new_cfg.album_tint && self.cfg.album_tint;

        self.cfg = new_cfg;
        self.fsm.set_hover_expands(self.cfg.expand_trigger == Trigger::Hover);
        self.notifications.set_enabled(self.cfg.hooks.notifications);
        self.clock_str = sys::clock_strings().0;
        self.arm_clock_timer();
        if glass_changed {
            let _ = self.renderer.set_glass(self.cfg.glass);
        }
        if osd_changed {
            self.osd = if self.cfg.hooks.hide_system_osd { OsdSuppressor::start() } else { None };
        }
        if auto_changed {
            sys::set_autostart(self.cfg.autostart);
        }
        if cal_changed {
            self.calendar = Some(Calendar::start(self.hwnd, self.cfg.calendar_feeds.clone()));
            self.cached_calendar = self.calendar.as_ref().map(Calendar::snapshot).unwrap_or_default();
        }
        if album_tint_off {
            self.target_body = color::BODY;
        }
        self.local_quotas = load_local_quotas();
        self.rebuild_providers();
        self.sync_sub_targets(true);
        self.open_dirty = true;
        self.sub_dirty = true;
        self.nav_dirty = true;
        self.compact_dirty = true;
        self.viz_dirty = true;
        self.sync_target(false);
        self.render_frame();
    }

    fn on_share_events(&mut self) {
        let Some(share) = &self.share else { return };
        for ev in share.take_events() {
            match ev {
                ShareEvent::Offer(o) => {
                    self.pill_share_id = Some(o.id);
                    let detail = if !o.files.is_empty() {
                        format!("{} file(s) from {}", o.files.len(), o.from)
                    } else {
                        format!("Text from {}", o.from)
                    };
                    self.show_pill(
                        pill::PillContent::Share {
                            title: "Quick Share".into(),
                            detail,
                            pin: Some(o.pin),
                            progress: None,
                            primary_label: Some("Accept".into()),
                            secondary_label: Some("Decline".into()),
                        },
                        0,
                    );
                }
                ShareEvent::Started { .. } => {}
                ShareEvent::Progress { done, total, .. } => {
                    let frac = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                    self.pill = Some(pill::PillContent::Share {
                        title: "Receiving".into(),
                        detail: format!("{}%", (frac * 100.0).round() as i32),
                        pin: None,
                        progress: Some(frac),
                        primary_label: None,
                        secondary_label: Some("Cancel".into()),
                    });
                    self.compact_dirty = true;
                    self.compact_morph = false;
                }
                ShareEvent::Finished { files, .. } => {
                    self.show_pill(
                        pill::PillContent::Status {
                            icon: Icon::Check,
                            label: format!("Saved {} file(s)", files.len()),
                        },
                        3000,
                    );
                }
                ShareEvent::Failed { reason, .. } => {
                    self.show_pill(pill::PillContent::Status { icon: Icon::Close, label: reason }, 3000);
                }
            }
        }
        self.render_frame();
    }

    fn on_syswatch(&mut self, wp: usize, lp: isize) {
        match wp {
            system_watch::VOLUME => {
                let (lvl, muted) = system_watch::unpack_volume(lp);
                let dragging_vol = self.dragging == Some(DragKind::Volume);
                let self_echo = self.self_vol_until.is_some_and(|t| Instant::now() < t);
                let controls_open = self.fsm.mode().is_open() && self.tab == NavTab::Controls;
                if !dragging_vol {
                    self.volume_val = lvl;
                    self.volume_muted = muted;
                    if controls_open {
                        self.open_dirty = true;
                    }
                }
                if self.cfg.hooks.volume && !dragging_vol && !self_echo && !controls_open {
                    self.show_pill(
                        pill::PillContent::Meter {
                            icon: if muted { Icon::Muted } else { Icon::Speaker },
                            value: if muted { 0.0 } else { lvl },
                            percent: (lvl * 100.0).round() as u8,
                        },
                        1600,
                    );
                }
            }
            system_watch::OUTPUT => {
                // Rebind Core Audio meter to the newly selected default output device!
                if self.audio_meter.is_some() {
                    self.audio_meter = audio::meter();
                }
                if let Some(aw) = &mut self.audio_watch {
                    aw.rebind();
                    if self.cfg.hooks.output_device {
                        let name = aw.output_name().unwrap_or_else(|| "Output".into());
                        self.show_pill(pill::PillContent::Status { icon: Icon::Speaker, label: name }, 2200);
                    }
                }
            }
            system_watch::NETWORK => {
                let online = lp != 0;
                if self.cfg.hooks.network {
                    if online {
                        unsafe { let _ = KillTimer(Some(self.hwnd), TIMER_NET); }
                        self.pending_net = None;
                        self.show_pill(pill::PillContent::Status { icon: Icon::Wifi, label: "Online".into() }, 2000);
                    } else {
                        self.pending_net = Some(false);
                        unsafe { let _ = SetTimer(Some(self.hwnd), TIMER_NET, 3000, None); }
                    }
                }
            }
            _ => {}
        }
        self.render_frame();
    }

    fn on_tray_menu(&mut self) {
        let mut pt = POINT::default();
        unsafe { let _ = GetCursorPos(&mut pt); }
        match tray::show_menu(
            self.hwnd,
            pt,
            self.paused,
            self.cfg.bulk_mode,
            self.cfg.glass,
            self.cfg.auto_hide,
            self.cfg.hide_fullscreen,
        ) {
            tray::CMD_SETTINGS => {
                self.tab = NavTab::Settings;
                self.sync_sub_targets(true);
                self.feed_fsm(FsmInput::Expand);
            }
            tray::CMD_BULK_MODE => { self.apply_settings_cmd(settings::SettingsCmd::ToggleBulk); }
            tray::CMD_GLASS => { self.apply_settings_cmd(settings::SettingsCmd::ToggleGlass); }
            tray::CMD_AUTO_HIDE => { self.apply_settings_cmd(settings::SettingsCmd::ToggleAutoHide); }
            tray::CMD_HIDE_FULLSCREEN => { self.apply_settings_cmd(settings::SettingsCmd::ToggleHideFullscreen); }
            tray::CMD_PAUSE => {
                self.paused = !self.paused;
                unsafe { let _ = ShowWindow(self.hwnd, if self.paused { SW_HIDE } else { SW_SHOWNOACTIVATE }); }
                self.update_frame_timer();
            }
            tray::CMD_QUIT => {
                self.should_quit = true;
                unsafe { PostQuitMessage(0); }
            }
            _ => {}
        }
        self.render_frame();
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_INPUT {
        APP.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(a) = guard.as_mut() {
                    if a.cfg.hooks.lock_keys {
                        if let Some(ev) = system_watch::lock_key_in(lp) {
                            let label = match ev.key {
                                LockKey::Caps => "Caps Lock",
                                LockKey::Num => "Num Lock",
                                LockKey::Win => "Win Lock",
                            };
                            a.show_pill(pill::PillContent::Lock { label: label.into(), on: ev.on }, 1400);
                            a.render_frame();
                        }
                    }
                }
            }
        });
        return DefWindowProcW(hwnd, msg, wp, lp);
    }

    let mut pending_drag: Option<PendingDragOut> = None;
    let handled = APP.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else { return None };
        let a = guard.as_mut()?;
        match msg {
            WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_DESTROY => {
                dnd::clean_tray_dir();
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                PostQuitMessage(0);
                Some(LRESULT(0))
            }
            WM_CAPTURECHANGED | WM_CANCELMODE => {
                if a.dragging.take().is_some() {
                    a.open_dirty = true;
                    a.render_frame();
                }
                Some(LRESULT(0))
            }
            WM_HOTKEY if wp.0 as i32 == HOTKEY_ID => {
                a.feed_fsm(FsmInput::Toggle);
                a.render_frame();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let px = lp.0 as i16 as i32;
                let py = (lp.0 >> 16) as i16 as i32;
                a.handle_left_down(px, py);
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
                let px = lp.0 as i16 as i32;
                let py = (lp.0 >> 16) as i16 as i32;
                if a.dragging.is_some() {
                    pending_drag = a.handle_drag_move(px, py);
                    return Some(LRESULT(0));
                }
                let x = px as f32 / a.placement.scale;
                let y = py as f32 / a.placement.scale;
                let eye_x = ((x - crate::window::CANVAS_W * 0.5) / 140.0).clamp(-1.0, 1.0) * 2.4;
                let eye_y = ((y - 17.0) / 80.0).clamp(-1.0, 1.0) * 1.8;
                let eye_moved = (eye_x - a.eye_offset.0).abs() > 0.14 || (eye_y - a.eye_offset.1).abs() > 0.14;
                a.eye_offset = (eye_x, eye_y);
                a.feed_fsm(FsmInput::PointerEnter);
                if eye_moved && a.cfg.googly_eyes && !a.cfg.idle_clock && !a.fsm.mode().is_open() && matches!(a.capsule_state(), capsule::CapsuleState::Idle { .. }) {
                    a.compact_dirty = true;
                    a.render_frame();
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE_MSG => {
                a.feed_fsm(FsmInput::PointerLeave);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let px = lp.0 as i16 as i32;
                let py = (lp.0 >> 16) as i16 as i32;
                a.handle_left_click(px, py);
                Some(LRESULT(0))
            }
            WM_RBUTTONUP => {
                if a.fsm.mode().is_open() {
                    let dir = if sys::key_down(VK_SHIFT.0 as i32) { -1 } else { 1 };
                    a.switch_tab(a.tab.cycle(dir));
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) as i16) as i32;
                if a.fsm.mode().is_open() && delta != 0 {
                    let dir = if delta < 0 { 1 } else { -1 };
                    a.switch_tab(a.tab.cycle(dir));
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                if a.fsm.mode().is_open() {
                    if wp.0 == VK_LEFT.0 as usize {
                        a.switch_tab(a.tab.cycle(-1));
                    } else if wp.0 == VK_RIGHT.0 as usize {
                        a.switch_tab(a.tab.cycle(1));
                    }
                }
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wp.0 {
                    TIMER_HOVER => { let _ = KillTimer(Some(hwnd), TIMER_HOVER); a.feed_fsm(FsmInput::HoverDwell); a.render_frame(); }
                    TIMER_COLLAPSE => { let _ = KillTimer(Some(hwnd), TIMER_COLLAPSE); a.feed_fsm(FsmInput::CollapseTimeout); a.render_frame(); }
                    TIMER_PILL => { a.dismiss_pill(); a.render_frame(); }
                    TIMER_TRAY => {
                        let _ = KillTimer(Some(hwnd), TIMER_TRAY);
                        for it in a.store.expire(now_ms()) {
                            a.cleanup_tray_item(it);
                        }
                        a.arm_tray_timer();
                        a.open_dirty = true;
                        a.compact_dirty = true;
                        a.sync_target(false);
                        a.render_frame();
                    }
                    TIMER_COPY_FEEDBACK => {
                        let _ = KillTimer(Some(hwnd), TIMER_COPY_FEEDBACK);
                        if a.tray_copied.take().is_some() {
                            a.open_dirty = true;
                            a.render_frame();
                        }
                    }
                    TIMER_BRIGHT => {
                        let _ = KillTimer(Some(hwnd), TIMER_BRIGHT);
                        if let Some(v) = a.pending_brightness.take() {
                            let dragging_bright = a.dragging == Some(DragKind::Brightness);
                            let self_echo = a.self_bright_until.is_some_and(|t| Instant::now() < t);
                            let controls_open = a.fsm.mode().is_open() && a.tab == NavTab::Controls;
                            if !dragging_bright {
                                a.brightness_val = v as f32 / 100.0;
                                if controls_open {
                                    a.open_dirty = true;
                                    a.render_frame();
                                }
                            }
                            if a.cfg.hooks.brightness
                                && !dragging_bright
                                && !self_echo
                                && !controls_open
                                && a.bright_dim_until.is_none_or(|t| Instant::now() >= t)
                            {
                                a.show_pill(pill::PillContent::Meter { icon: Icon::Brightness, value: a.brightness_val, percent: v }, 1600);
                                a.render_frame();
                            }
                        }
                    }
                    TIMER_NET => {
                        let _ = KillTimer(Some(hwnd), TIMER_NET);
                        if a.pending_net.take() == Some(false) {
                            a.show_pill(pill::PillContent::Status { icon: Icon::Wifi, label: "Offline".into() }, 2500);
                            a.render_frame();
                        }
                    }
                    TIMER_TRIM => {
                        let _ = KillTimer(Some(hwnd), TIMER_TRIM);
                        sys::trim_working_set();
                    }
                    TIMER_CLOCK => {
                        let next = sys::clock_strings().0;
                        if next != a.clock_str {
                            a.clock_str = next;
                            if !a.fsm.mode().is_open() && a.pill.is_none() && a.cfg.idle_clock {
                                a.compact_dirty = true;
                                a.render_frame();
                            }
                        }
                        a.arm_clock_timer();
                    }
                    TIMER_MEDIA_IDLE => {
                        let _ = KillTimer(Some(hwnd), TIMER_MEDIA_IDLE);
                        a.media_idle_armed = false;
                        if a.cached_media.active && !a.cached_media.playing && !a.media_idle_hidden {
                            a.media_idle_hidden = true;
                            a.target_body = color::BODY;
                            if a.pill.is_none() {
                                a.compact_morph = true;
                            }
                            a.compact_dirty = true;
                            a.viz_dirty = true;
                            a.sync_target(false);
                            a.render_frame();
                        }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_POWERBROADCAST => {
                if wp.0 as u32 == PBT_POWERSETTINGCHANGE {
                    if let Some(note) = system_watch::display_note(lp) {
                        match note {
                            DisplayNote::State => {
                                a.bright_dim_until = Some(Instant::now() + Duration::from_secs(2));
                            }
                            DisplayNote::Brightness(v) => {
                                if !a.bright_baseline_seen {
                                    a.bright_baseline_seen = true;
                                } else {
                                    a.pending_brightness = Some(v);
                                    let _ = SetTimer(Some(hwnd), TIMER_BRIGHT, 60, None);
                                }
                            }
                        }
                    }
                } else if a.cfg.battery {
                    if let Some(p) = battery::read() {
                        for ev in a.battery_watch.update(p) {
                            let label = match ev {
                                battery::Event::PluggedIn => "Charging".to_string(),
                                battery::Event::Unplugged => "On battery".to_string(),
                                battery::Event::Low(pct) => format!("Battery {pct}%"),
                                battery::Event::Full => "Battery full".to_string(),
                                battery::Event::Recovered => "Charging".to_string(),
                            };
                            a.show_pill(pill::PillContent::Status { icon: Icon::Battery, label }, 2600);
                            a.render_frame();
                        }
                    }
                }
                Some(LRESULT(1))
            }
            WM_COPYDATA => {
                let cds = &*(lp.0 as *const COPYDATASTRUCT);
                if cds.dwData == COPYDATA_CLI && !cds.lpData.is_null() {
                    let slice = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    if let Ok(s) = std::str::from_utf8(slice) {
                        a.apply_cli(s);
                        a.render_frame();
                    }
                }
                Some(LRESULT(1))
            }
            m if m == tray::WM_TRAY => {
                let ev = (lp.0 & 0xFFFF) as u32;
                if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                    a.on_tray_menu();
                } else if ev == WM_LBUTTONUP {
                    a.feed_fsm(FsmInput::Toggle);
                    a.render_frame();
                }
                Some(LRESULT(0))
            }
            m if m == media::WM_APP_MEDIA => { a.on_media_update(); Some(LRESULT(0)) }
            m if m == lyrics::WM_APP_LYRICS => {
                a.cached_lyrics = a.lyrics.as_ref().map(Lyrics::snapshot).unwrap_or_default();
                a.open_dirty = true;
                a.render_frame();
                Some(LRESULT(0))
            }
            m if m == crate::features::calendar::WM_APP_CALENDAR => {
                a.cached_calendar = a.calendar.as_ref().map(Calendar::snapshot).unwrap_or_default();
                a.open_dirty = true;
                a.compact_dirty = true;
                a.render_frame();
                Some(LRESULT(0))
            }
            m if m == claude_usage::WM_APP_CLAUDE || m == ai_limits::WM_APP_AG => {
                a.rebuild_providers();
                a.open_dirty = true;
                a.compact_dirty = true;
                a.render_frame();
                Some(LRESULT(0))
            }
            m if m == notifications::WM_APP_NOTIF => {
                for n in a.notifications.take_all() {
                    if a.cfg.hooks.notifications {
                        a.pill_notif_id = Some(n.id.clone());
                        a.pill_notif_app = Some(n.app.clone());
                        a.show_pill(
                            pill::PillContent::Notification {
                                id: n.id,
                                app: n.app,
                                title: n.title,
                                body: n.body,
                                icon: n.icon,
                            },
                            5500,
                        );
                        a.render_frame();
                    }
                }
                Some(LRESULT(0))
            }
            m if m == connectors::WM_APP_CONNECTOR => { a.on_connector_events(); Some(LRESULT(0)) }
            m if m == share::WM_APP_SHARE => { a.on_share_events(); Some(LRESULT(0)) }
            m if m == system_watch::WM_APP_SYSWATCH => { a.on_syswatch(wp.0, lp.0); Some(LRESULT(0)) }
            m if m == system_actions::WM_APP_RADIOS => {
                if let Some(r) = system_actions::take_radios() {
                    a.radios = r;
                    a.open_dirty = true;
                    a.render_frame();
                }
                Some(LRESULT(0))
            }
            m if m == dnd::WM_APP_DRAG => {
                match wp.0 {
                    dnd::DRAG_ENTER => { a.drag_over = true; a.tab = NavTab::Tray; a.feed_fsm(FsmInput::DragEnter); }
                    dnd::DRAG_LEAVE => { a.drag_over = false; a.feed_fsm(FsmInput::DragLeave); }
                    dnd::DRAG_DROP => {
                        a.drag_over = false;
                        a.add_tray_incoming(dnd::take_dropped());
                        a.feed_fsm(FsmInput::Drop);
                    }
                    _ => {}
                }
                a.open_dirty = true;
                a.compact_dirty = true;
                a.render_frame();
                Some(LRESULT(0))
            }
            m if m == game_mode::WM_APP_FOREGROUND || m == game_mode::WM_APP_APPBAR => {
                window::raise(hwnd);
                let fs = a.cfg.hide_fullscreen && fullscreen_on(hwnd);
                if fs != a.fullscreen {
                    a.fullscreen = fs;
                    let _ = ShowWindow(hwnd, if fs { SW_HIDE } else { SW_SHOWNOACTIVATE });
                    a.update_frame_timer();
                }
                Some(LRESULT(0))
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                let p = window::compute_placement(&a.cfg);
                a.placement = p;
                a.region_settled = false;
                window::apply_placement(hwnd, &p);
                let _ = a.renderer.resize((p.w, p.h), p.scale);
                a.settle_region();
                a.redraw_all();
                Some(LRESULT(0))
            }
            _ => None,
        }
    });

    // Run modal OLE SHDoDragDrop OUTSIDE the APP RefCell borrow so wndproc remains live during the drag!
    if let Some(drag) = pending_drag {
        let effect = dnd::drag_out(drag.hwnd, &drag.obj);
        APP.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(a) = guard.as_mut() {
                    a.finish_tray_drag(drag.ids, effect);
                }
            }
        });
    }

    handled.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
}
