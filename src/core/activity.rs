//! The notch state machine: Idle → Compact → Expanded → Pinned.
//!
//! Pure logic, no Win32. The window layer feeds it `Input`s and carries out the
//! returned `Effects` (timers, morph). Every transition goes through the same
//! morph system, so this module never needs to know about animation.
//!
//! Phase 4 adds the priority-ordered activity list on top of this; for now the
//! only thing that matters is whether any background activity wants the compact
//! (split) capsule when the notch is at rest.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Tiny black capsule.
    Idle,
    /// At rest, but showing a live activity in the capsule.
    Compact,
    /// Opened by hover; collapses after the pointer leaves.
    Expanded,
    /// Opened by click or hotkey; stays open until dismissed.
    Pinned,
}

impl Mode {
    pub fn is_open(self) -> bool {
        matches!(self, Mode::Expanded | Mode::Pinned)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    PointerEnter,
    PointerLeave,
    /// The hover dwell timer fired.
    HoverDwell,
    /// The collapse timer fired.
    CollapseTimeout,
    Click,
    ClickOutside,
    /// Global hotkey or tray click: toggle pinned.
    Toggle,
    Expand,
    Collapse,
    DragEnter,
    DragLeave,
    Drop,
    /// Whether any background activity wants the compact capsule.
    ActivitiesChanged(bool),
    /// Whether the pill on show has buttons (Accept / Decline, Cancel...).
    /// While it does, hovering must not open the notch over it, or the
    /// buttons could never be reached.
    ActionablePill(bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    pub arm_hover: bool,
    pub cancel_hover: bool,
    pub arm_collapse: bool,
    pub cancel_collapse: bool,
    pub mode_changed: bool,
}

#[derive(Debug)]
pub struct Machine {
    mode: Mode,
    inside: bool,
    dragging: bool,
    has_activity: bool,
    hover_expands: bool,
    pill_has_buttons: bool,
}

impl Machine {
    pub fn new(hover_expands: bool) -> Self {
        Machine { mode: Mode::Idle, inside: false, dragging: false, has_activity: false, hover_expands, pill_has_buttons: false }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }
    pub fn set_hover_expands(&mut self, on: bool) {
        self.hover_expands = on;
    }

    fn rest(&self) -> Mode {
        if self.has_activity {
            Mode::Compact
        } else {
            Mode::Idle
        }
    }

    fn at_rest(&self) -> bool {
        matches!(self.mode, Mode::Idle | Mode::Compact)
    }

    fn go(&mut self, m: Mode, fx: &mut Effects) {
        if self.mode != m {
            self.mode = m;
            fx.mode_changed = true;
        }
    }

    fn go_rest(&mut self, fx: &mut Effects) {
        fx.cancel_hover = true;
        fx.cancel_collapse = true;
        let r = self.rest();
        self.go(r, fx);
    }

    pub fn handle(&mut self, input: Input) -> Effects {
        let mut fx = Effects::default();
        match input {
            Input::PointerEnter => {
                self.inside = true;
                fx.cancel_collapse = true;
                if self.hover_expands && self.at_rest() && !self.pill_has_buttons {
                    fx.arm_hover = true;
                }
            }
            Input::PointerLeave => {
                self.inside = false;
                fx.cancel_hover = true;
                if self.mode.is_open() && !self.dragging {
                    fx.arm_collapse = true;
                }
            }
            Input::HoverDwell => {
                if self.inside && self.at_rest() && self.hover_expands && !self.pill_has_buttons {
                    self.go(Mode::Expanded, &mut fx);
                }
            }
            Input::CollapseTimeout => {
                if self.mode.is_open() && !self.inside && !self.dragging {
                    self.go_rest(&mut fx);
                }
            }
            Input::Click => {
                fx.cancel_hover = true;
                fx.cancel_collapse = true;
                // A click opens a resting notch; on an open one it does nothing
                // (hovering out closes it).
                if self.at_rest() {
                    self.go(if self.hover_expands { Mode::Expanded } else { Mode::Pinned }, &mut fx);
                }
            }
            Input::ClickOutside => {
                if self.mode.is_open() && !self.dragging {
                    self.go_rest(&mut fx);
                }
            }
            Input::Toggle => {
                if self.mode == Mode::Pinned {
                    self.go_rest(&mut fx);
                } else {
                    fx.cancel_hover = true;
                    fx.cancel_collapse = true;
                    self.go(Mode::Pinned, &mut fx);
                }
            }
            Input::Expand => {
                fx.cancel_hover = true;
                fx.cancel_collapse = true;
                self.go(Mode::Pinned, &mut fx);
            }
            Input::Collapse => self.go_rest(&mut fx),
            Input::DragEnter => {
                self.dragging = true;
                fx.cancel_hover = true;
                fx.cancel_collapse = true;
                if self.at_rest() {
                    self.go(Mode::Expanded, &mut fx);
                }
            }
            Input::DragLeave => {
                self.dragging = false;
                // Return to the previous state right away.
                if self.mode == Mode::Expanded {
                    self.go_rest(&mut fx);
                }
            }
            Input::Drop => {
                self.dragging = false;
                if self.mode == Mode::Expanded && !self.inside {
                    fx.arm_collapse = true;
                }
            }
            Input::ActionablePill(on) => {
                // Sent on every sync: only the moment the buttons appear counts,
                // or a notch the user then opens by clicking would be shut again
                // by the next sync.
                let appeared = on && !self.pill_has_buttons;
                self.pill_has_buttons = on;
                if on {
                    fx.cancel_hover = true;
                }
                if appeared {
                    // A hover-opened notch makes way for the pill; a pinned one
                    // (opened on purpose) stays.
                    if self.mode == Mode::Expanded && !self.dragging {
                        self.go_rest(&mut fx);
                    }
                }
            }
            Input::ActivitiesChanged(any) => {
                self.has_activity = any;
                if self.at_rest() {
                    let r = self.rest();
                    self.go(r, &mut fx);
                }
            }
        }
        fx
    }
}

// ---------------------------------------------------------------------------
// Activity priorities
// ---------------------------------------------------------------------------

/// Higher-priority activities take over the notch; lower ones resume after.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    /// Low battery, camera/microphone in use.
    Critical,
    /// Plugged in, device connected, no internet.
    Transient,
    /// Timers, downloads.
    Progress,
    Music,
    Tray,
}

/// The two activities the resting capsule shows: the primary fills it, the
/// secondary appears as a badge on the right (the "split" state).
pub fn pick<T: Copy>(active: &[(T, Priority)]) -> (Option<T>, Option<T>) {
    let mut v: Vec<(usize, &(T, Priority))> = active.iter().enumerate().collect();
    // Stable: equal priorities keep insertion order.
    v.sort_by_key(|(i, (_, p))| (*p, *i));
    (v.first().map(|(_, (t, _))| *t), v.get(1).map(|(_, (t, _))| *t))
}

/// Pending alert pills. One shows at a time: highest priority first, then
/// oldest. Re-posting an alert with the same key replaces it in place.
#[derive(Debug)]
pub struct AlertQueue<K: PartialEq + Copy> {
    items: Vec<(K, Priority, u64)>,
    seq: u64,
}

impl<K: PartialEq + Copy> Default for AlertQueue<K> {
    fn default() -> Self {
        AlertQueue { items: Vec::new(), seq: 0 }
    }
}

impl<K: PartialEq + Copy> AlertQueue<K> {
    pub fn post(&mut self, key: K, p: Priority) {
        self.seq += 1;
        if let Some(it) = self.items.iter_mut().find(|(k, _, _)| *k == key) {
            it.1 = p;
            return;
        }
        self.items.push((key, p, self.seq));
    }

