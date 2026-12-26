//! The battery monitor runs independently of the taskbar and updater in BatteryHub.
use crate::jobs::{Link, Msg};
use batteryhub::DeviceStatus;
use std::borrow::Cow;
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

// BatteryHub's library returns English driver strings. Keep the original snapshot
// so changing Smooth's language never requires polling a device again.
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
