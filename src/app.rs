//! The app: owns the window, renderer, state machine, animation and features,
//! routes input to views, and runs the message loop.
//!
//! Idle means blocked in `MsgWaitForMultipleObjectsEx` with no timers armed.
//! Timers exist only while something needs them:
//! - frame timer (high-resolution waitable timer): only while morphing,
//! - view tick (seek position, tray countdown rings): only while that view is open,
//! - meter (30 Hz audio bars): only while the player is open and playing,
//! - clock: only while the home view is open,
//! - tray expiry: one-shot to the next item's deadline, only while items exist.

use crate::core::activity::{pick, AlertQueue, Input, Machine, Mode, Priority};
use crate::core::config::{Config, ReduceMotion, Trigger};
use crate::features::system_actions::{self as sysact, WM_APP_RADIOS};
use crate::features::claude_usage::{self, ClaudeUsage, WM_APP_CLAUDE};
use crate::features::connectors::{self as feat_connectors, scene::CapsuleSpec, Connectors, WM_APP_CONNECTOR};
use crate::features::{audio, battery, game_mode, osd, privacy};
use crate::features::system_watch::{self as syswatch, AudioWatch, BrightnessWatch, KeyWatch, NetWatch, WM_APP_SYSWATCH};
use crate::features::dnd::{self, Incoming, DRAG_DROP, DRAG_ENTER, WM_APP_DRAG};
use crate::features::media::{self, Media, WM_APP_MEDIA};
use crate::features::share::{Share, WM_APP_SHARE};
use crate::features::tempstore::{Item, Payload, Refused};
use crate::render::anim::{smoothstep, NotchAnim, Spring};
use crate::render::text::{self as txt, Style, Text};
use crate::render::icons::Icon;
use crate::render::{color, shape, tint, Group, LayerDef, Renderer, G_COMPACT, G_OPEN};
use crate::sys;
use crate::tray::{self, Tray as TrayIcon};
use crate::ui::views::home::Home;
use crate::ui::views::alert::{Alert, AlertAction, AlertKey, AlertView, Lead, Mood};
use crate::ui::views::capsule::{Capsule, Glyph};
use crate::ui::views::canvas::CanvasView;
use crate::ui::views::claude::{meter_color, ClaudeView};
use crate::ui::views::controls::{Button, ControlCmd, Controls, SettingKey};
use crate::ui::views::player::{Player, ART, ART_RADIUS, ART_SIZE, BARS};
use crate::ui::views::privacy::PrivacyView;
use crate::ui::views::tray::{now_ms, Tray, THUMB_SIZE};
use crate::ui::{Action, DrawCx, Mask, Mouse, Resp, TrayCmd, View, ALL, PAGE};
use crate::window::{self, Placement};
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Arc;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::{D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ROUNDED_RECT};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{IDropTarget, OleInitialize, OleUninitialize, RevokeDragDrop, DROPEFFECT_MOVE};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;

/// Lives in the Controls feature, which we otherwise don't need.
const WM_MOUSELEAVE: u32 = 0x02A3;

mod connectors;
mod share;

pub const WM_APP_REMOTE: u32 = WM_APP + 2;
pub const WM_APP_CLICK_OUTSIDE: u32 = WM_APP + 3;

/// Commands a second instance can send to the running one (`islet.exe --toggle`).
pub mod remote {
    pub const TOGGLE: usize = 1;
    pub const EXPAND: usize = 2;
    pub const COLLAPSE: usize = 3;
    pub const QUIT: usize = 4;
    pub const HOLD_CLIPBOARD: usize = 5;
    pub const OPEN_TRAY: usize = 6;
    pub const OPEN_CONTROLS: usize = 7;
    pub const OPEN_CLAUDE: usize = 8;
    pub const OPEN_CUSTOM: usize = 9;
    /// Debug builds only: preview alert pills.
    pub const DEMO_CHARGING: usize = 100;
    pub const DEMO_LOW: usize = 101;
    pub const DEMO_CAMERA: usize = 102;
    pub const DEMO_VOLUME: usize = 104;
    pub const DEMO_CAPS: usize = 105;
    pub const DEMO_OUTPUT: usize = 106;
    pub const DEMO_OFFLINE: usize = 107;
    pub const DEMO_TINT: usize = 108;
}

const TIMER_HOVER: usize = 1;
const TIMER_COLLAPSE: usize = 2;
const TIMER_CLOCK: usize = 3;
const TIMER_CONFIG: usize = 4;
const TIMER_VIEW: usize = 5;
const TIMER_METER: usize = 6;
const TIMER_TRAY: usize = 7;
const TIMER_ALERT: usize = 8;
const TIMER_FULLSCREEN: usize = 9;
/// Offline is announced only if it lasts: networks drop for a moment while
/// switching or roaming.
const TIMER_OFFLINE: usize = 11;
const OFFLINE_MS: u32 = 3000;
/// A brightness change waits this long, in case Windows says it came from
/// dimming or waking the display.
const TIMER_BRIGHTNESS: usize = 12;
const BRIGHTNESS_MS: u32 = 150;
/// Album tint fade: runs only while the colour changes.
const TIMER_TINT: usize = 13;
const TINT_SECS: f32 = 0.6;
/// Googly eyes blinking: runs only for the blink.
const TIMER_BLINK: usize = 14;
/// One last look after the pointer stops, for moves the throttle skipped.
const TIMER_LOOK: usize = 15;
/// Delayed sweep to hide Windows' hardware OSD if it showed right after volume/brightness.
const TIMER_OSD_SWEEP: usize = 16;
const BLINK_SECS: f32 = 0.2;
/// Auto-hide: height (logical px) of the invisible strip at the top edge that
/// brings the tucked notch back.
const TUCK_ZONE_H: f32 = 4.0;
const HOTKEY_ID: i32 = 1;
/// Left / right arrows switch pages while the pointer is over the island.
const KEY_PREV: i32 = 2;
const KEY_NEXT: i32 = 3;
/// Page transition length.
const PAGE_SECS: f64 = 0.30;
const METER_MS: u32 = 33;

/// Tab header shown above the open view when more than one view has content.
/// Tab row that slides out below the open view.
const TABS_H: f32 = 44.0;
/// Grab handle strip at the bottom of the open view.
const HANDLE_H: f32 = 14.0;

/// Window that the low-level mouse hook reports outside clicks to.
static HOOK_TARGET: AtomicIsize = AtomicIsize::new(0);
/// Googly eyes: the window to tell about pointer moves, and when it was last told.
static EYES_TARGET: AtomicIsize = AtomicIsize::new(0);
static EYES_LAST_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The pointer as the hook last saw it, packed x << 32 | y. The hook runs
/// before the cursor moves, so `GetCursorPos` would lag one event behind.
static EYES_PT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(i64::MIN);
/// Pointer moves reach the eyes at most this often.
const EYES_MS: u32 = 16;
const WM_APP_EYES: u32 = WM_APP + 4;
const EYES_LOOK: usize = 0;
const EYES_BLINK: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenKind {
    Home,
    Music,
    Tray,
    Controls,
    Claude,
    Privacy,
    Custom,
}

