//! Custom Canvas & Named Pipe connectors integration on `App`.

use super::*;
use crate::core::activity::Priority;
use crate::features::connectors::scene::{CapsuleSlot, CapsuleSpec, Command, OpenCmd};
use crate::features::connectors::{self, Connectors, Event};
use crate::ui::views::canvas::ConnectorCmd;

const MAX_ALONE_AUTO_W: f32 = 260.0;
const MAX_ALONE_REQ_W: f32 = 280.0;
const MAX_SPLIT_W: f32 = 260.0;

fn truncate_chars(s: &str, max: usize) -> String {
    let mut it = s.chars();
    let head: String = it.by_ref().take(max).collect();
    if it.next().is_some() {
        let mut trimmed: String = head.chars().take(max.saturating_sub(1)).collect();
        trimmed.push('…');
        trimmed
    } else {
        head
    }
}

fn slot_to_glyph(slot: &CapsuleSlot, compact: bool) -> Glyph {
    match slot {
        CapsuleSlot::Text { text, color } => {
            let cap = if compact { 7 } else { 10 };
            Glyph::Text(truncate_chars(text, cap), color.to_d2d())
        }
        CapsuleSlot::Ring { value, color, show_pct } => {
            if *show_pct {
                Glyph::RingText(*value, color.to_d2d())
            } else {
                Glyph::Ring(*value, color.to_d2d())
            }
        }
        CapsuleSlot::Icon { icon, color, text } => match text {
            Some(t) => {
                let cap = if compact { 6 } else { 8 };
                Glyph::IconText(*icon, truncate_chars(t, cap), color.to_d2d())
            }
            None => Glyph::Icon(*icon, color.to_d2d()),
        },
    }
}

fn glyph_width(g: &Glyph) -> f32 {
    const DIGIT_W: f32 = 7.4;
    match g {
        Glyph::None => 0.0,
        Glyph::Art(_) => 22.0,
        Glyph::Bars => 17.0,
        Glyph::Icon(..) => 16.0,
        Glyph::Text(s, _) => s.chars().count() as f32 * DIGIT_W,
        Glyph::IconText(_, s, _) => 20.0 + s.chars().count() as f32 * DIGIT_W,
        Glyph::Battery { pct, .. } => 30.0 + pct.to_string().len() as f32 * DIGIT_W + DIGIT_W,
        Glyph::Ring(..) => 16.0,
        Glyph::RingText(f, _) => 21.0 + format!("{}%", (f * 100.0).round() as u32).chars().count() as f32 * DIGIT_W,
        Glyph::ArtBars(_) => 22.0 + 11.0 + 17.0,
        Glyph::Eyes => 5.2 * 4.0 + 2.2,
    }
}

/// Adjusts `c.idle_w` so `Capsule::size()` produces a bounded **total** width
/// (never stacking connector `width` on top of side glyphs, and clamping when
/// sharing the capsule with media/other activities).
pub(super) fn fit_capsule_total_width(c: &mut Capsule, requested_total: Option<f32>, cfg_idle_w: f32, split: bool) {
    let left_w = glyph_width(&c.left);
    let rw = glyph_width(&c.right);
    let dots = c.mic as usize + c.cam as usize;
    let d = dots as f32;
    let dot_gap = if c.right != Glyph::None && d > 0.0 { 7.0 } else { 0.0 };
    let right_w = rw + d * 6.0 + (d - 1.0).max(0.0) * 5.0 + dot_gap;
    let side = left_w.max(right_w);

    // Preserve 14 px outer margins + at least 24 px center camera gap.
    let min_w = (52.0 + left_w + right_w).max(cfg_idle_w);
    let max_w = if split { MAX_SPLIT_W } else { MAX_ALONE_REQ_W };
    let auto_cap = if split { MAX_SPLIT_W } else { MAX_ALONE_AUTO_W };
    let natural_total = cfg_idle_w + 2.0 * (side + 10.0);

    let target_total = match requested_total {
        Some(req) => req.clamp(cfg_idle_w, max_w).max(min_w),
        None => natural_total.min(auto_cap).max(min_w),
    };
    c.idle_w = (target_total - 2.0 * (side + 10.0)).max(0.0);
}

pub(super) fn is_open_handoff_action(action_id: &str, label: &str) -> bool {
    let a = action_id.trim().to_ascii_lowercase();
    matches!(a.as_str(), "open" | "open_app" | "open_window" | "restore" | "show" | "focus")
        || label.trim().eq_ignore_ascii_case("open")
}

impl App {
    pub(super) fn connectors_apply(&mut self) {
        let (scene, custom) = connectors::load_default_scene_with_flag();
        self.canvas_view.set_default(scene, custom);
        if self.cfg.connectors {
            if self.connectors.is_none() {
                self.connectors = Connectors::start(self.hwnd);
            }
        } else if self.connectors.take().is_some() {
            self.connector_capsule = None;
            self.dismiss_alert(AlertKey::Connector);
        }
    }

