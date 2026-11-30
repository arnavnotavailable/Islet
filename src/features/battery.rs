//! Battery and power. Event-driven: Windows posts `WM_POWERBROADCAST` when
//! the percentage, power source or battery saver changes; we never poll.
//! On desktops without a battery the feature stays silent.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Power::*;
use windows::Win32::System::SystemServices::{GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING, GUID_POWER_SAVING_STATUS};
use windows::Win32::UI::WindowsAndMessaging::REGISTER_NOTIFICATION_FLAGS;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Power {
    pub percent: u8,
    /// On AC power.
    pub plugged: bool,
    /// Seconds of battery left, when Windows knows.
    pub secs_left: Option<u32>,
    pub saver: bool,
}

/// Current power state, or `None` on machines without a battery.
pub fn read() -> Option<Power> {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s).ok()? };
    if s.BatteryFlag & 128 != 0 || s.BatteryLifePercent == 255 {
        return None;
    }
    Some(Power {
        percent: s.BatteryLifePercent.min(100),
        plugged: s.ACLineStatus == 1,
        secs_left: (s.BatteryLifeTime != u32::MAX && s.ACLineStatus != 1).then_some(s.BatteryLifeTime),
        saver: s.SystemStatusFlag == 1,
    })
}

/// Charge (positive) or discharge (negative) rate in watts, if reported.
pub fn rate_watts() -> Option<f32> {
    use windows::Devices::Power::Battery;
    let report = Battery::AggregateBattery().ok()?.GetReport().ok()?;
    let mw = report.ChargeRateInMilliwatts().ok()?.Value().ok()?;
    (mw != 0).then_some(mw as f32 / 1000.0)
}

pub struct Notifications(Vec<HPOWERNOTIFY>);

/// Subscribes the window to percentage, power-source and saver changes.
pub fn subscribe(hwnd: HWND) -> Notifications {
    let mut v = Vec::new();
    for g in [GUID_BATTERY_PERCENTAGE_REMAINING, GUID_ACDC_POWER_SOURCE, GUID_POWER_SAVING_STATUS] {
        unsafe {
            if let Ok(h) = RegisterPowerSettingNotification(windows::Win32::Foundation::HANDLE(hwnd.0), &g, REGISTER_NOTIFICATION_FLAGS(0)) {
                v.push(h);
            }
        }
    }
    Notifications(v)
}

impl Drop for Notifications {
    fn drop(&mut self) {
        for h in self.0.drain(..) {
            unsafe {
                let _ = UnregisterPowerSettingNotification(h);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    PluggedIn,
    Unplugged,
    /// Crossed a low-battery threshold (percent) while on battery.
    Low(u8),
    Full,
    /// Back on power after a low-battery warning.
    Recovered,
}

/// Turns successive power readings into user-facing events.
#[derive(Debug)]
pub struct Watch {
    last: Option<Power>,
    /// Thresholds, high to low (e.g. 20, 10).
    thresholds: [u8; 2],
    /// Lowest threshold already warned about this discharge (101 = none).
    warned: u8,
    full_sent: bool,
}

impl Watch {
    pub fn new(low: u8, critical: u8) -> Self {
        let (a, b) = (low.max(critical), low.min(critical));
        Watch { last: None, thresholds: [a, b], warned: 101, full_sent: false }
    }

    pub fn last(&self) -> Option<Power> {
        self.last
    }

    pub fn update(&mut self, p: Power) -> Vec<Event> {
        let mut ev = Vec::new();
        if let Some(prev) = self.last {
            if p.plugged && !prev.plugged {
                ev.push(Event::PluggedIn);
            } else if !p.plugged && prev.plugged {
                ev.push(Event::Unplugged);
            }
        }
        if p.plugged {
            if self.warned <= 100 {
                ev.push(Event::Recovered);
            }
            self.warned = 101;
            if p.percent >= 100 && !self.full_sent {
                // Don't announce "full" on the very first reading at startup.
                if self.last.is_some() {
                    ev.push(Event::Full);
                }
                self.full_sent = true;
            }
        } else {
            for t in self.thresholds {
                if t > 0 && p.percent <= t && self.warned > t {
                    self.warned = t;
                    ev.push(Event::Low(t));
                    break;
                }
            }
        }
        if p.percent < 95 {
            self.full_sent = false;
        }
        self.last = Some(p);
        ev
    }

    /// Below the first threshold and on battery.
    pub fn is_low(&self) -> bool {
        self.last.is_some_and(|p| !p.plugged && p.percent <= self.thresholds[0])
    }
}

/// "2 h 14 m" / "38 m".
pub fn fmt_duration(secs: u32) -> String {
    let m = secs / 60;
    if m >= 60 {
        format!("{} h {} m", m / 60, m % 60)
    } else {
        format!("{m} m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(percent: u8, plugged: bool) -> Power {
        Power { percent, plugged, secs_left: None, saver: false }
    }

    #[test]
    fn plug_events_only_on_change() {
        let mut w = Watch::new(20, 10);
        assert!(w.update(p(50, false)).is_empty());
        assert_eq!(w.update(p(50, true)), vec![Event::PluggedIn]);
        assert!(w.update(p(51, true)).is_empty());
        assert_eq!(w.update(p(51, false)), vec![Event::Unplugged]);
    }

    #[test]
    fn low_thresholds_fire_once_each() {
        let mut w = Watch::new(20, 10);
        w.update(p(25, false));
        assert_eq!(w.update(p(20, false)), vec![Event::Low(20)]);
        assert!(w.update(p(19, false)).is_empty());
        assert!(w.is_low());
        assert_eq!(w.update(p(10, false)), vec![Event::Low(10)]);
        assert!(w.update(p(9, false)).is_empty());
        assert_eq!(w.update(p(9, true)), vec![Event::PluggedIn, Event::Recovered]);
        assert!(!w.is_low());
    }

    #[test]
    fn starting_already_low_warns() {
        let mut w = Watch::new(20, 10);
        assert_eq!(w.update(p(8, false)), vec![Event::Low(20)]);
        assert_eq!(w.update(p(8, false)), vec![Event::Low(10)]);
    }

    #[test]
    fn full_once_per_charge_and_not_at_startup() {
        let mut w = Watch::new(20, 10);
        assert!(w.update(p(100, true)).is_empty());
        w.update(p(90, false));
        w.update(p(90, true));
        assert_eq!(w.update(p(100, true)), vec![Event::Full]);
        assert!(w.update(p(100, true)).is_empty());
    }

    #[test]
    fn durations() {
        assert_eq!(fmt_duration(38 * 60), "38 m");
        assert_eq!(fmt_duration(134 * 60 + 5), "2 h 14 m");
    }
}
