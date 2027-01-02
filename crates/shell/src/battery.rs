//! The battery monitor runs independently of the taskbar and updater in BatteryHub.
use crate::jobs::{Link, Msg};
use batteryhub::DeviceStatus;
use std::borrow::Cow;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Default, PartialEq, Eq)]
enum Poll {
    #[default]
    Idle,
    Running,
    // The device library has process-wide caches. Wait for this call to exit
    // before starting another, but never publish its pre-reset readings.
    Obsolete,
}

#[derive(Default)]
pub struct Monitor {
    poll: Poll,
    next: Option<Instant>,
    last_attempt: Option<Instant>,
}

impl Monitor {
    pub fn busy(&self) -> bool {
        self.poll != Poll::Idle
    }

    pub fn reset(&mut self) {
        if self.busy() {
            self.poll = Poll::Obsolete;
        }
        self.next = None;
        self.last_attempt = None;
    }

    /// One plug-in can generate many broadcasts, including changes unrelated
    /// to batteries. Keep the first deadline and limit automatic extra reads.
    pub fn devices_changed(&mut self, now: Instant) {
        let settle = now + Duration::from_secs(2);
        let at = self.last_attempt.map_or(settle, |last| settle.max(last + Duration::from_secs(15)));
        self.next = Some(self.next.map_or(at, |t| t.min(at)));
    }

    pub fn deadline(&mut self, now: Instant, active: bool) -> Option<Instant> {
        if !active || self.busy() {
            return None;
        }
        Some(*self.next.get_or_insert(now + Duration::from_millis(250)))
    }

    pub fn start(&mut self, now: Instant, manual: bool, idle: bool) -> bool {
        if self.busy() || (!manual && self.next.is_some_and(|t| t > now)) {
            return false;
        }
        // A broadcast storm must not shorten the idle backoff either.
        self.last_attempt = Some(now);
        if !manual && idle {
            self.next = Some(now + Duration::from_secs(10));
            return false;
        }
        self.next = None;
        self.poll = Poll::Running;
        true
    }

    pub fn finish(&mut self, now: Instant) -> bool {
        if std::mem::take(&mut self.poll) != Poll::Running {
            return false;
        }
        // A device may have been attached while the previous list was read.
        self.next.get_or_insert(now + Duration::from_secs(60));
        true
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Loading,
    Ready,
    Failed,
}

#[derive(Default, PartialEq, Eq)]
pub struct Snapshot {
    pub phase: Phase,
    pub devices: Vec<Device>,
}

/// Only presentation data crosses back to the UI. In particular, hardware IDs,
/// receiver keys and paths are not part of the shell state or saved profile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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

// BatteryHub's library returns English driver strings. Keep the original snapshot
// so changing Opal's language never requires polling a device again.
impl Device {
    pub fn display_name(&self, ru: bool) -> Cow<'_, str> {
        let name = self.name.as_str();
        if !ru {
            return name.into();
        }
        // Only translate generic fallback names, never parts of a product name.
        match name {
            "Mouse" => "Мышь",
            "Headset" => "Гарнитура",
            "Keyboard" => "Клавиатура",
            "Controller" => "Геймпад",
            "Phone" => "Телефон",
            "Microphone" => "Микрофон",
            "Earbuds" => "Наушники",
            "Speaker" => "Колонка",
            "Device" => "Устройство",
            "Bluetooth device" => "Устройство Bluetooth",
            "Wireless device" => "Беспроводное устройство",
            "Wireless keyboard" => "Беспроводная клавиатура",
            "Wireless mouse" => "Беспроводная мышь",
            "Wireless gaming mouse" => "Беспроводная игровая мышь",
            "Logitech wireless device" => "Беспроводное устройство Logitech",
            "Corsair wireless device" => "Беспроводное устройство Corsair",
            "Redragon wireless device" => "Беспроводное устройство Redragon",
            "Razer device" => "Устройство Razer",
            "Xbox controller" => "Геймпад Xbox",
            "Xbox headset" => "Гарнитура Xbox",
            "Flydigi controller" => "Геймпад Flydigi",
            "GameSir controller" => "Геймпад GameSir",
            "8BitDo controller" => "Геймпад 8BitDo",
            "BIGBIG WON controller" => "Геймпад BIGBIG WON",
            _ => {
                if let Some(slot) = name.strip_prefix("Xbox controller ").and_then(|n| n.parse::<u8>().ok()) {
                    return format!("Геймпад Xbox {slot}").into();
                }
                // Unknown mice may be identified only by a four-digit product
                // code or a vendor:product pair. Leave any other suffix intact.
                for (prefix, label) in [("Mouse ", "Мышь"), ("Wireless mouse ", "Беспроводная мышь")] {
                    if let Some(code) = name.strip_prefix(prefix) {
                        if matches!(code.len(), 4 | 9) && code.split(':').all(|hex| hex.len() == 4 && hex.bytes().all(|c| c.is_ascii_hexdigit())) {
                            return format!("{label} {code}").into();
                        }
                    }
                }
                name
            }
        }
        .into()
    }