    pub fn dismiss(&mut self, key: K) -> bool {
        let n = self.items.len();
        self.items.retain(|(k, _, _)| *k != key);
        n != self.items.len()
    }

    pub fn current(&self) -> Option<K> {
        self.items.iter().min_by_key(|(_, p, s)| (*p, *s)).map(|(k, _, _)| *k)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Input::*;

    #[test]
    fn pick_orders_by_priority_then_insertion() {
        assert_eq!(pick::<u8>(&[]), (None, None));
        assert_eq!(pick(&[(1, Priority::Tray)]), (Some(1), None));
        assert_eq!(pick(&[(1, Priority::Tray), (2, Priority::Music)]), (Some(2), Some(1)));
        assert_eq!(pick(&[(1, Priority::Music), (2, Priority::Critical), (3, Priority::Tray)]), (Some(2), Some(1)));
        assert_eq!(pick(&[(1, Priority::Music), (2, Priority::Music)]), (Some(1), Some(2)));
    }

    #[test]
    fn alerts_take_over_by_priority_and_resume() {
        let mut q = AlertQueue::default();
        q.post('a', Priority::Transient);
        q.post('b', Priority::Transient);
        assert_eq!(q.current(), Some('a'));
        q.post('c', Priority::Critical);
        assert_eq!(q.current(), Some('c'));
        assert!(q.dismiss('c'));
        assert_eq!(q.current(), Some('a'));
        q.post('a', Priority::Transient); // replace in place, keeps its turn
        assert_eq!(q.current(), Some('a'));
        q.dismiss('a');
        q.dismiss('b');
        assert!(q.is_empty());
        assert!(!q.dismiss('z'));
    }

    fn m() -> Machine {
        Machine::new(true)
    }

    #[test]
    fn hover_expands_after_dwell_and_collapses_after_leave() {
        let mut s = m();
        let fx = s.handle(PointerEnter);
        assert!(fx.arm_hover && !fx.mode_changed);
        assert!(s.handle(HoverDwell).mode_changed);
        assert_eq!(s.mode(), Mode::Expanded);
        let fx = s.handle(PointerLeave);
        assert!(fx.arm_collapse);
        assert_eq!(s.mode(), Mode::Expanded);
        assert!(s.handle(CollapseTimeout).mode_changed);
        assert_eq!(s.mode(), Mode::Idle);
    }

    #[test]
    fn dwell_after_leave_is_ignored() {
        let mut s = m();
        s.handle(PointerEnter);
        let fx = s.handle(PointerLeave);
        assert!(fx.cancel_hover);
        s.handle(HoverDwell); // stale timer
        assert_eq!(s.mode(), Mode::Idle);
    }

    #[test]
    fn reentering_cancels_collapse() {
        let mut s = m();
        s.handle(PointerEnter);
        s.handle(HoverDwell);
        s.handle(PointerLeave);
        let fx = s.handle(PointerEnter);
        assert!(fx.cancel_collapse);
        s.handle(CollapseTimeout); // stale timer must not collapse while inside
        assert_eq!(s.mode(), Mode::Expanded);
    }

    #[test]
    fn click_opens_and_leaving_closes() {
        let mut s = m();
        s.handle(PointerEnter);
        s.handle(Click);
        assert_eq!(s.mode(), Mode::Expanded);
        s.handle(Click);
        assert_eq!(s.mode(), Mode::Expanded);
        assert!(s.handle(PointerLeave).arm_collapse);
        s.handle(CollapseTimeout);
        assert_eq!(s.mode(), Mode::Idle);
    }

    #[test]
    fn hotkey_pin_closes_after_hovering_out() {
        let mut s = m();
        s.handle(Toggle);
        assert_eq!(s.mode(), Mode::Pinned);
        s.handle(PointerEnter);
        assert!(s.handle(PointerLeave).arm_collapse);
        s.handle(CollapseTimeout);
        assert_eq!(s.mode(), Mode::Idle);
    }

    #[test]
    fn toggle_round_trip() {
        let mut s = m();
        s.handle(Toggle);
        assert_eq!(s.mode(), Mode::Pinned);
        s.handle(Toggle);
        assert_eq!(s.mode(), Mode::Idle);
    }

    #[test]
    fn click_trigger_disables_hover() {
        let mut s = Machine::new(false);
        let fx = s.handle(PointerEnter);
        assert!(!fx.arm_hover);
        s.handle(HoverDwell);
        assert_eq!(s.mode(), Mode::Idle);
        s.handle(Click);
        assert_eq!(s.mode(), Mode::Pinned);
    }

    #[test]
    fn hover_does_not_open_over_a_pill_with_buttons() {
        let mut s = m();
        s.handle(ActivitiesChanged(true));
        s.handle(ActionablePill(true));
        let fx = s.handle(PointerEnter);
        assert!(!fx.arm_hover);
        s.handle(HoverDwell);
        assert_eq!(s.mode(), Mode::Compact);
        // The pill goes away: hovering opens the notch again.
        s.handle(ActionablePill(false));
        s.handle(PointerLeave);
        assert!(s.handle(PointerEnter).arm_hover);
        s.handle(HoverDwell);
        assert_eq!(s.mode(), Mode::Expanded);
    }

    #[test]
    fn a_pill_with_buttons_closes_a_hover_opened_notch_but_not_a_pinned_one() {
        let mut s = m();
        s.handle(PointerEnter);
        s.handle(HoverDwell);
        assert_eq!(s.mode(), Mode::Expanded);
        s.handle(ActivitiesChanged(true));
        s.handle(ActionablePill(true));
        assert_eq!(s.mode(), Mode::Compact);

        let mut p = m();
        p.handle(Toggle);
        p.handle(ActionablePill(true));
        assert_eq!(p.mode(), Mode::Pinned);
    }

    #[test]
    fn repeated_pill_syncs_do_not_close_a_notch_opened_by_click() {
        let mut s = m();
        s.handle(ActivitiesChanged(true));
        s.handle(ActionablePill(true));
        s.handle(PointerEnter);
        s.handle(Click);
        assert_eq!(s.mode(), Mode::Expanded);
        // Every sync repeats the same fact; it must not undo the click.
        let fx = s.handle(ActionablePill(true));
        assert!(!fx.mode_changed);
        assert_eq!(s.mode(), Mode::Expanded);
    }

    #[test]
    fn rest_state_follows_activities() {
        let mut s = m();
        s.handle(ActivitiesChanged(true));
        assert_eq!(s.mode(), Mode::Compact);
        s.handle(Toggle);
        s.handle(ActivitiesChanged(false)); // open: stays open
        assert_eq!(s.mode(), Mode::Pinned);
        s.handle(Toggle);
        assert_eq!(s.mode(), Mode::Idle);
    }

    #[test]
    fn drag_opens_and_never_collapses_mid_drag() {
        let mut s = m();
        s.handle(DragEnter);
        assert_eq!(s.mode(), Mode::Expanded);
        s.handle(CollapseTimeout);
        s.handle(ClickOutside);
        assert_eq!(s.mode(), Mode::Expanded);
        s.handle(DragLeave);
        assert_eq!(s.mode(), Mode::Idle);
    }

    #[test]
    fn drop_keeps_open_then_collapses() {
        let mut s = m();
        s.handle(DragEnter);
        let fx = s.handle(Drop);
        assert!(fx.arm_collapse);
        s.handle(CollapseTimeout);
        assert_eq!(s.mode(), Mode::Idle);
    }

    #[test]
    fn no_spurious_mode_changes() {
        let mut s = m();
        assert!(!s.handle(Collapse).mode_changed);
        assert!(!s.handle(ClickOutside).mode_changed);
        assert!(!s.handle(ActivitiesChanged(false)).mode_changed);
    }
}
