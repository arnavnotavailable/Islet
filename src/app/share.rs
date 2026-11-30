//! Quick Share on the notch: an incoming offer, its progress and the result
//! all use the one `AlertKey::Share` pill, so they replace each other in place
//! and the usual priority rules decide what else yields to them.
//!
//! Flow: Offer (Accept / Decline) -> Receiving (Cancel) -> Result (Show / Copy / Open),
//! or a failure pill. Offers that arrive while one is on screen wait their turn.

use super::*;
use crate::features::share::{Event, Offer, Share};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

#[derive(Default, Clone, Copy, PartialEq, Debug)]
enum State {
    #[default]
    Idle,
    Offer(u64),
    Receiving(u64),
    /// A result or failure pill is showing; the next offer may replace it.
    Result,
}

#[derive(Default)]
pub struct ShareUi {
    state: State,
    known: HashMap<u64, Offer>,
    waiting: VecDeque<u64>,
    pct: i32,
    files: Vec<PathBuf>,
    text: Option<(u64, String)>,
}

fn human(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    if b < 1024.0 {
        format!("{} B", b as i64)
    } else if b < 1024.0 * 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else if b < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", b / 1048576.0)
    } else {
        format!("{:.2} GB", b / 1073741824.0)
    }
}

fn downloads_dir() -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            let s = p.to_string();
            CoTaskMemFree(Some(p.0 as *const _));
            if let Ok(s) = s {
                return PathBuf::from(s);
            }
        }
    }
    std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Downloads")).unwrap_or_else(std::env::temp_dir)
}

