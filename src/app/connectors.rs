//! Custom Canvas & Named Pipe connectors integration on `App`.

use super::*;
use crate::features::connectors::scene::{CapsuleSlot, CapsuleSpec, Command, OpenCmd};
use crate::features::connectors::{self, Connectors, Event};
use crate::ui::views::canvas::ConnectorCmd;

fn slot_to_glyph(slot: &CapsuleSlot) -> Glyph {
    match slot {
        CapsuleSlot::Text { text, color } => Glyph::Text(text.clone(), color.to_d2d()),
        CapsuleSlot::Ring { value, color, show_pct } => {
            if *show_pct {
                Glyph::RingText(*value, color.to_d2d())
            } else {
                Glyph::Ring(*value, color.to_d2d())
            }
        }
        CapsuleSlot::Icon { icon, color, text } => match text {
            Some(t) => Glyph::IconText(*icon, t.clone(), color.to_d2d()),
            None => Glyph::Icon(*icon, color.to_d2d()),
        },
    }
}

impl App {
    pub(super) fn connectors_apply(&mut self) {
        self.canvas_view.set_default(connectors::load_default_scene());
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
                            self.apply_open_cmd(o);
                            need_open_redraw = true;
                            need_retarget = true;
                        }
                    }
                    Command::Capsule { id, capsule } => {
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
                        if self.open_kind == OpenKind::Custom {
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
                        if self.open_kind == OpenKind::Custom {
                            need_open_redraw = true;
                        }
                    }
                }
            }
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
                self.input(Input::Expand);
                self.switch_view(OpenKind::Custom);
                self.player.show_devices(None);
            }
        }
    }

    pub(super) fn connector_action(&mut self, cmd: ConnectorCmd) {
        let ConnectorCmd::Button { connector_id, action_id } = cmd;
        match action_id.as_str() {
            "__open_dir" => {
                if let Some(dir) = connectors::connectors_dir() {
                    let _ = std::fs::create_dir_all(&dir);
                    sys::open_uri(&dir.to_string_lossy());
                }
            }
            "__reload_default" => {
                self.canvas_view.set_default(connectors::load_default_scene());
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
            }
        }
    }

    pub(super) fn connector_capsule_glyphs(&self) -> Option<(Glyph, Glyph, Glyph)> {
        let spec: &CapsuleSpec = self.connector_capsule.as_ref()?;
        let left = spec.left.as_ref().map(slot_to_glyph).unwrap_or(Glyph::None);
        let right = spec.right.as_ref().map(slot_to_glyph).unwrap_or(Glyph::None);
        let badge = spec.badge.as_ref().or(spec.right.as_ref()).or(spec.left.as_ref()).map(slot_to_glyph).unwrap_or(Glyph::None);
        Some((left, right, badge))
    }

    pub(super) fn connector_capsule_width(&self) -> Option<f32> {
        self.connector_capsule.as_ref().and_then(|c| c.width)
    }
}