    pub(super) fn on_connector_events(&mut self) {
        let events = match &self.connectors {
            Some(c) => c.take_events(),
            None => return,
        };
        let mut need_open_redraw = false;
        let mut need_retarget = false;
        let had_content = self.canvas_view.has_content();

        for ev in events {
            match ev {
                Event::Command { client_id, cmd } => match cmd {
                    Command::Scene { scene, open } => {
                        let id = scene.id.clone();
                        if let Some(c) = &self.connectors {
                            c.set_owner(&id, client_id);
                        }
                        if self.canvas_view.upsert(client_id, scene) {
                            need_retarget = true;
                        }
                        if self.open_kind == OpenKind::Custom {
                            need_open_redraw = true;
                        }
                        if let Some(o) = open {
                            let before_mode = self.machine.mode();
                            let before_kind = self.open_kind;
                            self.apply_open_cmd(o);
                            if self.machine.mode() != before_mode || self.open_kind != before_kind {
                                need_open_redraw = true;
                                need_retarget = true;
                            }
                        }
                    }
                    Command::Capsule { id, capsule } => {
                        let in_place = capsule.is_some() && self.connector_capsule.as_ref().is_some_and(|old| old.id == id);
                        if in_place {
                            self.skip_capsule_morph = true;
                        }
                        if capsule.is_some() {
                            if let Some(c) = &self.connectors {
                                c.set_owner(&id, client_id);
                            }
                        }
                        self.connector_capsule = capsule;
                    }
                    Command::Alert { id, alert } => {
                        if let Some(a) = alert {
                            if let Some(c) = &self.connectors {
                                c.set_owner(&id, client_id);
                            }
                            let p = a.priority;
                            let built = Alert {
                                key: AlertKey::Connector,
                                lead: Lead::Icon(a.icon, a.color.to_d2d()),
                                title: a.title,
                                title_color: color::TEXT,
                                detail: a.detail,
                                value: a.value.map(|(s, c)| (s, c.to_d2d())),
                                actions: Vec::new(),
                                dismiss_ms: a.dismiss_ms,
                                slim: a.slim,
                                mood: Mood::Plain,
                                code: None,
                                note: String::new(),
                            };
                            self.post_alert(built, p);
                        } else {
                            self.dismiss_alert(AlertKey::Connector);
                        }
                    }
                    Command::Remove { id } => {
                        if let Some(c) = &self.connectors {
                            c.clear_owner(&id);
                        }
                        if self.canvas_view.remove(&id) {
                            need_retarget = true;
                        }
                        if self.connector_capsule.as_ref().is_some_and(|c| c.id == id) {
                            self.connector_capsule = None;
                        }
                        if self.open_kind == OpenKind::Custom && self.canvas_view.has_content() {
                            need_open_redraw = true;
                        }
                    }
                    Command::Control { action } => {
                        self.apply_open_cmd(action);
                        need_open_redraw = true;
                        need_retarget = true;
                    }
                    Command::Ping => {}
                },
                Event::Disconnected { client_id } => {
                    if self.canvas_view.remove_ephemeral_for(client_id) {
                        need_retarget = true;
                        if self.open_kind == OpenKind::Custom && self.canvas_view.has_content() {
                            need_open_redraw = true;
                        }
                    }
                }
            }
        }

        if had_content && !self.canvas_view.has_content() && self.open_kind == OpenKind::Custom && self.machine.mode().is_open() {
            need_open_redraw = false;
            self.input(Input::Collapse);
            need_retarget = true;
        }
        if need_open_redraw {
            self.dirty[G_OPEN] = ALL;
        }
        self.sync();
        if need_retarget {
            self.retarget();
        }
    }

    fn apply_open_cmd(&mut self, cmd: OpenCmd) {
        match cmd {
            OpenCmd::Expand => self.input(Input::Expand),
            OpenCmd::Pin => {
                if !self.machine.mode().is_open() {
                    self.input(Input::Toggle);
                }
            }
            OpenCmd::Collapse => self.input(Input::Collapse),
            OpenCmd::Toggle => self.input(Input::Toggle),
            OpenCmd::Custom => {
                self.switch_view(OpenKind::Custom);
                self.player.show_devices(None);
                self.controls.close_settings();
                self.input(Input::Expand);
                self.switch_view(OpenKind::Custom);
            }
        }
    }

