//! The battery monitor runs independently of the taskbar and updater in BatteryHub.
use crate::jobs::{Link, Msg};
use batteryhub::DeviceStatus;
use std::thread;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Loading,
    Ready,
    Failed,
}

#[derive(Default)]
pub struct Snapshot {
    pub phase: Phase,
    pub devices: Vec<Device>,
}

/// Only presentation data crosses back to the UI. In particular, hardware IDs,
/// receiver keys and paths are not part of the shell state or saved profile.
#[derive(Clone, Debug, Default)]
pub struct Device {
    pub glyph: char,
    pub name: String,
    pub via: String,
    pub percent: Option<u8>,
    pub level: String,
    pub detail: String,
    pub charging: bool,
    pub full: bool,
    pub asleep: bool,
    pub connected: bool,
    pub cached: bool,
}

impl From<DeviceStatus> for Device {
    fn from(s: DeviceStatus) -> Self {
        let mut parts = Vec::new();
        if !s.detail.is_empty() {
            parts.push(s.detail.clone());
        } else if let Some(buds) = s.buds {
            parts.extend(buds.levels());
            if let Some((p, charging)) = buds.case.filter(|(p, _)| (0..=100).contains(p)) {
                parts.push(format!("Case {p}%{}", if charging { " ⚡" } else { "" }));
            }
        }
        if let Some(dock) = s.dock_text() {
            parts.push(format!("Dock {dock}"));
        }
        Self {
            glyph: s.kind.glyph(),
            charging: s.has_live_state() && s.shows_charging(),
            full: s.has_live_state() && s.shows_full(),
            name: if s.name.trim().is_empty() { s.kind.label() } else { s.name },
            via: s.via,
            percent: u8::try_from(s.percent).ok().filter(|v| *v <= 100),
            level: s.level_text,
            detail: parts.join(" · "),
            asleep: s.asleep,
            connected: s.connected,
            cached: s.awaiting_report,
        }
    }
}

impl Snapshot {
    pub fn ready(readings: Vec<DeviceStatus>) -> Self {
        let mut devices: Vec<_> = readings.into_iter().filter(|s| !s.is_system()).map(Device::from).collect();
        // Put batteries that need attention first. Receivers without a connected
        // peripheral still belong in the panel, below the actual readings.
        devices.sort_by_key(|d| (!d.connected, d.asleep || d.cached, d.percent.is_none() && d.level.is_empty(), d.charging || d.full, d.percent.unwrap_or(101)));
        Self { phase: Phase::Ready, devices }
    }

    fn failed() -> Self {
        Self { phase: Phase::Failed, devices: Vec::new() }
    }

    /// Only show current readings on the bar, never cached or sleeping devices.
    pub fn live(&self) -> impl Iterator<Item = &Device> {
        self.devices.iter().filter(|d| d.connected && !d.asleep && !d.cached && (d.percent.is_some() || !d.level.is_empty()))
    }
}

fn poll(rescan: bool) -> Snapshot {
    // BatteryHub manages its own WinRT apartment and BLE watcher on this thread.
    std::panic::catch_unwind(|| Snapshot::ready(batteryhub::device::poll_devices(rescan))).unwrap_or_else(|_| Snapshot::failed())
}

/// App::refresh_batteries serializes requests, including the manual refresh.
pub fn request(link: &Link, rescan: bool) {
    let reply = link.clone();
    if thread::Builder::new().name("batteryhub".into()).spawn(move || reply.send(Msg::Batteries(poll(rescan)))).is_err() {
        link.send(Msg::Batteries(Snapshot::failed()));
    }
}

/// The offscreen renderer runs in an STA. Use the same worker path as the bar.
pub fn preview() -> Snapshot {
    thread::spawn(|| poll(true)).join().unwrap_or_else(|_| Snapshot::failed())
}

#[cfg(test)]
mod tests {
    use super::*;
    use batteryhub::device::{Buds, DeviceKind};

    fn reading(percent: i32) -> DeviceStatus {
        DeviceStatus { percent, kind: DeviceKind::Mouse, ..Default::default() }
    }

    #[test]
    fn only_live_batteries_show_on_the_bar_and_the_lowest_comes_first() {
        let list = Snapshot::ready(vec![
            DeviceStatus { connected: false, ..reading(1) },
            DeviceStatus { awaiting_report: true, ..reading(2) },
            DeviceStatus { asleep: true, ..reading(3) },
            DeviceStatus { charging: true, ..reading(4) },
            DeviceStatus { kind: DeviceKind::Reading, ..reading(5) },
            reading(-1),
            reading(54),
            reading(14),
        ]);
        assert_eq!(list.devices.len(), 7);
        assert_eq!(list.live().filter_map(|d| d.percent).collect::<Vec<_>>(), [14, 54, 4]);
        assert!(!list.devices.last().unwrap().connected);
        let sleeping = Snapshot::ready(vec![DeviceStatus { asleep: true, charging: true, ..reading(3) }]);
        assert!(sleeping.live().next().is_none() && !sleeping.devices[0].charging);
        assert!(Snapshot::ready(vec![]).live().next().is_none());
    }

    #[test]
    fn unknown_levels_are_not_empty_batteries() {
        for invalid in [-1, 101, 256] {
            assert_eq!(Device::from(reading(invalid)).percent, None);
        }
        assert_eq!(Device::from(reading(0)).percent, Some(0));
        let full = Device::from(DeviceStatus { charging: true, ..reading(100) });
        assert!(full.full && !full.charging);
        let list = Snapshot::ready(vec![reading(-1), DeviceStatus { charging: true, ..reading(72) }]);
        assert_eq!(list.live().next().unwrap().percent, Some(72));
        let coarse = Device::from(DeviceStatus { level_text: "Low".into(), ..reading(25) });
        assert_eq!(coarse.level, "Low");
    }

    #[test]
    fn earbuds_preserve_split_readings_and_charging_case() {
        let buds = Buds { left: 73, right: 62, case: Some((94, false)), ..Default::default() };
        let d = Device::from(DeviceStatus { buds: Some(buds), kind: DeviceKind::Earbuds, ..reading(62) });
        assert_eq!(d.detail, "L: 73%, R: 62% · Case 94%");
        assert_eq!(d.name, "Earbuds");
    }
}