    pub fn connection(&self, ru: bool) -> &str {
        if !ru {
            return &self.via;
        }
        match self.via.as_str() {
            "2.4 GHz" => "2,4 ГГц",
            "2.4 GHz receiver" => "Приёмник 2,4 ГГц",
            "2.4 GHz dongle" => "Адаптер 2,4 ГГц",
            "USB cable" => "USB-кабель",
            "USB cable, charging" => "Зарядка по USB",
            "Logitech receiver" => "Приёмник Logitech",
            "Razer receiver" => "Приёмник Razer",
            "Corsair receiver" => "Приёмник Corsair",
            "NearLink receiver" => "Приёмник NearLink",
            "USB base station" => "Базовая станция USB",
            "UWB base station" => "Базовая станция UWB",
            "Wireless adapter" => "Беспроводной адаптер",
            other => other,
        }
    }

    pub fn details(&self, ru: bool) -> Cow<'_, str> {
        if !ru || self.detail.is_empty() {
            return self.detail.as_str().into();
        }
        if !self.detail.contains(" · ") {
            return russian_detail(&self.detail);
        }
        self.detail.split(" · ").map(russian_detail).collect::<Vec<_>>().join(" · ").into()
    }
}

fn russian_detail(part: &str) -> Cow<'_, str> {
    match part {
        "fully charged" => "Полностью заряжено",
        "charging" => "Идёт зарядка",
        "on power" => "Питание от сети",
        "approximate" => "Приблизительный заряд",
        "Dock full" => "Док-станция заряжена",
        "Phone Link" => "Связь с телефоном",
        "Phone Link: waiting for sync" => "Связь с телефоном · Синхронизация…",
        "USB cable attached; battery last read from receiver (cached). Charging inferred" => "Возможна зарядка · Последний замер",
        "USB cable attached; battery unknown. Charging inferred" => "Возможна зарядка · Заряд неизвестен",
        "USB cable attached; battery read from receiver. Charging inferred" => "Возможна зарядка · Данные приёмника",
        "Last known receiver battery level (cached)" => "Последние данные приёмника",
        // AirPods, Fast Pair and Buds use different separators. Keep the original
        // percentages, missing sides and independent charging indicators.
        s if ["L ", "L: ", "R ", "R: ", "case ", "Case "].iter().any(|label| s.starts_with(label)) => {
            return s.replace('L', "Л").replace('R', "П").replace("case ", "кейс ").replace("Case ", "Кейс ").into();
        }
        s => {
            if let Some(p) = s.strip_prefix("Dock ").and_then(|v| v.strip_suffix(", charging")) {
                return format!("Док-станция {p}, заряжается").into();
            }
            if let Some(m) = s.strip_prefix("Phone Link: reading from ").and_then(|v| v.strip_suffix(" min ago")) {
                return format!("Связь с телефоном · {m} мин назад").into();
            }
            if let Some(protocol) = s.strip_prefix("Auto-detected (").and_then(|v| v.strip_suffix(" protocol)")) {
                return format!("Обнаружен протокол {protocol}").into();
            }
            if let Some((mv, level)) = s.split_once(" mV, level ") {
                return format!("{mv} мВ, уровень {level}").into();
            }
            if let Some(code) = s.strip_prefix("state ") {
                return format!("Состояние {code}").into();
            }
            s
        }
    }
    .into()
}

// Device-supplied labels also appear in tooltips and accessibility names.
// Keep them single-line and prevent direction overrides from affecting the
// charge level or the next device. Bound the work even for a malformed label.
fn label(text: String, limit: usize) -> String {
    // Keep ordinary driver strings (including intentional spacing) in place.
    if text.len() <= limit && text.capacity() <= limit * 4 && text.trim() == text && text.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return text;
    }
    let mut result = String::new();
    let mut space = false;
    for c in text.chars().take(limit) {
        if matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}') {
            continue;
        }
        if c.is_control() || c.is_whitespace() {
            space = !result.is_empty();
            continue;
        }
        if space {
            result.push(' ');
            space = false;
        }
        result.push(c);
    }
    result
}