    pub(super) fn connector_action(&mut self, cmd: ConnectorCmd) {
        let ConnectorCmd::Button { connector_id, action_id, label } = cmd;
        match action_id.as_str() {
            "__open_dir" => {
                if let Some(dir) = connectors::connectors_dir() {
                    let _ = std::fs::create_dir_all(&dir);
                    sys::open_uri(&dir.to_string_lossy());
                }
            }
            "__reload_default" => {
                let (scene, custom) = connectors::load_default_scene_with_flag();
                self.canvas_view.set_default(scene, custom);
                if self.open_kind == OpenKind::Custom {
                    self.dirty[G_OPEN] = ALL;
                    self.sync();
                    self.retarget();
                }
            }
            _ => {
                if let Some(c) = &self.connectors {
                    let _ = c.send_action(&connector_id, &action_id);
                }
                if is_open_handoff_action(&action_id, &label) {
                    self.suppress_hover_until = Some(std::time::Instant::now() + std::time::Duration::from_millis(550));
                    self.input(Input::Collapse);
                    self.dirty[G_OPEN] = 0;
                }
            }
        }
    }

    pub(super) fn connector_capsule_priority(&self) -> Priority {
        self.connector_capsule.as_ref().map(|c| c.priority).unwrap_or(Priority::Tray)
    }

    pub(super) fn connector_capsule_glyphs(&self) -> Option<(Glyph, Glyph, Glyph)> {
        let spec: &CapsuleSpec = self.connector_capsule.as_ref()?;
        let left = spec.left.as_ref().map(|s| slot_to_glyph(s, false)).unwrap_or(Glyph::None);
        let right = spec.right.as_ref().map(|s| slot_to_glyph(s, false)).unwrap_or(Glyph::None);
        let badge = spec.badge.as_ref().or(spec.right.as_ref()).or(spec.left.as_ref()).map(|s| slot_to_glyph(s, true)).unwrap_or(Glyph::None);
        Some((left, right, badge))
    }

    pub(super) fn fit_connector_capsule(&self, c: &mut Capsule, split: bool) {
        let req = self.connector_capsule.as_ref().and_then(|s| s.width);
        fit_capsule_total_width(c, req, self.cfg.idle_width, split);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::connectors::scene::Color;

    #[test]
    fn split_capsule_with_media_and_oversized_width_stays_clamped() {
        let mut c = Capsule::empty(170.0, 32.0);
        c.left = Glyph::ArtBars(None);
        c.right = slot_to_glyph(&CapsuleSlot::Icon { icon: Icon::Moon, color: Color::rgba(1.0, 1.0, 1.0, 1.0), text: Some("24:59".into()) }, true);
        fit_capsule_total_width(&mut c, Some(280.0), 170.0, true);
        let (w, _) = c.size();
        assert!(w <= MAX_SPLIT_W, "expected <= {MAX_SPLIT_W}, got {w}");
        assert!(w >= 52.0 + glyph_width(&c.left) + glyph_width(&c.right));
    }

    #[test]
    fn split_capsule_with_privacy_dots_has_no_overlap_and_stays_bounded() {
        let mut c = Capsule::empty(170.0, 32.0);
        c.left = Glyph::ArtBars(None);
        c.right = slot_to_glyph(&CapsuleSlot::Icon { icon: Icon::Moon, color: Color::rgba(1.0, 1.0, 1.0, 1.0), text: Some("24:59".into()) }, true);
        c.mic = true;
        c.cam = true;
        fit_capsule_total_width(&mut c, None, 170.0, true);
        let (w, _) = c.size();
        assert!(w <= MAX_SPLIT_W, "expected <= {MAX_SPLIT_W}, got {w}");
    }

    #[test]
    fn alone_capsule_uses_width_as_total_and_auto_sizes_when_omitted() {
        let mut c = Capsule::empty(170.0, 32.0);
        c.left = slot_to_glyph(&CapsuleSlot::Icon { icon: Icon::Moon, color: Color::rgba(1.0, 1.0, 1.0, 1.0), text: Some("24:59".into()) }, false);
        c.right = slot_to_glyph(&CapsuleSlot::Ring { value: 0.72, color: Color::rgba(0.4, 0.9, 0.4, 1.0), show_pct: true }, false);
        fit_capsule_total_width(&mut c, Some(230.0), 170.0, false);
        assert!((c.size().0 - 230.0).abs() < 0.01, "got {}", c.size().0);

        let mut auto_c = c.clone();
        auto_c.idle_w = 170.0;
        fit_capsule_total_width(&mut auto_c, None, 170.0, false);
        assert!(auto_c.size().0 <= MAX_ALONE_AUTO_W, "got {}", auto_c.size().0);
    }

    #[test]
    fn long_connector_text_is_truncated_in_compact_and_normal_modes() {
        assert_eq!(truncate_chars("POMODORO FOCUS", 6), "POMOD…");
        assert_eq!(truncate_chars("24:59", 6), "24:59");
    }

    #[test]
    fn open_handoff_action_collapses_for_open_buttons() {
        assert!(is_open_handoff_action("open", "Open App"));
        assert!(is_open_handoff_action("open_window", "Timer"));
        assert!(is_open_handoff_action("restore_ui", "Open"));
        assert!(!is_open_handoff_action("pause", "Pause"));
        assert!(!is_open_handoff_action("reset", "Reset"));
    }
}