fn pill(title: String, detail: String, lead: Icon, tint: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F, actions: Vec<(&'static str, AlertAction)>, dismiss_ms: Option<u32>, mood: Mood) -> Alert {
    Alert { key: AlertKey::Share, lead: Lead::Icon(lead, tint), title, title_color: color::TEXT, detail, value: None, actions, dismiss_ms, slim: false, mood, code: None, note: String::new() }
}

impl App {
    /// Starts or stops the receiver to match the config, and applies its options.
    pub(super) fn share_apply(&mut self) {
        let dir = self.cfg.share_dir.as_ref().map(PathBuf::from).unwrap_or_else(downloads_dir);
        if self.cfg.share {
            match &self.share {
                Some(s) => s.set_options(dir, self.cfg.share_auto_accept),
                None => match Share::start(self.hwnd, dir, self.cfg.share_auto_accept) {
                    Ok(s) => {
                        crate::log!("share: listening on port {}", s.port);
                        self.share = Some(s);
                    }
                    Err(_e) => crate::log!("share: could not start: {_e}"),
                },
            }
        } else if self.share.take().is_some() {
            self.share_ui = ShareUi::default();
            self.dismiss_alert(AlertKey::Share);
        }
    }

    pub(super) fn on_share_events(&mut self) {
        let events = match &self.share {
            Some(s) => s.take_events(),
            None => return,
        };
        for ev in events {
            self.share_event(ev);
        }
    }

    fn share_event(&mut self, ev: Event) {
        match ev {
            Event::Offer(o) => {
                let id = o.id;
                self.share_ui.known.insert(id, o);
                // With auto-accept the transfer starts at once; no offer pill.
                if !self.cfg.share_auto_accept {
                    self.share_ui.waiting.push_back(id);
                    self.share_next();
                }
            }
            Event::Started { id } => {
                self.share_ui.waiting.retain(|w| *w != id);
                // Accept already switched the pill to "Receiving"; posting it
                // again would restart its animation.
                if self.share_ui.state != State::Receiving(id) {
                    self.share_ui.state = State::Receiving(id);
                    self.share_ui.pct = 0;
                    let a = self.receiving_pill(id);
                    self.post_alert(a, Priority::Progress);
                }
            }
            Event::Progress { id, done, total } => {
                if self.share_ui.state != State::Receiving(id) || total <= 0 {
                    return;
                }
                let pct = (done.saturating_mul(100) / total).clamp(0, 100) as i32;
                if pct != self.share_ui.pct {
                    self.share_ui.pct = pct;
                    let a = self.receiving_pill(id);
                    self.update_alert_live(a);
                }
            }
            Event::Finished { id, files, texts } => {
                let offer = self.share_ui.known.remove(&id);
                let from = offer.map(|o| o.from).unwrap_or_else(|| "your phone".into());
                self.share_ui.state = State::Result;
                let mut actions = Vec::new();
                let detail;
                if let Some((kind, t)) = texts.into_iter().next() {
                    let one_line: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
                    detail = one_line;
                    if kind == 2 {
                        actions.push(("Open", AlertAction::ShareOpen));
                    }
                    actions.push(("Copy", AlertAction::ShareCopy));
                    self.share_ui.text = Some((kind, t));
                } else {
                    detail = match files.as_slice() {
                        [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                        many => format!("{} files", many.len()),
                    };
                    actions.push(("Show", AlertAction::ShareShow));
                    self.share_ui.text = None;
                }
                let note = match files.first().and_then(|f| f.parent()).and_then(|d| d.file_name()) {
                    Some(dir) => format!("Saved to {}", dir.to_string_lossy()),
                    None => "Copied to this PC".to_string(),
                };
                self.share_ui.files = files;
                let mut a = pill(format!("Received from {from}"), detail, Icon::Inbox, color::OK, actions, Some(9000), Mood::Done);
                a.note = note;
                self.post_alert(a, Priority::Transient);
            }
            Event::Failed { id, reason } => {
                self.share_ui.known.remove(&id);
                self.share_ui.waiting.retain(|w| *w != id);
                let mine = matches!(self.share_ui.state, State::Offer(i) | State::Receiving(i) if i == id);
                if mine {
                    self.share_ui.state = State::Result;
                    let mut a = pill("Transfer stopped".into(), reason, Icon::Close, color::ALERT, vec![("Dismiss", AlertAction::Dismiss)], Some(6000), Mood::Failed);
                    a.note = "Nothing was kept".into();
                    self.post_alert(a, Priority::Transient);
                }
            }
        }
    }

    /// Puts the next waiting offer on screen if nothing else is.
    fn share_next(&mut self) {
        if !matches!(self.share_ui.state, State::Idle | State::Result) {
            return;
        }
        while let Some(id) = self.share_ui.waiting.pop_front() {
            let Some(o) = self.share_ui.known.get(&id) else { continue };
            let what = match (o.files.as_slice(), o.texts.as_slice()) {
                ([(name, size)], []) => format!("{name} · {}", human(*size)),
                ([], [(2, _)]) => "A link".to_string(),
                ([], [_]) => "Some text".to_string(),
                (files, _) if !files.is_empty() => format!("{} files · {}", files.len(), human(files.iter().map(|f| f.1).sum())),
                _ => "Something".to_string(),
            };
            let mut a = pill(format!("{} wants to share", o.from), what, Icon::Inbox, color::ACCENT, vec![("Decline", AlertAction::ShareDecline), ("Accept", AlertAction::ShareAccept), ("", AlertAction::ShareMore)], None, Mood::Offer);
            a.code = Some(o.pin.clone());
            self.share_ui.state = State::Offer(id);
            self.post_alert(a, Priority::Transient);
            return;
        }
    }

    fn receiving_pill(&self, id: u64) -> Alert {
        let o = self.share_ui.known.get(&id);
        let from = o.map(|o| o.from.as_str()).unwrap_or("phone");
        let what = match o {
            Some(o) => match o.files.as_slice() {
                [(name, _)] => name.clone(),
                [] => "Text".to_string(),
                many => format!("{} files", many.len()),
            },
            None => String::new(),
        };
        // The view appends the (eased) percentage to this line.
        pill(format!("Receiving from {from}"), what, Icon::Inbox, color::ACCENT, vec![("Cancel", AlertAction::ShareCancel)], None, Mood::Receiving(self.share_ui.pct as f32 / 100.0))
    }

    /// Handles the pill's buttons. Returns true if it was a Quick Share one
    /// (the pill is then managed here, not dismissed by the caller).
    pub(super) fn share_action(&mut self, act: AlertAction) -> bool {
        let state = self.share_ui.state;
        match act {
            AlertAction::ShareAccept => {
                if let (State::Offer(id), Some(s)) = (state, &self.share) {
                    s.respond(id, true);
                    self.share_ui.state = State::Receiving(id);
                    self.share_ui.pct = 0;
                    let a = self.receiving_pill(id);
                    self.post_alert(a, Priority::Progress);
                }
            }
            AlertAction::ShareDecline => {
                if let (State::Offer(id), Some(s)) = (state, &self.share) {
                    s.respond(id, false);
                    self.share_ui.known.remove(&id);
                }
                self.share_ui.state = State::Idle;
                self.dismiss_alert(AlertKey::Share);
                self.share_next();
            }
            AlertAction::ShareCancel => {
                if let (State::Receiving(id), Some(s)) = (state, &self.share) {
                    s.cancel(id);
                }
            }
            AlertAction::ShareShow => {
                if let Some(p) = self.share_ui.files.first() {
                    dnd::reveal(p);
                }
                self.dismiss_alert(AlertKey::Share);
            }
            AlertAction::ShareCopy => {
                if let Some((_, t)) = &self.share_ui.text {
                    if let Ok(o) = dnd::text_object(t) {
                        dnd::set_clipboard(&o);
                    }
                }
                self.dismiss_alert(AlertKey::Share);
            }
            AlertAction::ShareOpen => {
                if let Some((_, t)) = &self.share_ui.text {
                    // Only web links: a "link" from a stranger must not be able
                    // to launch arbitrary local programs or protocol handlers.
                    let t = t.trim();
                    if t.starts_with("https://") || t.starts_with("http://") {
                        sys::open_uri(t);
                    }
                }
                self.dismiss_alert(AlertKey::Share);
            }
            AlertAction::ShareMore => self.share_menu(),
            _ => return false,
        }
        true
    }

    /// The offer's round "more" button: a small native menu at the pointer.
    fn share_menu(&mut self) {
        const OPEN_DIR: u32 = 1;
        const TURN_OFF: u32 = 2;
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let items = [(OPEN_DIR, "Open download folder", true), (0, "", true), (TURN_OFF, "Decline and turn off Quick Share", true)];
        match tray::popup(self.hwnd, pt, &items) {
            OPEN_DIR => {
                let dir = self.cfg.share_dir.as_ref().map(PathBuf::from).unwrap_or_else(downloads_dir);
                dnd::open(&dir);
            }
            TURN_OFF => {
                self.share_action(AlertAction::ShareDecline);
                self.cfg.share = false;
                Config::save_value("features", "share", "false");
                self.share_apply();
            }
            _ => {}
        }
    }

    /// Called when the Share pill goes away (timeout or button).
    pub(super) fn share_pill_gone(&mut self) {
        if self.share_ui.state == State::Result {
            self.share_ui.state = State::Idle;
        }
        self.share_next();
    }

    /// Replaces the shown pill's content without resetting hover/press, so a
    /// click on Cancel isn't lost to a progress tick.
    fn update_alert_live(&mut self, a: Alert) {
        self.alert_data.retain(|x| x.key != a.key);
        self.alert_data.push(a.clone());
        if self.shown_alert == Some(a.key) {
            self.alert_view.update(a);
            if self.compact_kind == CompactKind::Alert {
                self.dirty[G_COMPACT] = ALL;
                if !self.frames_on {
                    self.render();
                }
            }
        }
    }
}