fn percent(value: i32) -> i32 {
    if (0..=100).contains(&value) {
        value
    } else {
        -1
    }
}

impl From<DeviceStatus> for Device {
    fn from(mut s: DeviceStatus) -> Self {
        // Normalize before asking the library for charge flags: an invalid
        // value above 100 would otherwise turn into a full battery.
        s.percent = percent(s.percent);
        s.dock_percent = s.dock_percent.filter(|p| (0..=100).contains(p));
        let detail = label(std::mem::take(&mut s.detail), 256);
        let mut parts = Vec::new();
        if !detail.is_empty() {
            parts.push(detail);
        } else if let Some(mut buds) = s.buds {
            buds.left = percent(buds.left);
            buds.right = percent(buds.right);
            parts.extend(buds.levels());
            if let Some((p, charging)) = buds.case.filter(|(p, _)| (0..=100).contains(p)) {
                parts.push(format!("Case {p}%{}", if charging { " ⚡" } else { "" }));
            }
        }
        if let Some(dock) = s.dock_text() {
            parts.push(format!("Dock {dock}"));
        }
        let charging = s.has_live_state() && s.shows_charging();
        let full = s.has_live_state() && s.shows_full();
        let name = label(s.name, 128);
        Self {
            glyph: s.kind.glyph(),
            charging,
            full,
            name: if name.is_empty() { s.kind.label() } else { name },
            via: label(s.via, 64),
            percent: u8::try_from(s.percent).ok(),
            level: label(s.level_text, 64),
            detail: parts.join(" · "),
            asleep: s.asleep,
            connected: s.connected,
            cached: s.awaiting_report,
        }
    }
}

impl Snapshot {
    /// Only the open widget shows the busy indicator. An unchanged background
    /// reading should not rebuild the bar or replace all of its strings.
    pub fn accept(&mut self, next: Self, widget_open: bool) -> bool {
        if *self == next {
            return widget_open;
        }
        *self = next;
        true
    }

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
    fn reconnects_coalesce_without_postponing_the_first_deadline() {
        let mut m = Monitor::default();
        let t = Instant::now();
        assert!(m.start(t, true, false));
        assert!(m.finish(t));
        assert_eq!(m.deadline(t, true), Some(t + Duration::from_secs(60)));
        for i in 1..=1000 {
            m.devices_changed(t + Duration::from_millis(i));
        }
        let first = t + Duration::from_secs(15);
        assert_eq!(m.deadline(t, true), Some(first));
        assert!(!m.start(t, false, false));
        assert!(m.start(first, false, false));
        assert!(!m.start(first, true, false));
        let later = first + Duration::from_secs(22);
        m.devices_changed(later);
        assert_eq!(m.deadline(later, true), None);
        assert!(m.finish(later));
        assert_eq!(m.deadline(later, true), Some(later + Duration::from_secs(2)));
    }

    #[test]
    fn reset_rejects_late_readings_without_overlapping_workers() {
        let mut m = Monitor::default();
        let t = Instant::now();
        assert!(m.start(t, true, false));
        m.reset();
        m.reset();
        assert!(m.busy());
        assert!(!m.start(t, true, false));
        assert!(!m.finish(t));
        assert!(!m.busy());
        assert_eq!(m.deadline(t, false), None);
        let next = m.deadline(t, true).unwrap();
        assert_eq!(next, t + Duration::from_millis(250));
        assert!(m.start(next, false, false));
        m.reset();
        m.devices_changed(next);
        assert!(!m.finish(next));
        let resume = next + Duration::from_secs(2);
        assert_eq!(m.deadline(next, true), Some(resume));
        assert!(m.start(resume, false, false));
        assert!(m.finish(resume));
    }

    #[test]
    fn hidden_or_idle_does_not_poll_and_manual_refresh_can_skip_the_wait() {
        let mut m = Monitor::default();
        let t = Instant::now();
        m.devices_changed(t);
        let due = t + Duration::from_secs(2);
        assert_eq!(m.deadline(due, false), None);
        assert_eq!(m.deadline(due, true), Some(due));
        assert!(!m.start(due, false, true));
        m.devices_changed(due);
        assert_eq!(m.deadline(due, true), Some(due + Duration::from_secs(10)));
        assert!(m.start(due, true, true));
        assert!(m.finish(due));
        assert_eq!(m.deadline(due, true), Some(due + Duration::from_secs(60)));
    }