impl OpenKind {
    fn label(self) -> &'static str {
        match self {
            OpenKind::Home => "Now",
            OpenKind::Music => "Music",
            OpenKind::Tray => "Tray",
            OpenKind::Controls => "Controls",
            OpenKind::Claude => "Claude",
            OpenKind::Privacy => "In use",
            OpenKind::Custom => "Custom",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompactKind {
    None,
    Capsule,
    Alert,
}

pub struct App {
    hwnd: HWND,
    cfg: Config,
    placement: Placement,
    renderer: Option<Renderer>,
    text: Text,
    machine: Machine,
    last_mode: Mode,
    anim: NotchAnim,

    home: Home,
    player: Player,
    tray: Tray,
    privacy_view: PrivacyView,
    controls: Controls,
    claude_view: ClaudeView,
    claude: Option<ClaudeUsage>,
    share: Option<Share>,
    share_ui: share::ShareUi,
    canvas_view: CanvasView,
    connectors: Option<Connectors>,
    connector_capsule: Option<CapsuleSpec>,
    skip_capsule_morph: bool,
    capsule: Capsule,
    alert_view: AlertView,
    alerts: AlertQueue<AlertKey>,
    alert_data: Vec<Alert>,
    /// The shown pill's content changed (same key).
    alert_dirty: bool,
    shown_alert: Option<AlertKey>,
    batt: Option<(battery::Notifications, battery::Watch)>,
    priv_watch: Option<privacy::Watcher>,
    /// `[alerts]` subscriptions; each exists only while its alert is on.
    audio_watch: Option<AudioWatch>,
    bright_watch: Option<BrightnessWatch>,
    /// Last brightness seen; the first report is a baseline, not a change.
    brightness: Option<u8>,
    /// When the display last dimmed, woke or turned off: the brightness change
    /// that follows is Windows', not the user's.
    display_state_at: Option<std::time::Instant>,
    key_watch: Option<KeyWatch>,
    net_watch: Option<NetWatch>,
    osd: Option<osd::Suppressor>,
    /// An offline pill was shown, so coming back gets one too.
    offline_shown: bool,
    /// Album tint: the body colour now, and the fade it is on.
    tint_cur: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    tint_from: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    tint_to: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    tint_t0: std::time::Instant,
    fs_watch: Option<game_mode::Watch>,
    /// Glass mode is active (the system supported it).
    glass_on: bool,
    fullscreen: bool,
    open_kind: OpenKind,
    compact_kind: CompactKind,
    /// Size of the last compact view shown, so it can fade out after it ends.
    compact_size: (f32, f32),
    /// Last expanded view size, frozen during collapse so `po`/`open_blur` don't jump.
    open_size_last: (f32, f32),
    /// Last hit-region height applied during collapse so we release it progressively.
    collapse_region_h: f32,
    /// Ignore hover-to-open briefly after an explicit connector "Open" collapse.
    suppress_hover_until: Option<std::time::Instant>,
    /// Layers awaiting redraw, per group.
    dirty: [Mask; 2],
    /// The next redraw of a group shows changed content: blur-morph it.
    morph_next: [bool; 2],
    /// Layers the next morph applies to (all, unless narrowed).
    morph_only: [Mask; 2],
    /// Content morphs are running (frames needed).
    morphing: bool,
    /// `late` flag of each open-view layer, for staggered fades.
    open_late: Vec<bool>,
    /// More than one view has content: show the grab handle.
    header_on: bool,
    /// The tab row is slid out.
    tabs_open: bool,
    handle_hover: bool,
    /// Tab pill positions (x, width) from the last header draw.
    tab_rects: Vec<(OpenKind, f32, f32)>,
    tab_hover: Option<OpenKind>,
    header_layer: usize,

    media: Option<Media>,
    meter: Option<IAudioMeterInformation>,
    meter_level: f32,
    meter_t: f32,
    view_tick: Option<u32>,
    /// The shape has settled since the frame loop started (cleanup done).
    shape_clean: bool,

    drop_target: Option<IDropTarget>,
    /// PNGs written to disk for dragging images out, by item id.
    png_files: Vec<(u64, PathBuf)>,

    tray_icon: Option<TrayIcon>,
    frame_timer: HANDLE,
    frame_period: u32,
    frames_on: bool,
    last_tick: i64,
    /// DWM refresh count at the last committed frame.
    last_refresh: u64,
    /// Page transition: start time (QPC) and direction (-1 / +1).
    page_anim: Option<(i64, f32)>,
    /// Last page switch from the wheel, so one flick moves one page.
    last_wheel_switch: i64,
    freq: f64,
    reduce_motion: bool,
    paused: bool,
    /// Auto-hide: the resting notch is tucked above the screen edge.
    tucked: bool,
    /// How far it is tucked away, 0 (shown) to 1 (fully hidden).
    lift: Spring,
    tracking: bool,
    down_handled: bool,
    hand: bool,
    hook: Option<HHOOK>,
    /// Pointer hook for the googly eyes: installed only while they're on screen.
    eyes_hook: Option<HHOOK>,
    blink_t0: Option<std::time::Instant>,
    taskbar_created: u32,
    cfg_watch: HANDLE,
}

fn ttl_ms(cfg: &Config) -> Option<u64> {
    cfg.tray_ttl_min.map(|m| m as u64 * 60_000)
}

impl App {
    fn new(hwnd: HWND, cfg: Config) -> Result<App> {
        let frame_timer = unsafe {
            CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)
                .or_else(|_| CreateWaitableTimerExW(None, PCWSTR::null(), 0, TIMER_ALL_ACCESS.0))?
        };
        Ok(App {
            hwnd,
            placement: window::compute_placement(&cfg),
            renderer: None,
            text: Text::new()?,
            machine: Machine::new(cfg.expand_trigger == Trigger::Hover),
            last_mode: Mode::Idle,
            anim: NotchAnim::new(cfg.idle_width, cfg.idle_height),
            home: Home::new(),
            player: Player::new(),
            tray: Tray::new(ttl_ms(&cfg)),
            privacy_view: PrivacyView::new(),
            controls: Controls::new(),
            claude_view: ClaudeView::new(cfg.claude_pin),
            claude: None,
            share: None,
            share_ui: Default::default(),
            canvas_view: CanvasView::new(feat_connectors::load_default_scene()),
            connectors: None,
            connector_capsule: None,
            skip_capsule_morph: false,
            capsule: Capsule::empty(cfg.idle_width, cfg.idle_height),
            alert_view: AlertView::new(),
            alerts: AlertQueue::default(),
            alert_data: Vec::new(),
            alert_dirty: false,
            shown_alert: None,
            batt: None,
            priv_watch: None,
            audio_watch: None,
            bright_watch: None,
            brightness: None,
            display_state_at: None,
            key_watch: None,
            net_watch: None,
            osd: None,
            offline_shown: false,
            tint_cur: color::BODY,
            tint_from: color::BODY,
            tint_to: color::BODY,
            tint_t0: std::time::Instant::now(),
            fs_watch: None,
            glass_on: false,
            fullscreen: false,
            open_kind: OpenKind::Home,
            compact_kind: CompactKind::None,
            compact_size: (cfg.idle_width, cfg.idle_height),
            open_size_last: PAGE,
            collapse_region_h: 0.0,
            suppress_hover_until: None,
            dirty: [ALL, ALL],
            morph_next: [false, false],
            morph_only: [ALL, ALL],
            morphing: false,
            open_late: Vec::new(),
            header_on: false,
            tabs_open: false,
            handle_hover: false,
            tab_rects: Vec::new(),
            tab_hover: None,
            header_layer: usize::MAX,
            media: None,
            meter: None,
            meter_level: 0.0,
            meter_t: 0.0,
            view_tick: None,
            shape_clean: false,
            drop_target: None,
            png_files: Vec::new(),
            cfg,
            tray_icon: None,
            frame_timer,
            frame_period: sys::frame_period_ms(),
            frames_on: false,
            last_tick: 0,
            last_refresh: 0,
            page_anim: None,
            last_wheel_switch: 0,
            freq: sys::qpc_freq(),
            reduce_motion: false,
            paused: false,
            tucked: false,
            lift: Spring::new(0.0, 24.0),
            tracking: false,
            down_handled: false,
            hand: false,
            hook: None,
            eyes_hook: None,
            blink_t0: None,
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
            cfg_watch: HANDLE::default(),
        })
    }

    fn start(&mut self) -> Result<()> {
        self.refresh_reduce_motion();
        window::apply_placement(self.hwnd, &self.placement);
        self.renderer = Some(Renderer::new(self.hwnd, (self.placement.w, self.placement.h), self.placement.scale)?);
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        self.tray_icon = Some(TrayIcon::new(self.hwnd, dpi));
        self.register_hotkey();
        sys::set_autostart(self.cfg.autostart);
        self.watch_config();
        dnd::clean_tray_dir();
        self.apply_features();
        self.settle_region();
        self.render();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(())
    }

    /// Starts or stops features to match the config. Disabled = not running.
    fn apply_features(&mut self) {
        if self.cfg.media && self.media.is_none() {
            self.media = Some(Media::start(self.hwnd, self.art_px()));
        } else if !self.cfg.media && self.media.is_some() {
            self.media = None;
            self.player.set(media::Snapshot::default());
        }
        if self.cfg.tray && self.drop_target.is_none() {
            self.drop_target = dnd::DropTarget::register(self.hwnd, dnd::tray_dir()).ok();
        } else if !self.cfg.tray && self.drop_target.is_some() {
            unsafe {
                let _ = RevokeDragDrop(self.hwnd);
            }
            self.drop_target = None;
            for it in self.tray.store.clear() {
                self.cleanup(it);
            }
        }
        self.tray.store.ttl_ms = ttl_ms(&self.cfg);
        // Battery: silent and unsubscribed on machines without one.
        if self.cfg.battery && self.batt.is_none() && battery::read().is_some() {
            let watch = battery::Watch::new(self.cfg.battery_low, self.cfg.battery_critical);
            self.batt = Some((battery::subscribe(self.hwnd), watch));
            self.on_power();
        } else if !self.cfg.battery && self.batt.is_some() {
            self.batt = None;
            for k in [AlertKey::Plugged, AlertKey::Unplugged, AlertKey::BatteryLow, AlertKey::BatteryFull] {
                self.dismiss_alert(k);
            }
        }
        if self.cfg.privacy && self.priv_watch.is_none() {
            self.priv_watch = privacy::Watcher::new();
            self.on_privacy(false);
        } else if !self.cfg.privacy && self.priv_watch.is_some() {
            self.priv_watch = None;
            self.privacy_view.usage = Default::default();
        }
        self.apply_alerts();
        self.controls.sync_settings(&self.cfg);
        let claude_settings = claude_usage::Settings {
            session_limit: self.cfg.claude_session_limit,
            weekly_limit: self.cfg.claude_weekly_limit,
            live: self.cfg.claude_live,
        };
        if self.cfg.claude && self.claude.is_none() {
            self.claude = ClaudeUsage::start(self.hwnd, claude_settings);
        } else if !self.cfg.claude {
            self.claude = None;
        }
        self.share_apply();
        self.connectors_apply();
        // Glass: a frosted, notch-shaped blur instead of the black body.
        if let Some(r) = self.renderer.as_mut() {
            self.glass_on = r.set_glass(self.cfg.glass).unwrap_or(false);
            if self.player.glass != self.glass_on {
                self.player.glass = self.glass_on;
                self.dirty[G_OPEN] = ALL;
            }
            if self.canvas_view.glass != self.glass_on {
                self.canvas_view.glass = self.glass_on;
                self.dirty[G_OPEN] = ALL;
            }
        }
        // The foreground hook also keeps us topmost, so it always runs.
        if self.fs_watch.is_none() {
            self.fs_watch = Some(game_mode::Watch::start(self.hwnd));
        }
        if !self.cfg.hide_fullscreen {
            self.set_fullscreen(false);
        } else {
            self.check_fullscreen();
        }
        self.update_tint();
        self.sync();
        self.update_tuck();
    }

    // ---- battery, privacy, fullscreen ------------------------------------------

    fn on_power(&mut self) {
        let Some(p) = battery::read() else { return };
        let Some((_, watch)) = self.batt.as_mut() else { return };
        let events = watch.update(p);
        let pct = format!("{}%", p.percent);
        for e in events {
            match e {
                battery::Event::PluggedIn => {
                    self.dismiss_alert(AlertKey::Unplugged);
                    let detail = match battery::rate_watts() {
                        Some(w) if w > 0.5 => format!("Charging at {w:.0} W"),
                        _ => "Plugged in".to_string(),
                    };
                    self.post_alert(Alert {
                        key: AlertKey::Plugged,
                        lead: Lead::Battery { pct: p.percent, charging: true, fill: color::OK },
                        title: "Charging".into(),
                        title_color: color::TEXT,
                        detail,
                        value: Some((pct.clone(), color::OK)),
                        actions: Vec::new(),
                        dismiss_ms: Some(3500),
                        slim: true,
                        mood: Mood::Plain,
                        code: None,
                        note: String::new(),
                    }, Priority::Transient);
                }
                battery::Event::Unplugged => {
                    self.dismiss_alert(AlertKey::Plugged);
                    let detail = match p.secs_left {
                        Some(s) => format!("{} left", battery::fmt_duration(s)),
                        None => "Unplugged".to_string(),
                    };
                    self.post_alert(Alert {
                        key: AlertKey::Unplugged,
                        lead: Lead::Battery { pct: p.percent, charging: false, fill: color::TEXT },
                        title: "On battery".into(),
                        title_color: color::TEXT,
                        detail,
                        value: Some((pct.clone(), color::TEXT)),
                        actions: Vec::new(),
                        dismiss_ms: Some(3500),
                        slim: true,
                        mood: Mood::Plain,
                        code: None,
                        note: String::new(),
                    }, Priority::Transient);
                }
                battery::Event::Low(_) => {
                    let mut actions = vec![("Dismiss", AlertAction::Dismiss)];
                    let detail = if p.saver {
                        "Battery saver is on.".to_string()
                    } else {
                        actions.insert(0, ("Battery saver", AlertAction::BatterySaver));
                        match p.secs_left {
                            Some(s) => format!("About {} left. Plug in soon.", battery::fmt_duration(s)),
                            None => "Plug in soon.".to_string(),
                        }
                    };
                    self.post_alert(Alert {
                        key: AlertKey::BatteryLow,
                        lead: Lead::Battery { pct: p.percent, charging: false, fill: color::ALERT },
                        title: format!("Battery low, {pct}"),
                        title_color: color::ALERT,
                        detail,
                        value: None,
                        actions,
                        dismiss_ms: None,
                        slim: false,
                        mood: Mood::Plain,
                        code: None,
                        note: String::new(),
                    }, Priority::Critical);
                }
                battery::Event::Full => self.post_alert(Alert {
                    key: AlertKey::BatteryFull,
                    lead: Lead::Battery { pct: 100, charging: false, fill: color::OK },
                    title: "Fully charged".into(),
                    title_color: color::TEXT,
                    detail: "You can unplug.".into(),
                    value: Some(("100%".into(), color::OK)),
                    actions: Vec::new(),
                    dismiss_ms: Some(4000),
                    slim: false,
                    mood: Mood::Plain,
                    code: None,
                    note: String::new(),
                }, Priority::Transient),
                battery::Event::Recovered => self.dismiss_alert(AlertKey::BatteryLow),
            }
        }
        self.sync();
    }

    // ---- system change alerts --------------------------------------------------

    /// Subscribes to what `[alerts]` asks for and drops the rest.
    fn apply_alerts(&mut self) {
        let a = self.cfg.alerts;
        let want_audio = a.volume || a.output_device;
        if want_audio && self.audio_watch.is_none() {
            self.audio_watch = AudioWatch::start(self.hwnd);
        } else if !want_audio {
            self.audio_watch = None;
        }
        if a.brightness && self.bright_watch.is_none() {
            self.brightness = None;
            self.bright_watch = BrightnessWatch::start(self.hwnd);
        } else if !a.brightness {
            self.bright_watch = None;
        }
        if a.caps_lock && self.key_watch.is_none() {
            self.key_watch = KeyWatch::start(self.hwnd);
        } else if !a.caps_lock {
            self.key_watch = None;
        }
        if a.network && self.net_watch.is_none() {
            self.net_watch = NetWatch::start(self.hwnd);
        } else if !a.network {
            self.net_watch = None;
            self.offline_shown = false;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_OFFLINE);
            }
        }
        for (on, k) in [
            (a.volume, AlertKey::Volume),
            (a.brightness, AlertKey::Brightness),
            (a.caps_lock, AlertKey::CapsLock),
            (a.output_device, AlertKey::Output),
            (a.network, AlertKey::Network),
        ] {
            if !on {
                self.dismiss_alert(k);
            }
        }
        if a.hide_system_osd && self.osd.is_none() {
            self.osd = osd::Suppressor::start();
        } else if !a.hide_system_osd {
            self.osd = None;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_OSD_SWEEP);
            }
        }
    }

    /// While the notch is open its own controls are what changed the level,
    /// and a pill would only queue up behind it.
    fn quiet(&self) -> bool {
        self.machine.mode().is_open()
    }

    fn slim_alert(key: AlertKey, lead: Lead, title: String, value: Option<(String, windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F)>, ms: u32) -> Alert {
        Alert {
            key,
            lead,
            title,
            title_color: color::TEXT,
            detail: String::new(),
            value,
            actions: Vec::new(),
            dismiss_ms: Some(ms),
            slim: true,
            mood: Mood::Plain,
            code: None,
            note: String::new(),
        }
    }

    fn show_volume(&mut self, level: f32, muted: bool) {
        let icon = if muted || level <= 0.0 { Icon::Mute } else { Icon::Speaker };
        let lead = Lead::Level { icon, frac: level, dim: muted };
        self.post_alert(Self::slim_alert(AlertKey::Volume, lead, String::new(), None, 1500), Priority::Transient);
    }

    fn show_brightness(&mut self, pct: u8) {
        let lead = Lead::Level { icon: Icon::Sun, frac: pct as f32 / 100.0, dim: false };
        self.post_alert(Self::slim_alert(AlertKey::Brightness, lead, String::new(), None, 1500), Priority::Transient);
    }

    fn show_caps(&mut self, on: bool) {
        let (v, c) = if on { ("On", color::ACCENT) } else { ("Off", color::TEXT_2) };
        let a = Self::slim_alert(AlertKey::CapsLock, Lead::Icon(Icon::CapsLock, c), "Caps Lock".into(), Some((v.into(), c)), 1500);
        self.post_alert(a, Priority::Transient);
    }

    fn show_output(&mut self, name: String) {
        let icon = if syswatch::is_headphones(&name) { Icon::Headphones } else { Icon::Speaker };
        let a = Self::slim_alert(AlertKey::Output, Lead::Icon(icon, color::TEXT), name, None, 2500);
        self.post_alert(a, Priority::Transient);
    }

    fn show_network(&mut self, online: bool) {
        let a = if online {
            Self::slim_alert(AlertKey::Network, Lead::Icon(Icon::Wifi, color::OK), "Back online".into(), None, 2500)
        } else {
            Self::slim_alert(AlertKey::Network, Lead::Icon(Icon::Offline, color::ALERT), "No internet".into(), None, 4000)
        };
        self.post_alert(a, Priority::Transient);
    }

    fn on_syswatch(&mut self, what: usize, lp: isize) {
        match what {
            syswatch::VOLUME => {
                if let Some(o) = &self.osd {
                    o.suppress_now();
                    unsafe { SetTimer(Some(self.hwnd), TIMER_OSD_SWEEP, 40, None) };
                }
                if self.cfg.alerts.volume && !self.quiet() {
                    let (level, muted) = syswatch::unpack_volume(lp);
                    self.show_volume(level, muted);
                }
            }
            syswatch::OUTPUT => {
                if let Some(w) = self.audio_watch.as_mut() {
                    w.rebind();
                }
                let name = self.audio_watch.as_ref().and_then(|w| w.output_name());
                if let (true, Some(name)) = (self.cfg.alerts.output_device, name) {
                    self.show_output(name);
                }
            }
            syswatch::NETWORK => {
                if lp != 0 {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_OFFLINE);
                    }
                    if std::mem::take(&mut self.offline_shown) {
                        self.show_network(true);
                    }
                } else if !self.offline_shown {
                    unsafe { SetTimer(Some(self.hwnd), TIMER_OFFLINE, OFFLINE_MS, None) };
                }
            }
            _ => {}
        }
    }

    /// `PBT_POWERSETTINGCHANGE` carrying the display brightness.
    fn on_brightness(&mut self, pct: u8) {
        let before = self.brightness.replace(pct);
        if before.is_some_and(|b| b != pct) {
            if let Some(o) = &self.osd {
                o.suppress_now();
                unsafe { SetTimer(Some(self.hwnd), TIMER_OSD_SWEEP, 40, None) };
            }
            if !self.quiet() {
                unsafe { SetTimer(Some(self.hwnd), TIMER_BRIGHTNESS, BRIGHTNESS_MS, None) };
            }
        }
    }

    fn brightness_settled(&mut self) {
        let dimming = self.display_state_at.is_some_and(|t| t.elapsed().as_millis() < 2000);
        if let (false, Some(pct)) = (dimming, self.brightness) {
            self.show_brightness(pct);
        }
    }

    /// `announce`: show a pill for devices that just started being used.
    fn on_privacy(&mut self, announce: bool) {
        let Some(w) = &self.priv_watch else { return };
        let usage = if announce { w.rearm_and_scan() } else { w.scan() };
        let old = std::mem::replace(&mut self.privacy_view.usage, usage);
        let u = self.privacy_view.usage.clone();
        for (key, now, before, icon, c, title) in [
            (AlertKey::Camera, &u.cam, &old.cam, Icon::Camera, color::OK, "Camera in use"),
            (AlertKey::Mic, &u.mic, &old.mic, Icon::Mic, color::ACCENT, "Microphone in use"),
        ] {
            if now.is_empty() {
                self.dismiss_alert(key);
            } else if announce && before.is_empty() {
                self.post_alert(Alert {
                    key,
                    lead: Lead::Icon(icon, c),
                    title: title.into(),
                    title_color: color::TEXT,
                    detail: now.join(", "),
                    value: None,
                    actions: Vec::new(),
                    dismiss_ms: Some(3000),
                    slim: false,
                    mood: Mood::Plain,
                    code: None,
                    note: String::new(),
                }, Priority::Critical);
            }
        }
        if self.open_kind == OpenKind::Privacy {
            self.dirty[G_OPEN] = ALL;
        }
        self.sync();
    }

    fn check_fullscreen(&mut self) {
        if !self.cfg.hide_fullscreen {
            return;
        }
        if game_mode::fullscreen_on(self.hwnd) {
            // Only hide if it's still fullscreen in a moment: windows that
            // flash up briefly (players starting, overlays) mustn't blink us.
            if !self.fullscreen {
                unsafe { SetTimer(Some(self.hwnd), TIMER_FULLSCREEN, 500, None) };
            }
        } else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_FULLSCREEN);
            }
            self.set_fullscreen(false);
        }
    }

    fn set_fullscreen(&mut self, fs: bool) {
        if fs == self.fullscreen {
            return;
        }
        crate::log!("fullscreen: {fs}");
        self.fullscreen = fs;
        self.update_eyes();
        if fs {
            self.input(Input::Collapse);
        }
        if !self.paused {
            unsafe {
                let _ = ShowWindow(self.hwnd, if fs { SW_HIDE } else { SW_SHOWNOACTIVATE });
            }
        }
    }

    #[cfg(debug_assertions)]
    fn demo(&mut self, which: usize) {
        let a = match which {
            remote::DEMO_CHARGING => (Alert {
                key: AlertKey::Plugged,
                lead: Lead::Battery { pct: 82, charging: true, fill: color::OK },
                title: "Charging".into(),
                title_color: color::TEXT,
                detail: "Charging at 45 W".into(),
                value: Some(("82%".into(), color::OK)),
                actions: Vec::new(),
                dismiss_ms: Some(6000),
                slim: true,
                mood: Mood::Plain,
                code: None,
                note: String::new(),
            }, Priority::Transient),
            remote::DEMO_LOW => (Alert {
                key: AlertKey::BatteryLow,
                lead: Lead::Battery { pct: 9, charging: false, fill: color::ALERT },
                title: "Battery low, 9%".into(),
                title_color: color::ALERT,
                detail: "About 18 m left. Plug in soon.".into(),
                value: None,
                actions: vec![("Battery saver", AlertAction::BatterySaver), ("Dismiss", AlertAction::Dismiss)],
                dismiss_ms: None,
                slim: false,
                mood: Mood::Plain,
                code: None,
                note: String::new(),
            }, Priority::Critical),
            remote::DEMO_VOLUME => return self.show_volume(0.64, false),
            remote::DEMO_CAPS => return self.show_caps(true),
            remote::DEMO_OUTPUT => return self.show_output("Headphones (WH-1000XM4)".into()),
            remote::DEMO_OFFLINE => return self.show_network(false),
            _ => (Alert {
                key: AlertKey::Camera,
                lead: Lead::Icon(Icon::Camera, color::OK),
                title: "Camera in use".into(),
                title_color: color::TEXT,
                detail: "Teams".into(),
                value: None,
                actions: Vec::new(),
                dismiss_ms: Some(6000),
                slim: false,
                mood: Mood::Plain,
                code: None,
                note: String::new(),
            }, Priority::Critical),
        };
        self.post_alert(a.0, a.1);
    }

    // ---- alerts ----------------------------------------------------------------

    fn post_alert(&mut self, a: Alert, p: Priority) {
        let key = a.key;
        self.alert_data.retain(|x| x.key != key);
        self.alert_data.push(a);
        self.alerts.post(key, p);
        if self.shown_alert == Some(key) {
            self.alert_dirty = true; // content changed: redraw and restart its timer
        }
        self.sync();
    }

    fn dismiss_alert(&mut self, key: AlertKey) {
        if self.alerts.dismiss(key) {
            self.alert_data.retain(|x| x.key != key);
            self.sync();
            if key == AlertKey::Share {
                self.share_pill_gone();
            }
        }
    }

    fn art_px(&self) -> u32 {
        (ART_SIZE * self.placement.scale).round() as u32
    }

    // ---- state machine plumbing -------------------------------------------

    fn input(&mut self, i: Input) {
        if self.paused {
            return;
        }
        let fx = self.machine.handle(i);
        let h = Some(self.hwnd);
        unsafe {
            if fx.cancel_hover {
                let _ = KillTimer(h, TIMER_HOVER);
            }
            if fx.cancel_collapse {
                let _ = KillTimer(h, TIMER_COLLAPSE);
            }
            if fx.arm_hover {
                SetTimer(h, TIMER_HOVER, self.cfg.hover_delay_ms.max(1), None);
            }
            if fx.arm_collapse {
                SetTimer(h, TIMER_COLLAPSE, self.cfg.collapse_delay_ms, None);
            }
        }
        if fx.mode_changed {
            self.on_mode_changed();
            self.update_eyes();
        }
    }

    /// Views that currently have something to show, in tab order.
    fn tabs(&self) -> Vec<OpenKind> {
        let mut v = Vec::new();
        if self.player.snap.active {
            v.push(OpenKind::Music);
        }
        if self.cfg.tray {
            v.push(OpenKind::Tray);
        }
        if self.cfg.claude {
            v.push(OpenKind::Claude);
        }
        v.push(OpenKind::Controls);
        if self.cfg.connectors && self.canvas_view.has_content() {
            v.push(OpenKind::Custom);
        }
        if self.privacy_view.usage.any() {
            v.push(OpenKind::Privacy);
        }
        if v.is_empty() {
            v.push(OpenKind::Home);
        }
        v
    }

    /// Extra height below the view while the tab row is out.
    fn tabs_h(&self) -> f32 {
        if self.header_on && self.tabs_open {
            TABS_H
        } else {
            0.0
        }
    }

    fn open_view(&self) -> &dyn View {
        match self.open_kind {
            OpenKind::Home => &self.home,
            OpenKind::Music => &self.player,
            OpenKind::Tray => &self.tray,
            OpenKind::Controls => &self.controls,
            OpenKind::Claude => &self.claude_view,
            OpenKind::Privacy => &self.privacy_view,
            OpenKind::Custom => &self.canvas_view,
        }
    }

    fn open_view_mut(&mut self) -> &mut dyn View {
        match self.open_kind {
            OpenKind::Home => &mut self.home,
            OpenKind::Music => &mut self.player,
            OpenKind::Tray => &mut self.tray,
            OpenKind::Controls => &mut self.controls,
            OpenKind::Claude => &mut self.claude_view,
            OpenKind::Privacy => &mut self.privacy_view,
            OpenKind::Custom => &mut self.canvas_view,
        }
    }

    fn open_size(&self) -> (f32, f32) {
        let (w, h) = self.open_view().size();
        (w, h + self.tabs_h())
    }

    fn compact_view_size(&self) -> (f32, f32) {
        match self.compact_kind {
            CompactKind::Capsule => self.capsule.size(),
            CompactKind::Alert => self.alert_view.size(),
            CompactKind::None => (self.cfg.idle_width, self.cfg.idle_height),
        }
    }

    fn target_size(&self, mode: Mode) -> (f32, f32) {
        match mode {
            Mode::Idle => (self.cfg.idle_width, self.cfg.idle_height),
            Mode::Compact => self.compact_view_size(),
            Mode::Expanded | Mode::Pinned => self.open_size(),
        }
    }

    fn on_mode_changed(&mut self) {
        let mode = self.machine.mode();
        crate::log!("mode → {mode:?}");
        let opening = mode.is_open() && !self.last_mode.is_open();
        self.last_mode = mode;
        if mode.is_open() {
            if opening {
                if self.player.showing_devices() {
                    self.dirty[G_OPEN] = ALL;
                }
                self.player.show_devices(None);
                self.controls.close_settings();
                if !self.tray.drop_target {
                    // Open on connector canvas when an active connector capsule
                    // has priority (or no music is playing), music when playing,
                    // otherwise where we left off.
                    let tabs = self.tabs();
                    let prefer_custom = self.connector_capsule.is_some()
                        && tabs.contains(&OpenKind::Custom)
                        && (!self.player.snap.playing || self.connector_capsule_priority() < Priority::Music);
                    let kind = if prefer_custom {
                        OpenKind::Custom
                    } else if self.player.snap.playing && tabs.contains(&OpenKind::Music) {
                        OpenKind::Music
                    } else if tabs.contains(&self.open_kind) {
                        self.open_kind
                    } else {
                        tabs[0]
                    };
                    self.switch_view(kind);
                }
                if self.open_kind == OpenKind::Controls {
                    self.refresh_controls();
                }
                // Layers survive while closed; refresh only what may be stale.
                self.dirty[G_OPEN] |= match self.open_kind {
                    OpenKind::Music => 1 << 1,
                    _ => ALL,
                };
                self.install_hook();
            }
            self.update_header();
            if self.open_kind == OpenKind::Home {
                if self.home.update_clock() {
                    self.dirty[G_OPEN] = ALL;
                }
                unsafe { SetTimer(Some(self.hwnd), TIMER_CLOCK, sys::ms_to_next_minute(), None) };
            }
        } else {
            self.remove_hook();
            self.tab_hover = None;
            self.tabs_open = false;
            self.handle_hover = false;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_CLOCK);
            }
        }
        self.retarget();
        self.update_timers();
        self.update_tuck();
    }

    /// Moves to the previous (-1) or next (+1) page with a slide-and-blur.
    fn switch_page(&mut self, delta: i32) {
        if !self.machine.mode().is_open() {
            return;
        }
        let tabs = self.tabs();
        if tabs.len() < 2 {
            return;
        }
        let i = tabs.iter().position(|k| *k == self.open_kind).unwrap_or(0) as i32;
        let next = tabs[(i + delta).rem_euclid(tabs.len() as i32) as usize];
        self.player.show_devices(None);
        self.controls.close_settings();
        self.switch_view(next);
        self.page_anim = if self.reduce_motion { None } else { Some((sys::qpc(), delta.signum() as f32)) };
        self.update_timers();
        self.retarget();
        self.start_frames();
    }

    fn page_progress(&self) -> Option<(f32, f32)> {
        let (t0, dir) = self.page_anim?;
        let k = (((sys::qpc() - t0) as f64 / self.freq) / PAGE_SECS).clamp(0.0, 1.0) as f32;
        Some((k, dir))
    }

    fn switch_view(&mut self, kind: OpenKind) {
        if kind != self.open_kind {
            self.open_kind = kind;
            self.dirty[G_OPEN] = ALL;
            if kind == OpenKind::Controls {
                self.refresh_controls();
            }
            if kind == OpenKind::Claude {
                if let Some(c) = &self.claude {
                    c.refresh();
                }
            }
        }
    }

    /// Reads current volume, brightness, theme and radios for the Controls view.
    fn refresh_controls(&mut self) {
        self.controls.volume = audio::volume();
        self.controls.brightness = sysact::brightness(self.hwnd);
        self.controls.dark = sysact::dark_mode();
        self.controls.sync_settings(&self.cfg);
        sysact::radios_async(self.hwnd, None);
        self.dirty[G_OPEN] = ALL;
    }

    fn control(&mut self, cmd: ControlCmd) {
        match cmd {
            ControlCmd::Volume(v) => audio::set_volume(v),
            ControlCmd::ToggleMute => audio::toggle_mute(),
            ControlCmd::Brightness(b) => sysact::set_brightness(self.hwnd, b),
            ControlCmd::OpenSystemSettings => {
                self.input(Input::Collapse);
                sysact::settings();
            }
            ControlCmd::ToggleSetting(key) => self.toggle_setting(key),
            ControlCmd::Press(b) => match b {
                Button::Wifi => sysact::radios_async(self.hwnd, Some(windows::Devices::Radios::RadioKind::WiFi)),
                Button::Bluetooth => sysact::radios_async(self.hwnd, Some(windows::Devices::Radios::RadioKind::Bluetooth)),
                Button::Dark => sysact::set_dark_mode(self.controls.dark),
                Button::Glass => {
                    self.cfg.glass = self.controls.glass;
                    Config::save_value("appearance", "glass", if self.cfg.glass { "true" } else { "false" });
                    self.apply_features();
                }
                // These hand off to Windows; get out of the way first.
                Button::Snip | Button::Lock | Button::Sleep => {
                    self.input(Input::Collapse);
                    match b {
                        Button::Snip => sysact::screenshot(),
                        Button::Lock => sysact::lock(),
                        _ => sysact::sleep(),
                    }
                }
                Button::Settings => {}
            },
        }
    }

    fn toggle_setting(&mut self, key: SettingKey) {
        let bval = |on: bool| if on { "true" } else { "false" };
        match key {
            SettingKey::AlbumTint => {
                self.cfg.album_tint = !self.cfg.album_tint;
                Config::save_value("appearance", "album_tint", bval(self.cfg.album_tint));
                self.update_tint();
            }
            SettingKey::GooglyEyes => {
                self.cfg.googly_eyes = !self.cfg.googly_eyes;
                Config::save_value("appearance", "googly_eyes", bval(self.cfg.googly_eyes));
                self.sync();
            }
            SettingKey::Glass => {
                self.cfg.glass = !self.cfg.glass;
                Config::save_value("appearance", "glass", bval(self.cfg.glass));
                self.apply_features();
            }
            SettingKey::HideSystemOsd => {
                self.cfg.alerts.hide_system_osd = !self.cfg.alerts.hide_system_osd;
                Config::save_value("alerts", "hide_system_osd", bval(self.cfg.alerts.hide_system_osd));
                self.apply_alerts();
            }
            SettingKey::AlertVolume => {
                self.cfg.alerts.volume = !self.cfg.alerts.volume;
                Config::save_value("alerts", "volume", bval(self.cfg.alerts.volume));
                self.apply_alerts();
            }
            SettingKey::AlertBrightness => {
                self.cfg.alerts.brightness = !self.cfg.alerts.brightness;
                Config::save_value("alerts", "brightness", bval(self.cfg.alerts.brightness));
                self.apply_alerts();
            }
            SettingKey::AlertCapsLock => {
                self.cfg.alerts.caps_lock = !self.cfg.alerts.caps_lock;
                Config::save_value("alerts", "caps_lock", bval(self.cfg.alerts.caps_lock));
                self.apply_alerts();
            }
            SettingKey::AlertOutput => {
                self.cfg.alerts.output_device = !self.cfg.alerts.output_device;
                Config::save_value("alerts", "output_device", bval(self.cfg.alerts.output_device));
                self.apply_alerts();
            }
            SettingKey::AlertNetwork => {
                self.cfg.alerts.network = !self.cfg.alerts.network;
                Config::save_value("alerts", "network", bval(self.cfg.alerts.network));
                self.apply_alerts();
            }
            SettingKey::AutoHide => {
                self.cfg.auto_hide = !self.cfg.auto_hide;
                Config::save_value("behavior", "auto_hide", bval(self.cfg.auto_hide));
                self.update_tuck();
            }
            SettingKey::HideFullscreen => {
                self.cfg.hide_fullscreen = !self.cfg.hide_fullscreen;
                Config::save_value("behavior", "hide_in_fullscreen", bval(self.cfg.hide_fullscreen));
                if self.cfg.hide_fullscreen {
                    self.check_fullscreen();
                } else {
                    self.set_fullscreen(false);
                }
            }
            SettingKey::Autostart => {
                self.cfg.autostart = !self.cfg.autostart;
                Config::save_value("startup", "autostart", bval(self.cfg.autostart));
                sys::set_autostart(self.cfg.autostart);
            }
            SettingKey::HoverExpand => {
                let next = match self.cfg.expand_trigger {
                    Trigger::Hover => Trigger::Click,
                    Trigger::Click => Trigger::Hover,
                };
                self.cfg.expand_trigger = next;
                self.machine.set_hover_expands(next == Trigger::Hover);
                Config::save_value("behavior", "expand_trigger", if next == Trigger::Hover { "\"hover\"" } else { "\"click\"" });
            }
        }
        self.controls.sync_settings(&self.cfg);
    }

    fn update_header(&mut self) {
        let on = false;
        if on != self.header_on {
            self.header_on = on;
            self.dirty[G_OPEN] = ALL;
        }
        if !on {
            self.tabs_open = false;
        }
        if !self.tray.show_title || !self.privacy_view.show_title {
            // Views keep their own titles now that tabs live below them.
            self.tray.show_title = true;
            self.privacy_view.show_title = true;
            if matches!(self.open_kind, OpenKind::Tray | OpenKind::Privacy) {
                self.dirty[G_OPEN] = ALL;
            }
        }
    }

    /// Re-derives compact content, open view and size after any feature change.
    fn sync(&mut self) {
        // Resting capsule: primary activity, secondary badge, privacy dots.
        let skip_morph = std::mem::take(&mut self.skip_capsule_morph);
        let mut cap = self.build_capsule();
        if cap != self.capsule {
            if !skip_morph {
                self.morph_next[G_COMPACT] = true;
            }
            (cap.gaze, cap.blink) = (self.capsule.gaze, self.capsule.blink);
            self.capsule = cap;
            if self.compact_kind == CompactKind::Capsule {
                self.dirty[G_COMPACT] = ALL;
            }
        }
        // The highest-priority alert pill takes over the resting notch.
        let cur = self.alerts.current();
        let refresh = std::mem::take(&mut self.alert_dirty);
        if cur != self.shown_alert || refresh {
            // A new pill blurs in over the old one; new content for the same
            // pill is swapped in place and animated by the view itself.
            let same_pill = cur == self.shown_alert;
            self.shown_alert = cur;
            let a = cur.and_then(|k| self.alert_data.iter().find(|a| a.key == k).cloned());
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_ALERT);
                if let Some(ms) = a.as_ref().and_then(|a| a.dismiss_ms) {
                    SetTimer(Some(self.hwnd), TIMER_ALERT, ms, None);
                }
            }
            self.alert_view.set(a);
            if !same_pill {
                self.morph_next[G_COMPACT] = true;
            }
            if self.compact_kind == CompactKind::Alert {
                self.dirty[G_COMPACT] = ALL;
            }
        }
        let ck = if self.shown_alert.is_some() {
            CompactKind::Alert
        } else if !self.capsule.is_empty() {
            CompactKind::Capsule
        } else {
            CompactKind::None
        };
        if ck != self.compact_kind {
            self.compact_kind = ck;
            self.dirty[G_COMPACT] = ALL;
        }
        if ck != CompactKind::None {
            self.compact_size = self.compact_view_size();
        } else if self.machine.mode().is_open() || self.anim.h.pos > self.cfg.idle_height + 8.0 {
            self.compact_size = (self.cfg.idle_width, self.cfg.idle_height);
        }
        self.input(Input::ActivitiesChanged(ck != CompactKind::None));
        let buttons = ck == CompactKind::Alert && self.alert_view.alert.as_ref().is_some_and(|a| !a.actions.is_empty());
        self.input(Input::ActionablePill(buttons));
        self.update_eyes();
        if self.machine.mode().is_open() {
            let tabs = self.tabs();
            if !tabs.contains(&self.open_kind) {
                self.switch_view(tabs[0]);
            }
            self.update_header();
            // Tab labels carry counts.
            if self.header_on {
                self.dirty[G_OPEN] |= self.header_bit();
            }
        }
        if self.anim.target() != self.target_size(self.machine.mode()) {
            self.retarget();
        } else if !self.frames_on {
            self.render();
        }
        self.update_timers();
        self.update_tuck();
    }

    fn build_capsule(&self) -> Capsule {
        #[derive(Clone, Copy)]
        enum Act {
            Battery,
            Music,
            Tray,
            Claude,
            Connector,
        }
        let low = self.batt.as_ref().and_then(|(_, w)| if w.is_low() { w.last() } else { None });
        let snap = &self.player.snap;
        let mut acts = Vec::new();
        if low.is_some() {
            acts.push((Act::Battery, Priority::Critical));
        }
        if snap.active && snap.playing {
            acts.push((Act::Music, Priority::Music));
        }
        // Pinned Claude usage ranks just above the tray.
        let session = self.claude_view.usage.session;
        let week = self.claude_view.usage.week;
        if self.cfg.claude && self.claude_view.pinned && session.frac.is_some() {
            acts.push((Act::Claude, Priority::Tray));
        }
        if !self.tray.store.is_empty() {
            acts.push((Act::Tray, Priority::Tray));
        }
        if self.cfg.connectors && self.connector_capsule.is_some() {
            acts.push((Act::Connector, self.connector_capsule_priority()));
        }
        let n = self.tray.store.len().to_string();
        // (left, right, badge): an activity fills both sides when it's alone;
        // as the secondary, only its badge shows on the right.
        let glyphs = |a: Act| -> (Glyph, Glyph, Glyph) {
            match a {
                Act::Battery => {
                    let pct = low.map(|p| p.percent).unwrap_or(0);
                    let g = Glyph::Battery { pct, charging: false, color: color::ALERT };
                    (g.clone(), Glyph::None, g)
                }
                Act::Music => (Glyph::Art(snap.art.clone()), Glyph::Bars, Glyph::Bars),
                Act::Claude => {
                    // Alone: session on the left, week on the right.
                    let s = Glyph::RingText(session.frac.unwrap_or(0.0), meter_color(&session));
                    let w = match week.frac {
                        Some(f) => Glyph::RingText(f, meter_color(&week)),
                        None => Glyph::None,
                    };
                    (s.clone(), w, s)
                }
                Act::Tray => (
                    Glyph::Icon(Icon::Inbox, color::TEXT_2),
                    Glyph::Text(n.clone(), color::ACCENT),
                    Glyph::IconText(Icon::Inbox, n.clone(), color::ACCENT),
                ),
                Act::Connector => self.connector_capsule_glyphs().unwrap_or((Glyph::None, Glyph::None, Glyph::None)),
            }
        };
        let (p, s) = pick(&acts);
        let mut c = Capsule::empty(self.cfg.idle_width, self.cfg.idle_height);
        if let Some(p) = p {
            let (l, r, _) = glyphs(p);
            c.left = l;
            c.right = r;
        }
        if let Some(s) = s {
            c.right = glyphs(s).2;
            // Music sharing the capsule keeps its bars, beside the art.
            if matches!(p, Some(Act::Music)) {
                c.left = Glyph::ArtBars(snap.art.clone());
            }
        }
        c.bar_color = self.player.tint();
        c.mic = !self.privacy_view.usage.mic.is_empty();
        c.cam = !self.privacy_view.usage.cam.is_empty();
        // Googly eyes take a free side; music and other activities come first.
        if self.cfg.googly_eyes {
            if c.right == Glyph::None && !c.mic && !c.cam {
                c.right = Glyph::Eyes;
            } else if c.left == Glyph::None {
                c.left = Glyph::Eyes;
            }
        }
        if matches!(p, Some(Act::Connector)) || matches!(s, Some(Act::Connector)) {
            let split = s.is_some() || c.left == Glyph::Eyes || c.right == Glyph::Eyes;
            self.fit_connector_capsule(&mut c, split);
        }
        c
    }

    fn header_bit(&self) -> Mask {
        if self.header_layer < 31 {
            1 << self.header_layer
        } else {
            ALL
        }
    }

    /// Points the morph at the current mode's size.
    fn retarget(&mut self) {
        let mode = self.machine.mode();
        let (tw, th) = self.target_size(mode);
        self.anim.set_target(tw, th, self.reduce_motion);
        // While morphing, the hit area covers both the current and target shape.
        let (cw, ch) = self.anim.size();
        let zone = (!mode.is_open()).then(|| self.zone());
        // Headroom for the spring's overshoot.
        // Headroom for the spring's overshoot and the motion blur's halo,
        // so the halo is never cut into a hard rectangle.
        let reg_h = ch.max(th) * 1.06 + 24.0;
        self.collapse_region_h = reg_h;
        window::set_region(self.hwnd, &self.placement, (cw.max(tw) * 1.06 + 48.0, reg_h), zone);
        if self.anim.settled() {
            self.render();
            self.settle_region();
        } else {
            self.start_frames();
        }
    }

    fn zone(&self) -> (f32, f32) {
        let (w, h) = self.target_size(self.machine.mode());
        (self.cfg.hover_zone_width.max(w), self.cfg.hover_zone_height.max(h))
    }

    /// Auto-hide: tucks the resting notch away, or brings it back while the
    /// pointer is on it, it is open, or an alert needs to be seen.
    fn update_tuck(&mut self) {
        let tuck = self.cfg.auto_hide && !self.paused && !self.machine.mode().is_open() && !self.tracking && self.shown_alert.is_none();
        if tuck == self.tucked {
            return;
        }
        self.tucked = tuck;
        let t = if tuck { 1.0 } else { 0.0 };
        if self.reduce_motion {
            self.lift.snap(t);
        } else {
            self.lift.target = t;
        }
        if !tuck {
            // Grow the hit area back first, so the pointer that just arrived
            // in the strip stays inside it.
            let (tw, th) = self.anim.target();
            let zone = (!self.machine.mode().is_open()).then(|| self.zone());
            window::set_region(self.hwnd, &self.placement, (tw * 1.06 + 48.0, th * 1.06 + 24.0), zone);
        }
        if self.lift.settled() {
            self.render();
            self.settle_region();
        } else {
            self.start_frames();
        }
    }

    fn settle_region(&self) {
        if self.tucked && self.lift.settled() {
            // Fully tucked: only a thin strip at the top edge stays live.
            let zone = (self.cfg.hover_zone_width, TUCK_ZONE_H);
            window::set_region(self.hwnd, &self.placement, (0.0, 0.0), Some(zone));
            return;
        }
        let mode = self.machine.mode();
        let zone = (!mode.is_open()).then(|| self.zone());
        window::set_region(self.hwnd, &self.placement, self.anim.target(), zone);
    }

    // ---- media ---------------------------------------------------------------

    fn on_media(&mut self, snap: media::Snapshot) {

        let was_playing = self.player.snap.playing;
        let (mask, new_track) = self.player.set(snap);
        if mask == ALL && self.open_kind == OpenKind::Music {
            if new_track {
                self.morph_next[G_OPEN] = true;
            } else if was_playing != self.player.snap.playing {
                // Only the play/pause button blurs between its two glyphs.
                self.morph_next[G_OPEN] = true;
                self.morph_only[G_OPEN] = 1 << crate::ui::views::player::L_PLAY;
            }
        }
        if self.open_kind == OpenKind::Music {
            self.dirty[G_OPEN] |= mask;
        }
        self.update_tint();
        self.sync();
    }

    // ---- album tint ----------------------------------------------------------

    /// While music plays, the body fades toward the art's colour; otherwise
    /// (or in glass mode, or with grey art) back to black.
    fn update_tint(&mut self) {
        let art = (self.cfg.album_tint && !self.glass_on && self.player.snap.playing).then(|| self.player.art_colour()).flatten();
        self.fade_tint(art.map(tint::body).unwrap_or(color::BODY));
    }

    fn fade_tint(&mut self, target: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F) {
        if target == self.tint_to {
            return;
        }
        self.tint_from = self.tint_cur;
        self.tint_to = target;
        self.tint_t0 = std::time::Instant::now();
        unsafe { SetTimer(Some(self.hwnd), TIMER_TINT, 16, None) };
    }

    fn tint_tick(&mut self) {
        let t = (self.tint_t0.elapsed().as_secs_f32() / TINT_SECS).min(1.0);
        let c = tint::mix(self.tint_from, self.tint_to, smoothstep(0.0, 1.0, t));
        self.tint_cur = c;
        if let Some(r) = self.renderer.as_mut() {
            let _ = r.set_body(c);
        }
        self.player.body = c;
        if self.open_kind == OpenKind::Music && self.machine.mode().is_open() {
            self.dirty[G_OPEN] = ALL;
            if !self.frames_on {
                self.render();
            }
        }
        if t >= 1.0 {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_TINT);
            }
        }
    }

    // ---- tray ----------------------------------------------------------------

    fn hold(&mut self, incoming: Vec<Incoming>) {
        let now = now_ms();
        let px = (THUMB_SIZE * self.placement.scale * 1.5).round() as i32;
        let mut refused = false;
        for inc in incoming {
            let (payload, name, thumb) = match inc {
                Incoming::Path { path, dir } => {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
                    let thumb = dnd::shell_thumb(&path, px);
                    (Payload::File { path, dir }, name, thumb)
                }
                Incoming::Owned(path) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let thumb = dnd::shell_thumb(&path, px);
                    (Payload::Owned { path }, name, thumb)
                }
                Incoming::Text(s) => (Payload::Text(s), "Text".into(), None),
                Incoming::Png(png) => {
                    let thumb = dnd::png_thumb(&png, px as u32);
                    (Payload::Image { png }, "Image".into(), thumb)
                }
            };
            let owned = if let Payload::Owned { path } = &payload { Some(path.clone()) } else { None };
            match self.tray.store.add(None, payload, name, thumb.map(Arc::new), now) {
                Ok((_, evicted)) => {
                    for it in evicted {
                        self.cleanup(it);
                    }
                }
                Err(Refused::TooLarge) => {
                    refused = true;
                    if let Some(p) = owned.and_then(|p| p.parent().map(|d| d.to_path_buf())) {
                        let _ = std::fs::remove_dir_all(p);
                    }
                }
            }
        }
        if refused {
            self.tray.notify("Not held: text and images are limited to 32 MB in total.");
        }
        self.tray_changed();
    }

    /// Deletes anything we wrote to disk for an item that is gone.
    fn cleanup(&mut self, it: Item) {
        if let Payload::Owned { path } = &it.payload {
            if let Some(dir) = path.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        self.png_files.retain(|(id, p)| {
            if *id == it.id {
                if let Some(d) = p.parent() {
                    let _ = std::fs::remove_dir_all(d);
                }
                false
            } else {
                true
            }
        });
        self.tray.forget(it.id);
    }

    fn tray_changed(&mut self) {
        if self.open_kind == OpenKind::Tray {
            self.morph_next[G_OPEN] = true;
        }
        let now = now_ms();
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_TRAY);
            if let Some(ms) = self.tray.store.next_deadline(now) {
                SetTimer(Some(self.hwnd), TIMER_TRAY, (ms.min(u32::MAX as u64) as u32).max(50), None);
            }
        }
        if self.open_kind == OpenKind::Tray {
            self.dirty[G_OPEN] = ALL;
        }
        self.sync();
    }

    fn expire_tray(&mut self) {
        for it in self.tray.store.expire(now_ms()) {
            self.cleanup(it);
        }
        self.tray_changed();
    }

    fn png_file(&mut self, id: u64) -> Option<PathBuf> {
        if let Some((_, p)) = self.png_files.iter().find(|(i, _)| *i == id) {
            return Some(p.clone());
        }
        let Some(Payload::Image { png }) = self.tray.store.get(id).map(|i| &i.payload) else { return None };
        let p = dnd::materialize_png(&dnd::tray_dir(), png)?;
        self.png_files.push((id, p.clone()));
        Some(p)
    }

    fn tray_cmd(&mut self, cmd: TrayCmd) {
        match cmd {
            TrayCmd::HoldClipboard => {
                let items = dnd::read_clipboard(&dnd::tray_dir());
                if items.is_empty() {
                    self.tray.notify("The clipboard is empty, or holds nothing the tray can keep.");
                }
                self.hold(items);
            }
            TrayCmd::ClearAll => {
                for it in self.tray.store.clear() {
                    self.cleanup(it);
                }
                self.tray_changed();
            }
            TrayCmd::Remove(id) => {
                if let Some(it) = self.tray.store.remove(id) {
                    self.cleanup(it);
                }
                self.tray_changed();
            }
            TrayCmd::Pin(id) => {
                self.tray.store.toggle_pin(id, now_ms());
                self.tray_changed();
            }
            TrayCmd::Copy(id) => {
                if let Some(obj) = self.data_object(&[id], true) {
                    dnd::set_clipboard(&obj);
                }
            }
            TrayCmd::Open(id) => {
                let path = match self.tray.store.get(id).map(|i| &i.payload) {
                    Some(Payload::Image { .. }) => self.png_file(id),
                    Some(p) => p.path().cloned(),
                    None => None,
                };
                match path {
                    Some(p) => dnd::open(&p),
                    None => self.tray_cmd(TrayCmd::Copy(id)),
                }
            }
            TrayCmd::Menu(id) => self.item_menu(id),
            TrayCmd::DragOut(ids) => {
                let Some(obj) = self.data_object(&ids, false) else { return };
                unsafe {
                    let _ = ReleaseCapture();
                }
                let effect = dnd::drag_out(self.hwnd, &obj);
                // A move takes the file away; the next tick marks it missing.
                if effect == DROPEFFECT_MOVE {
                    for id in ids {
                        if let Some(it) = self.tray.store.get_mut(id) {
                            if it.payload.path().is_some_and(|p| !p.exists()) {
                                it.missing = true;
                            }
                        }
                    }
                }
                self.dirty[G_OPEN] = ALL;
                self.render();
            }
        }
    }

    /// Builds the drag/clipboard payload for some items.
    /// `clipboard`: a single image goes as bitmap data (pastes anywhere);
    /// for dragging it goes as a PNG file (drops anywhere).
    fn data_object(&mut self, ids: &[u64], clipboard: bool) -> Option<windows::Win32::System::Com::IDataObject> {
        let items: Vec<(u64, Payload, bool)> = ids
            .iter()
            .filter_map(|id| self.tray.store.get(*id).map(|i| (i.id, i.payload.clone(), i.missing)))
            .filter(|(_, _, missing)| !missing)
            .collect();
        if let [(_, Payload::Text(s), _)] = items.as_slice() {
            return dnd::text_object(s).ok();
        }
        if let (true, [(_, Payload::Image { png }, _)]) = (clipboard, items.as_slice()) {
            return dnd::image_object(png).ok();
        }
        let mut paths = Vec::new();
        for (id, p, _) in &items {
            match p {
                Payload::File { path, .. } | Payload::Owned { path } => paths.push(path.clone()),
                Payload::Image { .. } => {
                    if let Some(f) = self.png_file(*id) {
                        paths.push(f);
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

    fn item_menu(&mut self, id: u64) {
        let Some(it) = self.tray.store.get(id) else { return };
        let is_file = it.payload.path().is_some();
        let missing = it.missing;
        let pinned = it.pinned;
        let copy_label = match &it.payload {
            Payload::Text(_) => "Copy text",
            Payload::Image { .. } => "Copy image",
            _ => "Copy",
        };
        const OPEN: u32 = 1;
        const REVEAL: u32 = 2;
        const COPY: u32 = 3;
        const COPY_PATH: u32 = 4;
        const PIN: u32 = 5;
        const REMOVE: u32 = 6;
        let mut items = vec![(OPEN, "Open", !missing)];
        if is_file {
            items.push((REVEAL, "Reveal in Explorer", !missing));
        }
        items.push((COPY, copy_label, !missing));
        if is_file {
            items.push((COPY_PATH, "Copy path", true));
        }
        items.push((0, "", true));
        items.push((PIN, if pinned { "Unpin" } else { "Pin" }, true));
        items.push((REMOVE, "Remove", true));
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        match tray::popup(self.hwnd, pt, &items) {
            OPEN => self.tray_cmd(TrayCmd::Open(id)),
            REVEAL => {
                if let Some(p) = self.tray.store.get(id).and_then(|i| i.payload.path().cloned()) {
                    dnd::reveal(&p);
                }
            }
            COPY => self.tray_cmd(TrayCmd::Copy(id)),
            COPY_PATH => {
                if let Some(p) = self.tray.store.get(id).and_then(|i| i.payload.path().cloned()) {
                    if let Ok(o) = dnd::text_object(&p.to_string_lossy()) {
                        dnd::set_clipboard(&o);
                    }
                }
            }
            PIN => self.tray_cmd(TrayCmd::Pin(id)),
            REMOVE => self.tray_cmd(TrayCmd::Remove(id)),
            _ => {}
        }
    }

    fn on_drag(&mut self, what: usize) {
        match what {
            DRAG_ENTER => {
                self.tray.drop_target = true;
                self.switch_view(OpenKind::Tray);
                self.dirty[G_OPEN] = ALL;
                self.input(Input::DragEnter);
                self.update_header();
            }
            DRAG_DROP => {
                self.tray.drop_target = false;
                self.dirty[G_OPEN] = ALL;
                let items = dnd::take_dropped();
                self.hold(items);
                self.input(Input::Drop);
            }
            _ => {
                self.tray.drop_target = false;
                self.dirty[G_OPEN] = ALL;
                self.input(Input::DragLeave);
            }
        }
        self.sync();
    }

    // ---- timers --------------------------------------------------------------

    /// Arms or disarms the view tick and the audio meter to match what's visible.
    fn update_timers(&mut self) {
        let open = self.machine.mode().is_open();
        let want = if open { self.open_view().tick_ms() } else { None };
        if want != self.view_tick {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_VIEW);
                if let Some(ms) = want {
                    SetTimer(Some(self.hwnd), TIMER_VIEW, ms, None);
                }
            }
            self.view_tick = want;
        }
        // A resting pill animates on the vsync-paced frame loop, only while
        // something on it moves (the loop stops itself after).
        if self.pill_animating() {
            self.start_frames();
        }
        // Beats drive the player's bars when open and the capsule's when closed.
        let capsule_bars = self.compact_kind == CompactKind::Capsule
            && (self.capsule.right == Glyph::Bars || matches!(self.capsule.left, Glyph::ArtBars(_)));
        let meter_on = self.player.snap.playing
            && !self.player.showing_devices()
            && if open { self.open_kind == OpenKind::Music } else { capsule_bars };
        if meter_on && self.meter.is_none() {
            self.meter = audio::meter();
            if self.meter.is_some() {
                unsafe { SetTimer(Some(self.hwnd), TIMER_METER, METER_MS, None) };
            }
        } else if !meter_on && self.meter.is_some() {
            self.meter = None;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_METER);
            }
            if let Some(r) = &self.renderer {
                let _ = r.bar_levels(G_OPEN, &[0.25; 4]);
                let _ = r.bars_dance(G_COMPACT);
                let _ = r.commit();
            }
        }
    }

    fn meter_tick(&mut self) {
        let Some(m) = &self.meter else { return };
        let pk = audio::peak(m).sqrt(); // perceptual-ish curve
        self.meter_level = if pk > self.meter_level { pk } else { self.meter_level * 0.82 + pk * 0.18 };
        self.meter_t += METER_MS as f32 / 1000.0;
        let t = self.meter_t;
        let l = self.meter_level;
        let mut levels = [0.0f32; 4];
        for (i, v) in levels.iter_mut().enumerate() {
            let f = [7.1, 9.7, 8.3, 11.3][i];
            let wobble = 0.6 + 0.4 * (t * f + i as f32 * 1.7).sin();
            *v = 0.18 + l * 1.1 * wobble;
        }
        if let Some(r) = &self.renderer {
            let _ = r.bar_levels(G_OPEN, &levels);
            let _ = r.bar_levels(G_COMPACT, &levels);
            if !self.frames_on {
                let _ = r.commit();
            }
        }
    }

    // ---- view input ----------------------------------------------------------

    /// Client pixel position → open-area logical coordinates (header included).
    fn open_point(&self, lp: LPARAM) -> (f32, f32) {
        let x = (lp.0 & 0xFFFF) as i16 as f32;
        let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32;
        let s = self.placement.scale;
        let (vw, _) = self.open_size();
        let vx = (self.placement.w / 2) as f32 - vw * s * 0.5;
        ((x - vx) / s, y / s)
    }

    fn tab_at(&self, x: f32, y: f32) -> Option<OpenKind> {
        let (_, vh) = self.open_view().size();
        if !self.tabs_open || y < vh + 6.0 || y > vh + 36.0 {
            return None;
        }
        self.tab_rects.iter().find(|(_, tx, tw)| x >= *tx && x < tx + tw).map(|(k, _, _)| *k)
    }

    fn view_mouse(&mut self, ev: Mouse, lp: LPARAM) -> bool {
        if !self.machine.mode().is_open() {
            // Alert pills have buttons even while the notch is at rest.
            if self.machine.mode() == Mode::Compact && self.compact_kind == CompactKind::Alert {
                let x = (lp.0 & 0xFFFF) as i16 as f32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32;
                let s = self.placement.scale;
                let (cw, _) = self.alert_view.size();
                let vx = (self.placement.w / 2) as f32 - cw * s * 0.5;
                let resp = self.alert_view.mouse(ev, (x - vx) / s, y / s);
                let handled = resp.handled;
                self.apply_resp_to(resp, G_COMPACT);
                return handled;
            }
            return false;
        }
        let (x, y) = self.open_point(lp);
        // The handle and the tab row below the view are ours, not the view's.
        let (vw, vh) = self.open_view().size();
        let on_handle = self.header_on && !self.tabs_open && y >= vh - HANDLE_H - 4.0 && (x - vw * 0.5).abs() < 44.0;
        if on_handle != self.handle_hover {
            self.handle_hover = on_handle;
            self.dirty[G_OPEN] |= self.header_bit();
        }
        if on_handle && ev != Mouse::Leave {
            // Hovering the handle slides the tab row out on the spring.
            self.tabs_open = true;
            self.handle_hover = false;
            self.dirty[G_OPEN] |= self.header_bit();
            self.retarget();
            return false;
        }
        if self.header_on && self.tabs_open && y >= vh && ev != Mouse::Leave {
            let tab = self.tab_at(x, y);
            if tab != self.tab_hover {
                self.tab_hover = tab;
                self.dirty[G_OPEN] |= self.header_bit();
                if !self.frames_on {
                    self.render();
                }
            }
            self.hand = tab.is_some();
            let leave = self.open_view_mut().mouse(Mouse::Leave, -1.0, -1.0);
            self.apply_resp(Resp { hand: tab.is_some(), ..leave });
            if ev == Mouse::Up {
                if let Some(k) = tab {
                    self.switch_view(k);
                    self.player.show_devices(None);
                    self.controls.close_settings();
                    self.retarget();
                    self.update_timers();
                }
            }
            return tab.is_some() && matches!(ev, Mouse::Down | Mouse::Up | Mouse::DoubleClick);
        }
        if self.tab_hover.take().is_some() {
            self.dirty[G_OPEN] |= self.header_bit();
        }
        let resp = self.open_view_mut().mouse(ev, x, y);
        let handled = resp.handled;
        self.apply_resp(resp);
        handled
    }

    fn apply_resp(&mut self, resp: Resp) {
        self.apply_resp_to(resp, G_OPEN);
    }

    fn apply_resp_to(&mut self, resp: Resp, g: Group) {
        unsafe {
            match resp.capture {
                Some(true) => {
                    SetCapture(self.hwnd);
                }
                Some(false) => {
                    let _ = ReleaseCapture();
                }
                None => {}
            }
        }
        self.hand = resp.hand;
        self.dirty[g] |= resp.redraw;
        let mut relayout = resp.relayout;
        if let Some(a) = resp.action {
            relayout |= self.do_action(a);
        }
        if relayout {
            self.dirty[G_OPEN] = ALL;
            self.retarget();
        } else if self.dirty[g] != 0 && !self.frames_on {
            self.render();
        }
        self.update_timers();
    }

    /// Returns true if the open view's layout changed.
    fn do_action(&mut self, a: Action) -> bool {
        match a {
            Action::Media(cmd) => {
                if let Some(m) = &self.media {
                    m.send(cmd);
                }
                false
            }
            Action::OpenDevices => {
                self.player.show_devices(Some(audio::render_devices()));
                true
            }
            Action::SetOutput(id) => {
                if !audio::set_default(&id) {
                    crate::log!("could not switch output device");
                }
                self.meter = None; // re-acquire on the new default device
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_METER);
                }
                false
            }
            Action::Volume(d) => {
                if let Some(level) = audio::volume_step(d) {
                    self.player.flash_volume(level);
                    self.dirty[G_OPEN] |= ALL;
                }
                false
            }
            Action::Tray(cmd) => {
                self.tray_cmd(cmd);
                false
            }
            Action::Control(cmd) => {
                self.control(cmd);
                false
            }
            Action::Connector(cmd) => {
                self.connector_action(cmd);
                false
            }
            Action::Claude(crate::ui::views::claude::ClaudeCmd::TogglePin) => {
                // Remembered across restarts; the config reload sees no change.
                let pinned = self.claude_view.pinned;
                self.cfg.claude_pin = pinned;
                Config::save_value("claude", "pin", if pinned { "true" } else { "false" });
                self.sync();
                false
            }
            Action::Alert(key, act) => {
                if self.share_action(act) {
                    return false;
                }
                match act {
                    AlertAction::BatterySaver => sys::open_uri("ms-settings:batterysaver"),
                    AlertAction::PrivacySettings => sys::open_uri(if key == AlertKey::Camera {
                        "ms-settings:privacy-webcam"
                    } else {
                        "ms-settings:privacy-microphone"
                    }),
                    AlertAction::Dismiss => {}
                    // Handled by `share_action` above.
                    AlertAction::ShareAccept | AlertAction::ShareDecline | AlertAction::ShareCancel | AlertAction::ShareShow | AlertAction::ShareCopy | AlertAction::ShareOpen | AlertAction::ShareMore => {}
                }
                self.dismiss_alert(key);
                false
            }
        }
    }

    // ---- frames -------------------------------------------------------------

    fn start_frames(&mut self) {
        if self.frames_on {
            return;
        }
        self.frames_on = true;
        self.shape_clean = false;
        self.last_tick = sys::vblank().map(|(_, t)| t).unwrap_or_else(sys::qpc);
        self.last_refresh = 0;
        // Tick at twice the refresh rate; `tick` commits once per refresh.
        let period = (self.frame_period / 2).max(3);
        let due = -10_000i64;
        unsafe {
            let _ = SetWaitableTimer(self.frame_timer, &due, period as i32, None, None, false);
        }
    }

    fn stop_frames(&mut self) {
        if self.frames_on {
            self.frames_on = false;
            unsafe {
                let _ = CancelWaitableTimer(self.frame_timer);
            }
        }
    }

    fn tick(&mut self) {
        let now = sys::qpc();
        // Step to the time of the frame DWM shows next, once per refresh, so
        // motion is even regardless of timer jitter.
        let target = match sys::vblank() {
            Some((count, t)) => {
                if count == self.last_refresh {
                    return;
                }
                self.last_refresh = count;
                t
            }
            None => now,
        };
        let mut dt = (((target - self.last_tick) as f64 / self.freq) as f32).clamp(0.0, 0.05);
        // Debug builds: ISLET_SLOWMO=8 runs animations 8x slower for inspection.
        #[cfg(debug_assertions)]
        {
            if let Some(k) = std::env::var("ISLET_SLOWMO").ok().and_then(|v| v.parse::<f32>().ok()) {
                dt /= k.max(1.0);
            }
        }
        self.last_tick = target;
        self.anim.step(dt);
        self.lift.step(dt);
        if self.page_progress().is_some_and(|(k, _)| k >= 1.0) {
            self.page_anim = None;
        }
        // A moving pill is drawn on this same clock, once per refresh.
        let pill = self.pill_animating();
        if pill {
            self.dirty[G_COMPACT] |= self.alert_view.tick();
        }
        self.render();
        if !self.machine.mode().is_open() && !self.anim.settled() {
            let want_h = self.anim.h.pos.max(self.anim.target().1) * 1.06 + 24.0;
            if want_h + 18.0 < self.collapse_region_h {
                let want_w = self.anim.w.pos.max(self.anim.target().0) * 1.06 + 48.0;
                window::set_region(self.hwnd, &self.placement, (want_w, want_h), Some(self.zone()));
                self.collapse_region_h = want_h;
            }
        }
        let shape_done = self.anim.settled() && self.lift.settled() && self.page_anim.is_none() && !self.morphing;
        if shape_done {
            if !self.shape_clean {
                // One clean, effect-free frame so nothing stale survives the motion.
                if let Some(r) = self.renderer.as_mut() {
                    let _ = r.set_shape_blur(0.0);
                    let _ = r.set_group_blur(G_OPEN, 0.0);
                    let _ = r.set_group_blur(G_COMPACT, 0.0);
                    let _ = r.repaint_all();
                }
                self.settle_region();
                self.shape_clean = true;
            }
            // Keep ticking while the pill still moves; its last frame is drawn
            // by the tick that finds it settled.
            if !pill {
                self.stop_frames();
            }
        } else {
            self.shape_clean = false;
        }
    }

    /// A resting pill with something still moving on it.
    fn pill_animating(&self) -> bool {
        self.compact_kind == CompactKind::Alert && !self.machine.mode().is_open() && self.alert_view.tick_ms().is_some()
    }

    /// Shows the current frame. On a lost device, rebuilds it and retries once.
    fn render(&mut self) {
        if self.renderer.is_none() {
            return;
        }
        let res = self.render_inner();
        if res.is_ok() && self.morphing && !self.frames_on {
            self.start_frames();
        }
        if let Err(_e) = res {
            crate::log!("render failed ({_e:?}), recreating device");
            let p = self.placement;
            self.renderer = Renderer::new(self.hwnd, (p.w, p.h), p.scale).ok();
            if let Some(r) = self.renderer.as_mut() {
                self.glass_on = r.set_glass(self.cfg.glass).unwrap_or(false);
                self.player.glass = self.glass_on;
                self.canvas_view.glass = self.glass_on;
                let _ = r.set_body(self.tint_cur);
            }
            self.dirty = [ALL, ALL];
            if self.renderer.is_some() {
                let _ = self.render_inner();
            }
        }
    }

    fn render_inner(&mut self) -> Result<()> {
        // Content is rasterized only when it changed and can be seen.
        if self.dirty[G_OPEN] != 0 && self.machine.mode().is_open() {
            self.draw_group(G_OPEN)?;
        }
        if self.dirty[G_COMPACT] != 0 && self.compact_kind != CompactKind::None {
            self.draw_group(G_COMPACT)?;
        }
        self.compose()
    }

    /// Rasterizes the dirty layers of a group. Never called per animation frame.
    fn draw_group(&mut self, g: Group) -> Result<()> {
        let mask = self.dirty[g];
        let mut morph = std::mem::take(&mut self.morph_next[g]) && !self.reduce_motion;
        let morph_only = std::mem::replace(&mut self.morph_only[g], ALL);
        let hh = 0.0;
        let chrome = g == G_OPEN && self.header_on;
        let (tabs_open, handle_hover) = (self.tabs_open, self.handle_hover);
        let tabs = self.tabs();
        let tray_count = self.tray.store.len();
        let metered = self.meter.is_some();
        // A full draw can change the layer set (e.g. a long title turns on the
        // marquee once it's measured), so allow one follow-up pass.
        for _ in 0..2 {
            let App {
                renderer, text, home, player, tray, privacy_view, controls, claude_view, canvas_view, capsule, alert_view, open_kind, compact_kind, open_late,
                tab_rects, tab_hover, header_layer, ..
            } = self;
            let Some(r) = renderer.as_mut() else { return Ok(()) };
            let view: &mut dyn View = if g == G_OPEN {
                match open_kind {
                    OpenKind::Home => home,
                    OpenKind::Music => player,
                    OpenKind::Tray => tray,
                    OpenKind::Controls => controls,
                    OpenKind::Claude => claude_view,
                    OpenKind::Privacy => privacy_view,
                    OpenKind::Custom => canvas_view,
                }
            } else {
                match compact_kind {
                    CompactKind::Alert => alert_view,
                    _ => capsule,
                }
            };
            let (vw, _) = view.size();
            let origin = (-vw * 0.5, hh);
            let defs = view.layers();
            for (i, d) in defs.iter().enumerate() {
                if mask != ALL && mask & (1 << i.min(31)) == 0 {
                    continue;
                }
                r.draw_layer(g, i, origin, *d, morph && morph_only & (1 << i.min(31)) != 0, |dc, r| {
                    let mut cx = DrawCx { dc, r, text: &mut *text };
                    view.draw(&mut cx, i)
                })?;
                if let Some(m) = view.marquee(i) {
                    r.marquee(g, i, origin, *d, m.visible, m.distance, m.hold, m.speed)?;
                }
            }
            let mut count = defs.len();
            if chrome {
                let hl = defs.len();
                *header_layer = hl;
                if mask == ALL || mask & (1 << hl.min(31)) != 0 {
                    let (_, vh) = view.size();
                    let extra = if tabs_open { TABS_H } else { 0.0 };
                    let def = LayerDef::new(0.0, vh - HANDLE_H, vw, HANDLE_H + extra, false);
                    let cur = *open_kind;
                    let hover = *tab_hover;
                    let rects = &mut *tab_rects;
                    r.draw_layer(g, hl, (-vw * 0.5, 0.0), def, false, |dc, r| {
                        let mut cx = DrawCx { dc, r, text: &mut *text };
                        draw_chrome(&mut cx, vw, vh, tabs_open, handle_hover, &tabs, cur, hover, tray_count, rects)
                    })?;
                }
                count += 1;
            } else if g == G_OPEN {
                *header_layer = usize::MAX;
            }
            if mask == ALL {
                r.trim_layers(g, count);
                match view.bars() {
                    Some((n, rect)) => {
                        r.bars(g, n, origin, rect, view.bar_color())?;
                        if g == G_COMPACT && !metered {
                            r.bars_dance(g)?;
                        } else {
                            r.bar_levels(g, &[0.25; 4])?;
                        }
                    }
                    None => r.clear_bars(g),
                }
            }
            if g == G_OPEN {
                *open_late = defs.iter().map(|d| d.late).collect();
                if chrome {
                    open_late.push(false);
                }
            }
            if mask == ALL && view.layers() != defs {
                // The follow-up pass redraws in place; the morph already started.
                morph = false;
                continue;
            }
            break;
        }
        self.dirty[g] = 0;
        Ok(())
    }

    /// Per-frame work: a few composition properties and a commit.
    fn compose(&mut self) -> Result<()> {
        let (w, h) = self.anim.size();
        let open = self.machine.mode().is_open();
        let (_, vh) = if open {
            let sz = self.open_size();
            self.open_size_last = sz;
            sz
        } else {
            self.open_size_last
        };
        let (cw, ch) = self.compact_size;
        let (iw, ih) = (self.cfg.idle_width, self.cfg.idle_height);
        let late = self.open_late.clone();
        let motion = !self.reduce_motion && !self.anim.settled();
        let page = self.page_progress();
        let speed = self.anim.speed();
        // Shared elements between the music capsule and the player: where the
        // capsule shows its art and bars, so they can travel to the player's.
        let music_open = self.open_kind == OpenKind::Music && self.player.snap.active && !self.player.showing_devices();
        let art = self.player.snap.art.clone();
        let in_capsule = self.compact_kind == CompactKind::Capsule;
        crate::log!("capsule kind={:?} left_art={} left_artbars={}", self.compact_kind, matches!(self.capsule.left, Glyph::Art(_)), matches!(self.capsule.left, Glyph::ArtBars(_)));
        let cap_art = in_capsule && matches!(self.capsule.left, Glyph::Art(_) | Glyph::ArtBars(_));
        let cap_bars_x = if in_capsule && matches!(self.capsule.left, Glyph::ArtBars(_)) {
            Some(-cw * 0.5 + 14.0 + 22.0 + 11.0)
        } else if in_capsule && self.capsule.right == Glyph::Bars {
            Some(cw * 0.5 - 14.0 - 17.0)
        } else {
            None
        };
        let glass = self.glass_on;
        let lift = self.lift.pos.clamp(0.0, 1.0);
        let Some(r) = self.renderer.as_mut() else { return Ok(()) };
        r.set_shape(w, h)?;
        let p = (h - ih) / (vh - ih).max(1.0);
        // The open page fades in as the notch grows *past the resting shape*.
        // Measured from the idle capsule instead, a resting pill taller than it
        // (alerts, Quick Share) left the page faintly visible underneath it.
        let rest_h = if self.compact_kind == CompactKind::None { ih } else { ch.max(ih) };
        let po = if open || motion { (h - rest_h) / (vh - rest_h).max(1.0) } else { 0.0 };
        for (i, is_late) in late.iter().enumerate() {
            // Staggered: secondary layers start fading in further into the morph,
            // and dissolve slightly earlier while collapsing so the shrinking edge
            // doesn't sweep through bright text.
            let k = if *is_late { 0.15 } else { 0.0 };
            let (lo, hi) = if open { (0.12 + k, 0.70 + k) } else { (0.28 + k, 0.85 + k) };
            r.layer_opacity(G_OPEN, i, smoothstep(lo, hi, po))?;
        }
        // The album art travels: the capsule's small round cover moves and
        // grows into the player's cover (and back on collapse).
        let t = p.clamp(0.0, 1.0);
        let lerp = |a: f32, b: f32| a + (b - a) * t;
        let page_fade = page.map(|(k, _)| 1.0 - (1.0 - k).powi(3)).unwrap_or(1.0);
        if music_open && (open || motion) {
            let (sx, sy, ss, sr) = if cap_art { (-cw * 0.5 + 14.0, ih * 0.5 - 11.0, 22.0, 11.0) } else { (-11.0, ih * 0.5 - 11.0, 22.0, 11.0) };
            let (dx, dy, ds) = (-PAGE.0 * 0.5 + ART.0, ART.1, ART.2);
            // With no cover in the capsule to start from (or land in), it
            // blurs and fades into the centre instead of popping.
            let alpha = if cap_art { 1.0 } else { smoothstep(0.0, 0.45, t) };
            let blur = if !motion { 0.0 } else if cap_art { (1.0 - t) * 7.0 } else { (1.0 - t) * 12.0 };
            let _ = r.hero_art(art.as_ref(), ART.2, ART_RADIUS);
            let _ = r.hero_blur(blur);
            r.hero_place(lerp(sx, dx), lerp(sy, dy), lerp(ss, ds), lerp(sr, ART_RADIUS), alpha * page_fade)?;
        } else {
            let _ = r.hero_blur(0.0);
            r.hero_place(0.0, 0.0, 0.0, 0.0, 0.0)?;
        }
        // The visualizer travels the same way.
        if music_open {
            let (bx, by) = (-PAGE.0 * 0.5 + BARS[0], BARS[1]);
            let bh = (ih - 18.0).clamp(10.0, 16.0);
            // With no capsule bars to travel to, they drift to the centre and fade.
            let (tx, ty) = cap_bars_x.map(|x| (x, (ih - bh) * 0.5)).unwrap_or((-6.0, (ih - bh) * 0.5));
            r.bars_offset(G_OPEN, (tx - bx) * (1.0 - t), (ty - by) * (1.0 - t))?;
            // The capsule's own bars are showing at rest, so the travelling
            // ones appear only once the morph moves them off.
            let shown = if cap_bars_x.is_some() { smoothstep(0.0, 0.15, t) } else { smoothstep(0.1, 0.55, t) };
            let _ = r.bars_opacity(G_OPEN, if open || motion { shown } else { 0.0 });
        } else {
            let _ = r.bars_opacity(G_OPEN, 0.0);
        }
        // Page switch: the new page slides in from the side it came from,
        // fading up from a blur.
        let (page_alpha, page_dx, page_blur) = match page {
            Some((k, dir)) => {
                let e = 1.0 - (1.0 - k).powi(3);
                (e, (1.0 - e) * 28.0 * dir, (1.0 - e) * 9.0)
            }
            None => (1.0, 0.0, 0.0),
        };
        r.group_opacity(G_OPEN, page_alpha)?;
        r.group_offset(G_OPEN, page_dx)?;
        // Compact content shows once the capsule has widened, and leaves as soon as it grows taller.
        let wp = ((w - iw) / (cw - iw).max(1.0)).clamp(0.0, 1.0);
        // Starts appearing early in the widening, so the capsule grows into it.
        let a = if self.compact_kind == CompactKind::None && cw <= iw + 1.0 {
            0.0
        } else {
            smoothstep(0.2, 0.85, wp) * (1.0 - smoothstep(0.0, 14.0, h - ch))
        };
        r.group_opacity(G_COMPACT, a)?;
        // Only what is appearing blurs: it starts soft and sharpens as it
        // fades in. The outline and content already on screen stay sharp.
        // Blur is decoration: if the system can't do it, carry on sharp.
        // Light enough that text reads as soft rather than vanishing into the black.
        // Both ways: content blurs in as it appears and out as it leaves.
        // The open page arrives out of a strong blur and sharpens as it settles.
        let open_blur = if motion { (1.0 - smoothstep(0.05, 0.9, p)) * 13.0 } else { 0.0 };
        let compact_blur = if motion { (1.0 - a) * 11.0 } else { 0.0 };
        let _ = r.set_group_blur(G_OPEN, open_blur.max(page_blur));
        let _ = r.set_group_blur(G_COMPACT, compact_blur);
        // The notch itself smears with its speed while it grows, never more
        // than a fraction of its height (a big blur on a small shape turns it
        // see-through). Shrinking stays sharp: blurring a contracting notch
        // left it see-through with a rectangular ghost.
        let growing = self.anim.h.vel > 1.0 || self.anim.w.vel > 1.0;
        let shape_blur = if motion && growing && !glass { (speed / 140.0).min(6.0).min(h * 0.1) } else { 0.0 };
        let _ = r.set_shape_blur(shape_blur);
        r.layer_opacity(G_COMPACT, 0, 1.0)?;
        // Content that changed blurs from its old picture into its new one.
        // Auto-hide slides everything, ears included, above the top edge.
        r.set_lift(lift * (h + shape::EAR + 8.0))?;
        let morphing = r.step_morphs().unwrap_or(false);
        let res = r.commit();
        self.morphing = morphing;
        res
    }

    // ---- environment --------------------------------------------------------

    fn refresh_reduce_motion(&mut self) {
        self.reduce_motion = match self.cfg.reduce_motion {
            ReduceMotion::On => true,
            ReduceMotion::Off => false,
            ReduceMotion::System => !sys::system_animations_enabled(),
        };
    }

    fn reposition(&mut self) {
        let p = window::compute_placement(&self.cfg);
        self.frame_period = sys::frame_period_ms();
        window::apply_placement(self.hwnd, &p);
        if p != self.placement {
            let rescaled = p.scale != self.placement.scale;
            self.placement = p;
            if let Some(r) = self.renderer.as_mut() {
                if r.resize((p.w, p.h), p.scale).is_err() {
                    self.renderer = Renderer::new(self.hwnd, (p.w, p.h), p.scale).ok();
                    if let Some(r) = self.renderer.as_mut() {
                        let _ = r.set_body(self.tint_cur);
                    }
                }
            }
            if rescaled {
                if let Some(m) = &self.media {
                    m.send(media::Cmd::ArtSize(self.art_px()));
                }
            }
            self.dirty = [ALL, ALL];
            self.settle_region();
            self.render();
        }
    }

    fn register_hotkey(&self) {
        unsafe {
            let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_ID);
            if let Some(hk) = self.cfg.hotkey {
                let mods = HOT_KEY_MODIFIERS(hk.mods) | MOD_NOREPEAT;
                if RegisterHotKey(Some(self.hwnd), HOTKEY_ID, mods, hk.vk).is_err() {
                    crate::log!("hotkey already taken by another app");
                }
            }
        }
    }

    fn watch_config(&mut self) {
        let Some(dir) = Config::dir() else { return };
        let _ = std::fs::create_dir_all(&dir);
        let wdir = sys::wide(&dir.to_string_lossy());
        unsafe {
            if let Ok(h) = FindFirstChangeNotificationW(
                PCWSTR(wdir.as_ptr()),
                false,
                FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME,
            ) {
                self.cfg_watch = h;
            }
        }
    }

    fn on_config_signal(&mut self) {
        unsafe {
            let _ = FindNextChangeNotification(self.cfg_watch);
            // Editors write in bursts; settle for a moment before reading.
            SetTimer(Some(self.hwnd), TIMER_CONFIG, 150, None);
        }
    }

    fn reload_config(&mut self) {
        let cfg = match Config::load() {
            Ok(c) => c,
            Err(_e) => {
                crate::log!("config.toml: {_e} (keeping previous settings)");
                return;
            }
        };
        if cfg == self.cfg {
            return;
        }
        crate::log!("config reloaded");
        let old = std::mem::replace(&mut self.cfg, cfg);
        if old.hotkey != self.cfg.hotkey {
            self.register_hotkey();
        }
        if old.autostart != self.cfg.autostart {
            sys::set_autostart(self.cfg.autostart);
        }
        if (old.claude_session_limit, old.claude_weekly_limit, old.claude_live) != (self.cfg.claude_session_limit, self.cfg.claude_weekly_limit, self.cfg.claude_live) {
            self.claude = None;
        }
        if (old.battery_low, old.battery_critical) != (self.cfg.battery_low, self.cfg.battery_critical) {
            self.batt = None; // re-created with the new thresholds below
        }
        self.dirty = [ALL, ALL];
        self.machine.set_hover_expands(self.cfg.expand_trigger == Trigger::Hover);
        self.refresh_reduce_motion();
        self.reposition();
        self.apply_features();
        self.retarget();
    }

    fn set_paused(&mut self, paused: bool) {
        if paused {
            self.input(Input::Collapse);
        }
        self.paused = paused;
        unsafe {
            let _ = ShowWindow(self.hwnd, if paused { SW_HIDE } else { SW_SHOWNOACTIVATE });
        }
        self.update_eyes();
    }

    fn show_menu(&mut self, pt: POINT) {
        match tray::show_menu(self.hwnd, pt, self.paused, self.cfg.auto_hide, self.cfg.hide_fullscreen) {
            tray::CMD_SETTINGS => {
                if self.paused {
                    self.set_paused(false);
                }
                self.input(Input::Expand);
                self.switch_view(OpenKind::Controls);
                self.refresh_controls();
                self.controls.open_islet_settings();
                self.dirty[G_OPEN] = ALL;
                self.sync();
                self.retarget();
            }
            tray::CMD_PAUSE => self.set_paused(!self.paused),
            tray::CMD_AUTO_HIDE => {
                self.cfg.auto_hide = !self.cfg.auto_hide;
                Config::save_value("behavior", "auto_hide", if self.cfg.auto_hide { "true" } else { "false" });
                self.update_tuck();
            }
            tray::CMD_HIDE_FULLSCREEN => {
                self.cfg.hide_fullscreen = !self.cfg.hide_fullscreen;
                Config::save_value("behavior", "hide_in_fullscreen", if self.cfg.hide_fullscreen { "true" } else { "false" });
                if self.cfg.hide_fullscreen {
                    self.check_fullscreen();
                } else {
                    self.set_fullscreen(false);
                }
            }
            tray::CMD_QUIT => unsafe {
                let _ = DestroyWindow(self.hwnd);
            },
            _ => {}
        }
    }

    // ---- googly eyes ------------------------------------------------------------

    /// The pointer hook runs only while the eyes are on screen.
    fn update_eyes(&mut self) {
        let want = self.compact_kind == CompactKind::Capsule
            && self.capsule.eyes_at().is_some()
            && !self.machine.mode().is_open()
            && !self.fullscreen
            && !self.paused;
        if want && self.eyes_hook.is_none() {
            EYES_TARGET.store(self.hwnd.0 as isize, Ordering::Relaxed);
            EYES_PT.store(i64::MIN, Ordering::Relaxed);
            unsafe {
                let inst = GetModuleHandleW(None).ok();
                self.eyes_hook = SetWindowsHookExW(WH_MOUSE_LL, Some(eyes_hook), inst.map(|m| m.into()), 0).ok();
            }
            self.look();
        } else if !want {
            if let Some(h) = self.eyes_hook.take() {
                unsafe {
                    let _ = UnhookWindowsHookEx(h);
                }
            }
        }
    }

    /// Points the pupils at the cursor; redraws only if they moved.
    fn look(&mut self) {
        let Some((ex, ey)) = self.capsule.eyes_at() else { return };
        let packed = EYES_PT.load(Ordering::Relaxed);
        let pt = if packed == i64::MIN {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            pt
        } else {
            POINT { x: (packed >> 32) as i32, y: packed as i32 }
        };
        let p = &self.placement;
        let (cw, _) = self.capsule.size();
        // The capsule is centred at the top of the canvas.
        let sx = p.x as f32 + p.w as f32 * 0.5 + (ex - cw * 0.5) * p.scale;
        let sy = p.y as f32 + ey * p.scale;
        let (dx, dy) = (pt.x as f32 - sx, pt.y as f32 - sy);
        let dist = (dx * dx + dy * dy).sqrt().max(1.0);
        // Full reach from about 120 px away; nearer, the pupils ease to the middle.
        let reach = (dist / (120.0 * p.scale)).min(1.0);
        let g = (dx / dist * reach, dy / dist * reach);
        let old = self.capsule.gaze;
        if (g.0 - old.0).abs() + (g.1 - old.1).abs() > 0.04 {
            self.capsule.gaze = g;
            self.redraw_capsule();
        }
    }

    fn blink_tick(&mut self) {
        let t = self.blink_t0.map(|t| t.elapsed().as_secs_f32() / BLINK_SECS).unwrap_or(1.0);
        // Shut and open again: a quick triangle.
        self.capsule.blink = if t < 1.0 { 1.0 - (t * 2.0 - 1.0).abs() } else { 0.0 };
        if t >= 1.0 {
            self.blink_t0 = None;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_BLINK);
            }
        }
        self.redraw_capsule();
    }

    fn redraw_capsule(&mut self) {
        if self.compact_kind == CompactKind::Capsule {
            self.dirty[G_COMPACT] = ALL;
            if !self.frames_on {
                self.render();
            }
        }
    }

    // ---- outside-click detection while open ---------------------------------

    fn install_hook(&mut self) {
        if self.hook.is_some() {
            return;
        }
        HOOK_TARGET.store(self.hwnd.0 as isize, Ordering::Relaxed);
        unsafe {
            let inst = GetModuleHandleW(None).ok();
            self.hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), inst.map(|m| m.into()), 0).ok();
        }
    }

    fn remove_hook(&mut self) {
        if let Some(h) = self.hook.take() {
            unsafe {
                let _ = UnhookWindowsHookEx(h);
            }
        }
    }

    // ---- window procedure ---------------------------------------------------

    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_MOUSEMOVE => {
                if !self.tracking {
                    self.tracking = true;
                    unsafe {
                        let _ = RegisterHotKey(Some(self.hwnd), KEY_PREV, MOD_NOREPEAT, 0x25);
                        let _ = RegisterHotKey(Some(self.hwnd), KEY_NEXT, MOD_NOREPEAT, 0x27);
                    }
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                    }
                    if !self.suppress_hover_until.is_some_and(|t| std::time::Instant::now() < t) {
                        self.input(Input::PointerEnter);
                    }
                    self.update_tuck();
                }
                self.view_mouse(Mouse::Move, lp);
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                unsafe {
                    let _ = UnregisterHotKey(Some(self.hwnd), KEY_PREV);
                    let _ = UnregisterHotKey(Some(self.hwnd), KEY_NEXT);
                }
                self.view_mouse(Mouse::Leave, lp);
                if self.tab_hover.take().is_some() {
                    self.dirty[G_OPEN] |= self.header_bit();
                    if !self.frames_on {
                        self.render();
                    }
                }
                self.hand = false;
                self.input(Input::PointerLeave);
                self.update_tuck();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                self.down_handled = self.view_mouse(Mouse::Down, lp);
                Some(LRESULT(0))
            }
            WM_LBUTTONDBLCLK => {
                self.down_handled = self.view_mouse(Mouse::DoubleClick, lp);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let handled = self.view_mouse(Mouse::Up, lp) || self.down_handled;
                self.down_handled = false;
                if !handled {
                    self.input(Input::Click);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                if self.machine.mode().is_open() {
                    let delta = ((wp.0 >> 16) & 0xFFFF) as i16;
                    if delta != 0 && self.open_kind == OpenKind::Controls && self.controls.in_settings() {
                        let resp = self.controls.wheel(delta as f32 / 120.0);
                        self.apply_resp(resp);
                        return Some(LRESULT(0));
                    }
                    let now = sys::qpc();
                    if delta != 0 && (now - self.last_wheel_switch) as f64 / self.freq > 0.35 {
                        self.last_wheel_switch = now;
                        self.switch_page(if delta < 0 { 1 } else { -1 });
                    }
                }
                Some(LRESULT(0))
            }
            WM_SETCURSOR => {
                if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                    unsafe {
                        if let Ok(c) = LoadCursorW(None, if self.hand { IDC_HAND } else { IDC_ARROW }) {
                            SetCursor(Some(c));
                        }
                    }
                    return Some(LRESULT(1));
                }
                None
            }
            WM_RBUTTONUP => {
                if self.view_mouse(Mouse::RightUp, lp) {
                } else if self.machine.mode().is_open() {
                    self.switch_page(1);
                } else {
                    let mut pt = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut pt);
                    }
                    self.show_menu(pt);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_TIMER => {
                let id = wp.0;
                match id {
                    TIMER_HOVER | TIMER_COLLAPSE | TIMER_CONFIG | TIMER_TRAY | TIMER_ALERT | TIMER_FULLSCREEN | TIMER_OFFLINE | TIMER_BRIGHTNESS | TIMER_OSD_SWEEP => unsafe {
                        let _ = KillTimer(Some(self.hwnd), id);
                    },
                    _ => {}
                }
                match id {
                    TIMER_HOVER => self.input(Input::HoverDwell),
                    TIMER_COLLAPSE => self.input(Input::CollapseTimeout),
                    TIMER_CONFIG => self.reload_config(),
                    TIMER_METER => self.meter_tick(),
                    TIMER_TINT => self.tint_tick(),
                    TIMER_BLINK => self.blink_tick(),
                    TIMER_LOOK => {
                        unsafe {
                            let _ = KillTimer(Some(self.hwnd), TIMER_LOOK);
                        }
                        self.look();
                    }
                    TIMER_TRAY => self.expire_tray(),
                    TIMER_FULLSCREEN => {
                        let fs = self.cfg.hide_fullscreen && game_mode::fullscreen_on(self.hwnd);
                        self.set_fullscreen(fs);
                    }
                    TIMER_BRIGHTNESS => self.brightness_settled(),
                    TIMER_OSD_SWEEP => {
                        if let Some(o) = &self.osd {
                            o.suppress_now();
                        }
                    }
                    TIMER_OFFLINE => {
                        self.offline_shown = true;
                        self.show_network(false);
                    }
                    TIMER_ALERT => {
                        if let Some(k) = self.shown_alert {
                            self.dismiss_alert(k);
                        }
                    }
                    TIMER_VIEW => {
                        if self.machine.mode().is_open() {
                            let m = self.open_view_mut().tick();
                            if m != 0 {
                                self.dirty[G_OPEN] |= m;
                                if !self.frames_on {
                                    self.render();
                                }
                            }
                        }
                        self.update_timers();
                    }
                    TIMER_CLOCK => {
                        if self.home.update_clock() && self.open_kind == OpenKind::Home {
                            self.dirty[G_OPEN] = ALL;
                            if !self.frames_on {
                                self.render();
                            }
                        }
                        unsafe { SetTimer(Some(self.hwnd), TIMER_CLOCK, sys::ms_to_next_minute(), None) };
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_APP_SYSWATCH => {
                self.on_syswatch(wp.0, lp.0);
                Some(LRESULT(0))
            }
            WM_INPUT => {
                if let Some(on) = syswatch::caps_lock_in(lp) {
                    if self.cfg.alerts.caps_lock {
                        self.show_caps(on);
                    }
                }
                // DefWindowProc frees the raw input buffer.
                None
            }
            WM_APP_EYES => {
                if self.eyes_hook.is_some() {
                    if wp.0 == EYES_BLINK && self.blink_t0.is_none() {
                        self.blink_t0 = Some(std::time::Instant::now());
                        unsafe { SetTimer(Some(self.hwnd), TIMER_BLINK, 16, None) };
                    }
                    self.look();
                    unsafe { SetTimer(Some(self.hwnd), TIMER_LOOK, EYES_MS * 3, None) };
                }
                Some(LRESULT(0))
            }
            WM_APP_MEDIA => {
                if let Some(snap) = self.media.as_ref().map(|m| m.snapshot()) {
                    self.on_media(snap);
                }
                Some(LRESULT(0))
            }
            WM_POWERBROADCAST => {
                match wp.0 as u32 {
                    // PBT_POWERSETTINGCHANGE: brightness, or a battery setting.
                    0x8013 => match unsafe { syswatch::display_note(lp) } {
                        Some(syswatch::DisplayNote::Brightness(pct)) => self.on_brightness(pct),
                        Some(syswatch::DisplayNote::State) => self.display_state_at = Some(std::time::Instant::now()),
                        None => self.on_power(),
                    },
                    // PBT_APMPOWERSTATUSCHANGE
                    0x000A => self.on_power(),
                    // PBT_APMRESUMEAUTOMATIC: re-sync everything after sleep.
                    0x0012 => {
                        if let Some(m) = &self.media {
                            m.send(media::Cmd::Sessions);
                        }
                        self.on_power();
                        self.on_privacy(false);
                        self.check_fullscreen();
                    }
                    _ => {}
                }
                Some(LRESULT(1))
            }
            game_mode::WM_APP_APPBAR => {
                // ABN_FULLSCREENAPP
                if wp.0 == 2 {
                    self.check_fullscreen();
                }
                Some(LRESULT(0))
            }
            game_mode::WM_APP_FOREGROUND => {
                window::raise(self.hwnd);
                self.check_fullscreen();
                Some(LRESULT(0))
            }
            WM_APP_SHARE => {
                self.on_share_events();
                Some(LRESULT(0))
            }
            WM_APP_CONNECTOR => {
                self.on_connector_events();
                Some(LRESULT(0))
            }
            WM_APP_CLAUDE => {
                if let Some(c) = &self.claude {
                    self.claude_view.usage = c.usage();
                    if self.open_kind == OpenKind::Claude {
                        self.morph_next[G_OPEN] = true;
                    }
                    if self.open_kind == OpenKind::Claude {
                        self.dirty[G_OPEN] = ALL;
                    }
                    self.sync();
                }
                Some(LRESULT(0))
            }
            WM_APP_RADIOS => {
                if let Some(r) = sysact::take_radios() {
                    self.controls.radios = r;
                    if self.open_kind == OpenKind::Controls && !self.controls.in_settings() {
                        self.dirty[G_OPEN] |= 2;
                        if !self.frames_on {
                            self.render();
                        }
                    }
                }
                Some(LRESULT(0))
            }
            WM_APP_DRAG => {
                self.on_drag(wp.0);
                Some(LRESULT(0))
            }
            WM_HOTKEY => {
                match wp.0 as i32 {
                    KEY_PREV => self.switch_page(-1),
                    KEY_NEXT => self.switch_page(1),
                    _ => self.input(Input::Toggle),
                }
                Some(LRESULT(0))
            }
            tray::WM_TRAY => {
                let event = (lp.0 & 0xFFFF) as u32;
                match event {
                    WM_CONTEXTMENU | WM_RBUTTONUP => {
                        let pt = POINT { x: (wp.0 & 0xFFFF) as i16 as i32, y: ((wp.0 >> 16) & 0xFFFF) as i16 as i32 };
                        self.show_menu(pt);
                    }
                    // NIN_SELECT / NIN_KEYSELECT
                    0x400 | 0x401 => {
                        if self.paused {
                            self.set_paused(false);
                        } else {
                            self.input(Input::Toggle);
                        }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_APP_CLICK_OUTSIDE => {
                self.input(Input::ClickOutside);
                Some(LRESULT(0))
            }
            WM_APP_REMOTE => {
                match wp.0 {
                    remote::TOGGLE => self.input(Input::Toggle),
                    remote::EXPAND => self.input(Input::Expand),
                    remote::COLLAPSE => self.input(Input::Collapse),
                    remote::HOLD_CLIPBOARD => self.tray_cmd(TrayCmd::HoldClipboard),
                    #[cfg(debug_assertions)]
                    remote::DEMO_CHARGING | remote::DEMO_LOW | remote::DEMO_CAMERA | remote::DEMO_VOLUME | remote::DEMO_CAPS | remote::DEMO_OUTPUT | remote::DEMO_OFFLINE => self.demo(wp.0),
                    // Debug: preview the album tint without music (an amber cover).
                    #[cfg(debug_assertions)]
                    remote::DEMO_TINT => self.fade_tint(tint::body(color::ACCENT)),
                    remote::OPEN_TRAY | remote::OPEN_CONTROLS | remote::OPEN_CLAUDE | remote::OPEN_CUSTOM => {
                        self.input(Input::Expand);
                        self.switch_view(match wp.0 {
                            remote::OPEN_TRAY => OpenKind::Tray,
                            remote::OPEN_CLAUDE => OpenKind::Claude,
                            remote::OPEN_CUSTOM => OpenKind::Custom,
                            _ => OpenKind::Controls,
                        });
                        self.player.show_devices(None);
                        self.controls.close_settings();
                        self.sync();
                        self.retarget();
                    }
                    remote::QUIT => unsafe {
                        let _ = DestroyWindow(self.hwnd);
                    },
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                self.reposition();
                Some(LRESULT(0))
            }
            WM_SETTINGCHANGE => {
                self.refresh_reduce_motion();
                self.reposition();
                None
            }
            WM_PAINT => {
                unsafe {
                    let _ = ValidateRect(Some(self.hwnd), None);
                }
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_DESTROY => {
                self.remove_hook();
                self.connectors = None;
                if let Some(h) = self.eyes_hook.take() {
                    unsafe {
                        let _ = UnhookWindowsHookEx(h);
                    }
                }
                self.meter = None;
                self.media = None;
                self.fs_watch = None;
                self.batt = None;
                self.priv_watch = None;
                self.audio_watch = None;
                self.bright_watch = None;
                self.key_watch = None;
                self.net_watch = None;
                if self.drop_target.take().is_some() {
                    unsafe {
                        let _ = RevokeDragDrop(self.hwnd);
                    }
                }
                for it in self.tray.store.clear() {
                    self.cleanup(it);
                }
                dnd::clean_tray_dir();
                self.tray_icon = None;
                unsafe { PostQuitMessage(0) };
                Some(LRESULT(0))
            }
            m if m == self.taskbar_created && m != 0 => {
                if let Some(t) = self.tray_icon.as_mut() {
                    t.add();
                }
                self.reposition();
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

/// Below the open view: a grab handle, or (slid out) a centred row of tab
/// pills, the current one filled.
#[allow(clippy::too_many_arguments)]
fn draw_chrome(
    cx: &mut DrawCx,
    vw: f32,
    vh: f32,
    open: bool,
    handle_hover: bool,
    tabs: &[OpenKind],
    cur: OpenKind,
    hover: Option<OpenKind>,
    tray_count: usize,
    rects: &mut Vec<(OpenKind, f32, f32)>,
) -> Result<()> {
    use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
    rects.clear();
    let b = &cx.r.brush;
    if !open {
        unsafe {
            b.SetColor(&color::with_alpha(color::TEXT, if handle_hover { 0.55 } else { 0.22 }));
            let r = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: vw * 0.5 - 16.0, top: vh - 9.0, right: vw * 0.5 + 16.0, bottom: vh - 5.0 },
                radiusX: 2.0,
                radiusY: 2.0,
            };
            cx.dc.FillRoundedRectangle(&r, b);
        }
        return Ok(());
    }
    let mut layouts = Vec::new();
    for &k in tabs {
        let label = match k {
            OpenKind::Tray if tray_count > 0 => format!("{} {}", k.label(), tray_count),
            _ => k.label().to_string(),
        };
        layouts.push(cx.text.layout(&label, Style::Body, 200.0)?);
    }
    let total: f32 = layouts.iter().map(|l| txt::width(l) + 26.0).sum::<f32>() + 6.0 * (tabs.len() as f32 - 1.0);
    let mut x = (vw - total) * 0.5;
    let (y, h) = (vh + 6.0, 28.0);
    for (&k, l) in tabs.iter().zip(layouts.iter()) {
        let w = txt::width(l) + 26.0;
        let selected = k == cur;
        unsafe {
            if selected || hover == Some(k) {
                b.SetColor(&if selected { color::SURFACE } else { color::with_alpha(color::SURFACE, 0.6) });
                let r = D2D1_ROUNDED_RECT {
                    rect: windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h },
                    radiusX: h * 0.5,
                    radiusY: h * 0.5,
                };
                cx.dc.FillRoundedRectangle(&r, b);
                if selected {
                    b.SetColor(&color::HAIRLINE);
                    let r2 = D2D1_ROUNDED_RECT {
                        rect: windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F { left: x + 0.5, top: y + 0.5, right: x + w - 0.5, bottom: y + h - 0.5 },
                        radiusX: h * 0.5,
                        radiusY: h * 0.5,
                    };
                    cx.dc.DrawRoundedRectangle(&r2, b, 1.0, None);
                }
            }
            b.SetColor(&if selected || hover == Some(k) { color::TEXT } else { color::TEXT_2 });
            cx.dc.DrawTextLayout(Vector2 { X: x + 13.0, Y: y + 6.5 }, l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        rects.push((k, x, w));
        x += w + 6.0;
    }
    Ok(())
}

impl App {
    /// Kernel objects the message loop waits on besides messages.
    fn wait_handles(&self) -> ([HANDLE; 6], usize) {
        let mut h = [HANDLE::default(); 6];
        let mut n = 0;
        h[n] = self.frame_timer;
        n += 1;
        if !self.cfg_watch.is_invalid() {
            h[n] = self.cfg_watch;
            n += 1;
        }
        if let Some(w) = &self.priv_watch {
            for e in w.handles().into_iter().take(h.len() - n) {
                h[n] = e;
                n += 1;
            }
        }
        (h, n)
    }

    fn on_handle(&mut self, i: usize, n: usize) {
        if i >= n {
            return;
        }
        let cfg = !self.cfg_watch.is_invalid();
        match i {
            0 => self.tick(),
            1 if cfg => self.on_config_signal(),
            _ => self.on_privacy(true),
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.remove_hook();
        unsafe {
            let _ = CloseHandle(self.frame_timer);
            if !self.cfg_watch.is_invalid() {
                let _ = FindCloseChangeNotification(self.cfg_watch);
            }
        }
    }
}

unsafe extern "system" fn mouse_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && matches!(wp.0 as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
        let info = &*(lp.0 as *const MSLLHOOKSTRUCT);
        let target = HWND(HOOK_TARGET.load(Ordering::Relaxed) as *mut _);
        if WindowFromPoint(info.pt) != target {
            let _ = PostMessageW(Some(target), WM_APP_CLICK_OUTSIDE, WPARAM(0), LPARAM(0));
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

/// Googly eyes: pointer moves (throttled) and clicks (a blink), posted to the
/// window. Installed only while the eyes are on screen.
unsafe extern "system" fn eyes_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let target = HWND(EYES_TARGET.load(Ordering::Relaxed) as *mut _);
        match wp.0 as u32 {
            WM_MOUSEMOVE => {
                let info = &*(lp.0 as *const MSLLHOOKSTRUCT);
                EYES_PT.store(((info.pt.x as i64) << 32) | (info.pt.y as u32 as i64), Ordering::Relaxed);
                let last = EYES_LAST_MS.load(Ordering::Relaxed);
                if info.time.wrapping_sub(last) >= EYES_MS {
                    EYES_LAST_MS.store(info.time, Ordering::Relaxed);
                    let _ = PostMessageW(Some(target), WM_APP_EYES, WPARAM(EYES_LOOK), LPARAM(0));
                }
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                let _ = PostMessageW(Some(target), WM_APP_EYES, WPARAM(EYES_BLINK), LPARAM(0));
            }
            _ => {}
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
    if !ptr.is_null() {
        if let Some(r) = (*ptr).handle(msg, wp, lp) {
            return r;
        }
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn parse_remote(args: &[String]) -> Option<usize> {
    args.iter().skip(1).find_map(|a| match a.as_str() {
        "--toggle" => Some(remote::TOGGLE),
        "--expand" => Some(remote::EXPAND),
        "--collapse" => Some(remote::COLLAPSE),
        "--quit" => Some(remote::QUIT),
        "--hold-clipboard" => Some(remote::HOLD_CLIPBOARD),
        "--tray" => Some(remote::OPEN_TRAY),
        "--controls" => Some(remote::OPEN_CONTROLS),
        "--claude" => Some(remote::OPEN_CLAUDE),
        "--custom" => Some(remote::OPEN_CUSTOM),
        "--demo-charging" => Some(remote::DEMO_CHARGING),
        "--demo-low" => Some(remote::DEMO_LOW),
        "--demo-camera" => Some(remote::DEMO_CAMERA),
        "--demo-volume" => Some(remote::DEMO_VOLUME),
        "--demo-caps" => Some(remote::DEMO_CAPS),
        "--demo-output" => Some(remote::DEMO_OUTPUT),
        "--demo-offline" => Some(remote::DEMO_OFFLINE),
        "--demo-tint" => Some(remote::DEMO_TINT),
        _ => None,
    })
}

pub fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--send") {
        if let Some(arg) = args.get(2) {
            let payload = if let Some(path) = arg.strip_prefix('@') {
                std::fs::read_to_string(path).map_err(|e| windows::core::Error::from(std::io::Error::other(e)))?
            } else if std::path::Path::new(arg).is_file() {
                std::fs::read_to_string(arg).map_err(|e| windows::core::Error::from(std::io::Error::other(e)))?
            } else {
                arg.clone()
            };
            feat_connectors::send_to_pipe(&payload).map_err(|e| windows::core::Error::from(std::io::Error::other(e)))?;
        }
        return Ok(());
    }
    unsafe {
        let _mutex = CreateMutexW(None, true, w!("Local\\Islet.SingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = FindWindowW(window::CLASS, PCWSTR::null()) {
                let cmd = parse_remote(&args).unwrap_or(remote::TOGGLE);
                let _ = PostMessageW(Some(h), WM_APP_REMOTE, WPARAM(cmd), LPARAM(0));
            }
            return Ok(());
        }
        if parse_remote(&args).is_some() {
            return Ok(()); // Nothing running to send to.
        }

        // OLE (STA): drag and drop, clipboard, and Core Audio on the UI thread.
        OleInitialize(None)?;

        let cfg = Config::load().unwrap_or_default();
        let hwnd = window::create(Some(wndproc))?;
        let mut app = Box::new(App::new(hwnd, cfg)?);
        let ptr: *mut App = &mut *app;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        if let Err(e) = (*ptr).start() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            return Err(e);
        }

        let mut msg = MSG::default();
        'outer: loop {
            let (handles, n) = (*ptr).wait_handles();
            let r = MsgWaitForMultipleObjectsEx(Some(&handles[..n]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            (*ptr).on_handle(r.0 as usize, n);
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'outer;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(app);
        OleUninitialize();
    }
    Ok(())
}