    #[test]
    fn device_labels_cannot_reorder_or_overflow_the_tooltip() {
        let d = Device::from(DeviceStatus {
            name: " \tŁódź\r\n  Мышь\u{202e} X\u{2069} ".into(),
            via: "USB\0cable".into(),
            level_text: "\u{2066}Low\u{2069}".into(),
            detail: "🔋".repeat(10_000),
            ..reading(20)
        });
        assert_eq!(d.name, "Łódź Мышь X");
        assert_eq!(d.via, "USB cable");
        assert_eq!(d.level, "Low");
        assert_eq!(d.detail.chars().count(), 256);
        let unnamed = Device::from(DeviceStatus { name: "\u{202e}\r\n\0 ".into(), ..reading(73) });
        assert_eq!(unnamed.name, "Mouse");
    }

    #[test]
    fn invalid_percentages_do_not_claim_full_charge_or_leak_into_details() {
        let buds = Buds { left: 101, right: 0, case: Some((300, true)), ..Default::default() };
        for invalid in [-5, 101, i32::MAX] {
            let d = Device::from(DeviceStatus { buds: Some(buds), dock_percent: Some(invalid), charging: true, ..reading(invalid) });
            assert_eq!(d.percent, None);
            assert!(d.charging && !d.full);
            assert_eq!(d.detail, "L: –, R: 0%");
        }
        let d = Device::from(DeviceStatus { full: true, dock_percent: Some(100), ..reading(-1) });
        assert!(d.full);
        assert_eq!(d.detail, "Dock full");
    }

    #[test]
    fn identical_background_readings_keep_the_existing_snapshot() {
        let snapshot = || Snapshot::ready(vec![reading(55)]);
        let mut hub = Snapshot::default();
        assert!(hub.accept(snapshot(), false));
        let previous = hub.devices.as_ptr();
        assert!(!hub.accept(snapshot(), false));
        assert_eq!(hub.devices.as_ptr(), previous);
        assert!(hub.accept(snapshot(), true));
        assert_eq!(hub.devices.as_ptr(), previous);
        assert!(hub.accept(Snapshot::ready(vec![reading(54)]), false));
        assert_eq!(hub.live().next().unwrap().percent, Some(54));
        assert!(hub.accept(Snapshot::failed(), false));
        assert!(!hub.accept(Snapshot::failed(), false));
        assert!(hub.accept(Snapshot::ready(vec![]), false));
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
        assert_eq!(d.display_name(true), "Наушники");
        assert_eq!(d.details(true), "Л: 73%, П: 62% · Кейс 94%");
        assert_eq!(d.details(false), d.detail);
        assert_eq!(d.display_name(false), d.name);
    }

    #[test]
    fn changing_language_keeps_device_names_and_original_readings() {
        let d = Device::from(DeviceStatus { name: "Mouse Pro XL".into(), via: "2.4 GHz receiver".into(), dock_percent: Some(64), ..reading(93) });
        assert_eq!(d.display_name(true), d.name);
        assert_eq!(d.connection(true), "Приёмник 2,4 ГГц");
        assert_eq!(d.details(true), "Док-станция 64%, заряжается");
        assert_eq!(d.connection(false), "2.4 GHz receiver");
        assert_eq!(d.details(false), "Dock 64%, charging");
        let headset = Device { name: "Headset X".into(), via: "2.4 GHz dongle".into(), ..Default::default() };
        assert_eq!(headset.connection(true), "Адаптер 2,4 ГГц");
        assert_eq!(headset.display_name(true), headset.name);
        let controller = Device { name: "Xbox controller 2".into(), via: "Bluetooth".into(), ..Default::default() };
        assert_eq!(controller.display_name(true), "Геймпад Xbox 2");
        assert_eq!(controller.connection(true), "Bluetooth");
        assert_eq!(controller.display_name(false), "Xbox controller 2");
        let mouse = Device { name: "Mouse ABCD:0123".into(), ..Default::default() };
        assert_eq!(mouse.display_name(true), "Мышь ABCD:0123");
    }

    #[test]
    fn russian_driver_details_keep_values_and_unknown_formats() {
        for (en, ru) in [
            ("L 72%⚡  R –  case 19%", "Л 72%⚡  П –  кейс 19%"),
            ("R 56% ⚡, case 33%", "П 56% ⚡, кейс 33%"),
            ("case 72% ⚡", "кейс 72% ⚡"),
            ("Phone Link: reading from 12 min ago", "Связь с телефоном · 12 мин назад"),
            ("Auto-detected (NuPhy protocol)", "Обнаружен протокол NuPhy"),
            ("3890 mV, level 3/5", "3890 мВ, уровень 3/5"),
            ("Vendor status 12", "Vendor status 12"),
        ] {
            assert_eq!(russian_detail(en), ru);
        }
    }
}
