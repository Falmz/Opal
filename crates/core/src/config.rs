//! Settings. One TOML file; anything missing or wrong falls back to its default.
use crate::color::{rgb, Color, Palette};
use crate::feeds::Town;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

macro_rules! choice {
    ($(#[$m:meta])* $n:ident { $($v:ident),+ }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub enum $n { #[default] $($v),+ }
        impl $n { pub const ALL: &'static [$n] = &[$($n::$v),+]; }
    };
}

mod typing;
pub use typing::{Typing, TypingAccept, TypingEffect};

choice!(Edge { Bottom, Top });
choice!(IconStyle { Original, Smooth, Wallpaper, Accent });
choice!(
    /// Which open apps the bar of a screen shows, when there is one on every screen. `MainAndOwn`: all of them on the
    /// main one, elsewhere those with a window there. `Own`: on each those with a window there; pins stay on the main one.
    AppsOn { Everywhere, MainAndOwn, Own }
);
choice!(
    /// When the bar leaves by itself.
    Hide { Never, Covered, Always }
);
choice!(
    /// Which limit of an account stands for all of them.
    Number { Fullest, Session, Week }
);
choice!(
    /// What the numbers and rings of the AI limits stand for.
    Count { Left, Used }
);
choice!(
    /// How much of the AI limits the bar shows: only rings, one inside the other, or also words.
    Detail { Rings, Numbers, Names }
);
choice!(
    /// Which news of the agents in T3 Code the pill tells: none, only when one cannot go on alone, or also when one is done.
    Agents { Off, Needed, All }
);
choice!(
    /// Where an AI account is shown.
    Seat { Bar, Panel, Hidden }
);
choice!(
    /// What the disk island tells: the space that is left, or how busy the drive is.
    DiskShows { Free, Activity }
);
choice!(Glass { Live, Wallpaper, Solid });
choice!(Theme { Dark, Light, Auto });
choice!(MotionStyle { Springy, Calm });
choice!(MotionSpeed { Normal, Relaxed, Snappy });
choice!(Clock { Auto, H24, H12 });
choice!(Units { Celsius, Fahrenheit });
choice!(Lang { Auto, En, Pl, Ru });

impl Lang {
    pub fn resolve(self, system: Lang) -> Self {
        if self == Self::Auto {
            system
        } else {
            self
        }
    }
}
choice!(Size { Normal, Small, Large, Larger });
choice!(Engine { Google, DuckDuckGo, Bing, Brave });
choice!(QuickTile { Quiet, Focus, Theme, Screenshot, Picker, NightLight, Cast, Accessibility, Region, Full, Text, Qr, Record, AlwaysOnTop });

impl QuickTile {
    /// Keep the original eight actions for new and existing profiles alike.
    pub const DEFAULT: &'static [QuickTile] = Self::ALL.split_at(8).0;
}

impl Size {
    pub fn factor(self) -> f32 {
        match self {
            Size::Small => 0.88,
            Size::Normal => 1.0,
            Size::Large => 1.14,
            Size::Larger => 1.3,
        }
    }
}

impl Engine {
    pub fn url(self, q: &str) -> String {
        let base = match self {
            Engine::Google => "https://www.google.com/search?q=",
            Engine::DuckDuckGo => "https://duckduckgo.com/?q=",
            Engine::Bing => "https://www.bing.com/search?q=",
            Engine::Brave => "https://search.brave.com/search?q=",
        };
        format!("{base}{}", crate::search::encode(q))
    }
    pub fn name(self) -> &'static str {
        match self {
            Engine::Google => "Google",
            Engine::DuckDuckGo => "DuckDuckGo",
            Engine::Bing => "Bing",
            Engine::Brave => "Brave",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Island {
    Status,
    Pill,
    Apps,
    Memory,
    Cpu,
    Disk,
    Network,
    BatteryHub,
    Ai,
    Github,
    ScreenTime,
    AlwaysOnTop,
    Wallpaper,
    Tray,
}

impl Island {
    pub const ALL: &'static [Island] = &[
        Island::Status,
        Island::Pill,
        Island::Apps,
        Island::Memory,
        Island::Cpu,
        Island::Disk,
        Island::Network,
        Island::BatteryHub,
        Island::Ai,
        Island::Github,
        Island::ScreenTime,
        Island::AlwaysOnTop,
        Island::Wallpaper,
        Island::Tray,
    ];
    /// The pill and the apps are the bar itself; the rest can be switched off.
    pub fn fixed(self) -> bool {
        matches!(self, Island::Pill | Island::Apps | Island::Status)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Ordered quick actions. An explicit empty list hides all tiles.
    pub quick_tiles: Vec<QuickTile>,
    pub general: General,
    pub look: Look,
    pub bar: Bar,
    /// Only displays that opted out of the shared bar have an entry.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub monitor_bars: BTreeMap<String, MonitorBar>,
    pub home: Home,
    pub weather: WeatherCfg,
    pub search: SearchCfg,
    pub alerts: Alerts,
    pub games: Games,
    pub feeds: Feeds,
    pub ai: Ai,
    pub typing: Typing,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            quick_tiles: QuickTile::DEFAULT.to_vec(),
            general: General::default(),
            look: Look::default(),
            bar: Bar::default(),
            monitor_bars: BTreeMap::new(),
            home: Home::default(),
            weather: WeatherCfg::default(),
            search: SearchCfg::default(),
            alerts: Alerts::default(),
            games: Games::default(),
            feeds: Feeds::default(),
            ai: Ai::default(),
            typing: Typing::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    pub language: Lang,
    pub name: String,
    pub size: Size,
    pub replace_taskbar: bool,
    pub win_key: bool,
    pub alt_tab: bool,
    pub media_keys: bool,
    /// Win+V opens our list of copied things.
    pub clips_key: bool,
    pub clock: Clock,
    pub week_starts_monday: bool,
    pub welcomed: bool,
    /// Ask GitHub for new versions.
    pub updates: bool,
    /// Install new versions while idle. Only effective when update checks are enabled.
    pub auto_install: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub theme: Theme,
    pub glass: Glass,
    /// Independent of the day/night palette and the source of the backdrop.
    pub liquid_glass: bool,
    /// Strength of the refracted edge as a percentage.
    pub refraction: u8,
    /// 0.3 (clear) – 0.95 (nearly solid).
    pub tint: f32,
    /// `#rrggbb`; empty follows the wallpaper.
    pub accent: String,
    /// Colour the entire interface from the wallpaper, independently of the icon style.
    pub wallpaper_engine: bool,
    /// Only explicitly edited colours are stored so the other roles can keep following the theme.
    pub colors: BTreeMap<String, String>,
    pub font: String,
    pub style: MotionStyle,
    pub speed: MotionSpeed,
    pub marquee: bool,
    pub album_colour: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bar {
    pub edge: Edge,
    pub order: Vec<Island>,
    pub all_screens: bool,
    /// Only with a bar on every screen.
    pub apps_on: AppsOn,
    /// Open panels beside the bar without moving its islands.
    pub floating_panels: bool,
    pub hide: Hide,
    /// Only while the bar never hides.
    pub reserve_space: bool,
    /// App icon size in device-independent pixels.
    pub icon_size: f32,
    pub icon_opacity: f32,
    pub panel_opacity: f32,
    /// How app icons are drawn on the bar. Custom icon files are kept in `icons`.
    pub icon_style: IconStyle,
    /// In wallpaper mode, prefer Wallpaper Engine's preview on each screen when available.
    pub wallpaper_engine: bool,
    pub magnify: bool,
    pub middle_click_closes: bool,
    pub labels: bool,
    pub disk: DiskShows,
    /// App ids. `None` until the first change: then the taskbar's own pins are used.
    pub pins: Option<Vec<String>>,
    pub hidden_apps: Vec<String>,
    pub icons: BTreeMap<String, String>,
    pub start_pins: Option<Vec<String>>,
    /// Persistent notification icon identities, in the order they were pinned.
    pub tray_pins: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MonitorBar {
    pub bar: Bar,
    pub size: Size,
    pub enabled: bool,
}

impl Bar {
    fn repair(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.order.retain(|i| seen.insert(*i));
        for (must, at) in [(Island::Pill, self.order.len() / 2), (Island::Status, 0), (Island::Apps, usize::MAX)] {
            if !self.order.contains(&must) {
                self.order.insert(at.min(self.order.len()), must);
            }
        }
        for opacity in [&mut self.panel_opacity, &mut self.icon_opacity] {
            *opacity = if opacity.is_finite() { opacity.clamp(0.0, 1.0) } else { 1.0 };
        }
        self.icon_size = if self.icon_size.is_finite() { self.icon_size.clamp(Bar::ICON_SIZE_MIN, Bar::ICON_SIZE_MAX).round() } else { 26.0 };
    }
    pub fn toggle_tray_pin(&mut self, key: &str) {
        if self.tray_pins.iter().any(|k| k == key) {
            self.tray_pins.retain(|k| k != key);
        } else {
            self.tray_pins.push(key.to_owned());
            if !self.order.contains(&Island::Tray) {
                let at = self.order.iter().position(|i| *i == Island::Status).unwrap_or(0);
                self.order.insert(at, Island::Tray);
            }
        }
    }
}

impl Bar {
    pub const ICON_SIZE_MIN: f32 = 16.0;
    pub const ICON_SIZE_MAX: f32 = 32.0;
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Home {
    pub media: bool,
    pub timer: bool,
    pub stash: bool,
    pub todo: bool,
    pub notifications: bool,
    pub calendar: bool,
    pub focus_minutes: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WeatherCfg {
    pub town: Option<Town>,
    pub units: Units,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchCfg {
    pub engine: Engine,
    pub files: bool,
    pub recent: bool,
    /// Every app below the pins in Start; without it the search still finds them.
    pub all_apps: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Alerts {
    pub do_not_disturb: bool,
    pub in_pill: bool,
    pub codes: bool,
    pub seconds: u32,
    pub agents: Agents,
    /// Screenshots wait in the pill for a moment, to be dragged somewhere.
    pub shots: bool,
    /// Copy recognised text alongside a region or full-screen screenshot.
    pub shot_text: bool,
    pub muted: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Games {
    pub step_aside: bool,
    pub exes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Feeds {
    pub github: String,
    pub calendars: Vec<String>,
    pub clipboard: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ai {
    /// Read what T3 Code knows.
    pub t3: bool,
    pub codex: bool,
    /// Files and https addresses with numbers of one's own.
    pub sources: Vec<String>,
    pub number: Number,
    pub count: Count,
    pub detail: Detail,
    pub warn: bool,
    /// By account. For the others see `usage::seats`.
    pub accounts: BTreeMap<String, Seat>,
}

impl Default for General {
    fn default() -> Self {
        Self {
            language: Lang::Auto,
            name: String::new(),
            size: Size::Normal,
            replace_taskbar: true,
            win_key: true,
            alt_tab: true,
            media_keys: true,
            clips_key: true,
            clock: Clock::Auto,
            week_starts_monday: true,
            welcomed: false,
            updates: true,
            auto_install: true,
        }
    }
}
impl Look {
    /// Radius on the downsampled wallpaper. Leave enough detail for the
    /// curved edge to pick up local colours without exposing sharp text.
    pub fn wallpaper_blur(&self) -> usize {
        if self.liquid_glass {
            3
        } else {
            9
        }
    }

    /// A valid greyscale preview is distinct from an unavailable Wallpaper Engine project.
    pub fn palette(&self, dark: bool, desktop: Color, engine: Option<Option<Color>>, windows: Option<u32>) -> Palette {
        let mut palette = if self.wallpaper_engine {
            let source = engine.unwrap_or(Some(desktop)).unwrap_or(rgb(0x909090));
            Palette::wallpaper(dark, source, self.tint)
        } else {
            let accent = match self.accent.as_str() {
                "windows" => windows.map(|c| crate::color::readable(rgb(c))),
                s => Color::parse(s),
            };
            Palette::new(dark, accent.unwrap_or(desktop), self.tint)
        };
        if self.liquid_glass {
            palette.liquid_glass();
        }
        for key in Palette::KEYS {
            if let Some(color) = self.colors.get(key).and_then(|value| Color::parse_rgba(value)) {
                palette.set(key, color);
            }
        }
        palette
    }
}

impl Default for Look {
    fn default() -> Self {
        Self {
            theme: Theme::Auto,
            glass: Glass::Live,
            liquid_glass: false,
            refraction: 70,
            tint: 0.62,
            accent: String::new(),
            wallpaper_engine: false,
            colors: BTreeMap::new(),
            font: String::new(),
            style: MotionStyle::Springy,
            speed: MotionSpeed::Normal,
            marquee: true,
            album_colour: true,
        }
    }
}
impl Default for Bar {
    fn default() -> Self {
        use Island::*;
        Self {
            edge: Edge::Bottom,
            order: vec![Disk, Memory, Cpu, BatteryHub, Status, Pill, Apps, Ai],
            all_screens: true,
            apps_on: AppsOn::Everywhere,
            floating_panels: false,
            hide: Hide::Never,
            reserve_space: true,
            icon_size: 26.0,
            icon_opacity: 1.0,
            panel_opacity: 1.0,
            icon_style: IconStyle::Original,
            wallpaper_engine: true,
            magnify: true,
            middle_click_closes: false,
            labels: true,
            disk: DiskShows::Free,
            pins: None,
            hidden_apps: vec![],
            icons: BTreeMap::new(),
            start_pins: None,
            tray_pins: vec![],
        }
    }
}
impl Default for Home {
    fn default() -> Self {
        Self { media: true, timer: true, stash: true, todo: true, notifications: true, calendar: true, focus_minutes: 25 }
    }
}
impl Default for WeatherCfg {
    fn default() -> Self {
        Self { town: None, units: Units::Celsius }
    }
}
impl Default for SearchCfg {
    fn default() -> Self {
        Self { engine: Engine::Google, files: true, recent: true, all_apps: true }
    }
}
impl Default for Alerts {
    fn default() -> Self {
        Self { do_not_disturb: false, in_pill: true, codes: true, seconds: 6, agents: Agents::Off, shots: true, shot_text: false, muted: vec![] }
    }
}
impl Default for Games {
    fn default() -> Self {
        Self { step_aside: true, exes: vec![] }
    }
}
impl Default for Feeds {
    fn default() -> Self {
        Self { github: String::new(), calendars: vec![], clipboard: true }
    }
}

impl Default for Ai {
    fn default() -> Self {
        Self { t3: true, codex: true, sources: vec![], number: Number::Fullest, count: Count::Left, detail: Detail::Rings, warn: true, accounts: BTreeMap::new() }
    }
}
impl Ai {
    /// What to show for a limit of which this share, 0–1, is used.
    pub fn shown(&self, used: f32) -> f32 {
        match self.count {
            Count::Left => 1.0 - used,
            Count::Used => used,
        }
    }
}
impl Config {
    pub fn bars(&self) -> impl Iterator<Item = &Bar> {
        std::iter::once(&self.bar).chain(self.monitor_bars.values().map(|m| &m.bar))
    }
    pub fn needs_engine(&self) -> bool {
        self.look.wallpaper_engine || self.bars().any(|b| b.icon_style == IconStyle::Wallpaper && b.wallpaper_engine)
    }
    pub fn profile(&mut self, key: &str) -> &mut MonitorBar {
        self.monitor_bars.entry(key.to_owned()).or_insert_with(|| {
            let mut bar = self.bar.clone();
            // The Start menu and the default for newly connected displays stay global.
            bar.start_pins = None;
            bar.all_screens = true;
            MonitorBar { bar, size: self.general.size, enabled: self.bar.all_screens }
        })
    }
    /// Reuse the bar controls for a single screen. Only the bar and its scale
    /// can flow back out of the editing context.
    pub fn edit_profile(&mut self, key: &str, f: impl FnOnce(&mut Config)) {
        let p = self.profile(key);
        let mut scope = Config { bar: std::mem::take(&mut p.bar), ..Default::default() };
        scope.general.size = p.size;
        f(&mut scope);
        p.bar = scope.bar;
        p.size = scope.general.size;
    }

    /// Keep the original's order readable by versions that don't know the BatteryHub island.
    pub const FILE: &'static str = "config-batteryhub.toml";

    pub fn for_shell(dir: &Path) -> Config {
        Self::try_for_shell(dir).unwrap_or_else(|_| Self::recovery())
    }

    pub(crate) fn recovery() -> Config {
        // Do not silently enable history or automatic installation when
        // the user's settings could not be read.
        let mut cfg = Self::default();
        cfg.feeds.clipboard = false;
        cfg.general.auto_install = false;
        cfg
    }

    pub(crate) fn try_for_shell(dir: &Path) -> std::io::Result<Config> {
        let path = dir.join(Self::FILE);
        if path.try_exists()? {
            return Ok(Self::try_load(&path)?.unwrap_or_else(Self::recovery));
        }
        // Read the existing profile without ever writing to it, even if its TOML is broken.
        Ok(crate::store::import(&dir.join("config.toml"), Self::from_original)?.unwrap_or_default())
    }

    fn from_original(text: &str) -> Config {
        let Some(mut c) = Self::parse_profile(text) else { return Self::recovery() };
        let order = &mut c.bar.order;
        if !order.contains(&Island::BatteryHub) {
            let at = order.iter().position(|i| matches!(i, Island::Status | Island::Tray)).unwrap_or(0);
            order.insert(at, Island::BatteryHub);
        }
        c
    }

    /// One bad value must not throw away the whole file, so each section is read on its own.
    pub fn parse(text: &str) -> Config {
        let Ok(t) = text.parse::<toml::Table>() else { return Config::default() };
        Self::from_table(t)
    }
    fn from_table(t: toml::Table) -> Config {
        fn section<T: for<'a> Deserialize<'a> + Default + Serialize>(t: &toml::Table, k: &str) -> T {
            let Some(v) = t.get(k) else { return T::default() };
            if let Ok(x) = v.clone().try_into() {
                return x;
            }
            // Drop the keys that do not parse, keep the rest.
            let mut good = toml::Table::new();
            for (key, val) in v.as_table().into_iter().flatten() {
                let mut one = toml::Table::new();
                one.insert(key.clone(), val.clone());
                if toml::Value::Table(one).try_into::<T>().is_ok() {
                    good.insert(key.clone(), val.clone());
                }
            }
            toml::Value::Table(good).try_into().unwrap_or_default()
        }
        let mut c = Config {
            quick_tiles: t.get("quick_tiles").and_then(|v| v.clone().try_into().ok()).unwrap_or_else(|| QuickTile::DEFAULT.to_vec()),
            general: section(&t, "general"),
            look: section(&t, "look"),
            bar: section(&t, "bar"),
            monitor_bars: section(&t, "monitor_bars"),
            home: section(&t, "home"),
            weather: section(&t, "weather"),
            search: section(&t, "search"),
            alerts: section(&t, "alerts"),
            games: section(&t, "games"),
            feeds: section(&t, "feeds"),
            ai: section(&t, "ai"),
            typing: section(&t, "typing"),
        };
        // A missing switch is normal in older profiles. A malformed one
        // must not implicitly opt the user back in.
        let invalid_switch = |section: &str, key: &str| t.get(section).is_some_and(|s| !s.is_table() || s.get(key).is_some_and(|v| !v.is_bool()));
        if invalid_switch("feeds", "clipboard") {
            c.feeds.clipboard = false;
        }
        if invalid_switch("general", "updates") || invalid_switch("general", "auto_install") {
            c.general.auto_install = false;
        }
        c.typing.normalize_lists();
        c.repair();
        c
    }
    pub fn repair(&mut self) {
        let mut seen = [false; QuickTile::ALL.len()];
        self.quick_tiles.retain(|tile| !std::mem::replace(&mut seen[*tile as usize], true));
        self.bar.repair();
        for profile in self.monitor_bars.values_mut() {
            profile.bar.repair();
            profile.bar.start_pins = None;
        }
        self.look.tint = if self.look.tint.is_finite() { self.look.tint.clamp(0.3, 0.95) } else { 0.62 };
        self.look.refraction = self.look.refraction.min(100);
        self.look.colors.retain(|key, value| Palette::KEYS.contains(&key.as_str()) && Color::parse_rgba(value).is_some());
        if !matches!(self.look.accent.as_str(), "" | "windows") && Color::parse(&self.look.accent).is_none() {
            self.look.accent.clear();
        }
        self.typing.opacity = self.typing.opacity.clamp(30, 100);
        self.typing.sensitivity = self.typing.sensitivity.min(100);
        self.typing.delay_ms = self.typing.delay_ms.clamp(5, 500);
        self.alerts.seconds = self.alerts.seconds.clamp(2, 60);
        self.home.focus_minutes = self.home.focus_minutes.clamp(1, 240);
    }
    pub fn load(path: &Path) -> Config {
        Self::try_load(path).ok().flatten().unwrap_or_default()
    }
    fn try_load(path: &Path) -> std::io::Result<Option<Config>> {
        crate::store::parse_file(path, "broken.toml", Self::parse_profile)
    }
    fn parse_profile(text: &str) -> Option<Config> {
        let table = text.parse::<toml::Table>().ok()?;
        (!table.is_empty()).then(|| Self::from_table(table))
    }
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        crate::store::check_size(text.len() as u64)?;
        crate::store::write_atomic(path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_tiles_default_only_for_missing_or_invalid_lists() {
        use QuickTile::*;
        assert_eq!(QuickTile::DEFAULT, &[Quiet, Focus, Theme, Screenshot, Picker, NightLight, Cast, Accessibility]);
        assert_eq!(Config::default().quick_tiles, QuickTile::DEFAULT);
        for prefix in ["", "quick_tiles = ['unknown']\n"] {
            let c = Config::parse(&format!("{prefix}[bar]\nmagnify = false"));
            assert_eq!(c.quick_tiles, QuickTile::DEFAULT);
            assert!(!c.bar.magnify);
        }
        let empty = Config::parse("quick_tiles = []");
        assert!(empty.quick_tiles.is_empty());
        assert_eq!(Config::parse(&toml::to_string_pretty(&empty).unwrap()), empty);
    }

    #[test]
    fn quick_tiles_keep_first_occurrences_and_round_trip_custom_order() {
        use QuickTile::*;
        let mut c = Config::parse("quick_tiles = ['always-on-top', 'qr', 'always-on-top', 'night-light', 'qr']");
        assert_eq!(c.quick_tiles, [AlwaysOnTop, Qr, NightLight]);
        c.quick_tiles = QuickTile::ALL.iter().rev().copied().collect();
        c.quick_tiles.push(Record);
        c.repair();
        assert!(c.quick_tiles.iter().eq(QuickTile::ALL.iter().rev()));
        assert_eq!(Config::parse(&toml::to_string_pretty(&c).unwrap()), c);
    }

    #[test]
    fn battery_island_is_added_only_on_import() {
        use Island::*;
        let mut c = Config::from_original("[bar]\norder = ['disk', 'tray', 'status', 'pill', 'apps']\nmagnify = false");
        assert_eq!(c.bar.order, [Disk, BatteryHub, Tray, Status, Pill, Apps]);
        assert!(!c.bar.magnify);
        assert_eq!(Config::from_original(&toml::to_string(&c).unwrap()), c);
        c.bar.order.retain(|i| *i != BatteryHub);
        assert_eq!(Config::parse(&toml::to_string(&c).unwrap()), c);
        assert!(Config::default().bar.order.contains(&BatteryHub));
        assert!(Island::ALL.contains(&BatteryHub) && !BatteryHub.fixed());
    }

    #[test]
    fn screenshot_text_is_opt_in_and_independent_of_pill_previews() {
        assert!(!Config::default().alerts.shot_text);
        let mut c = Config::parse("[alerts]\nshots = false");
        assert!(!c.alerts.shot_text);
        c.alerts.shot_text = true;
        let saved = Config::parse(&toml::to_string_pretty(&c).unwrap());
        assert!(saved.alerts.shot_text);
        assert!(!saved.alerts.shots);
    }

    #[test]
    fn middle_click_keeps_the_old_default_and_remembers_the_choice() {
        let mut c = Config::parse("[bar]\nmagnify = false");
        assert!(!c.bar.middle_click_closes);
        c.bar.middle_click_closes = true;
        let saved = Config::parse(&toml::to_string_pretty(&c).unwrap());
        assert!(saved.bar.middle_click_closes);
        assert!(!saved.bar.magnify);
    }

    #[test]
    fn update_preferences_preserve_the_master_switch_and_round_trip() {
        let fresh = Config::default().general;
        assert!(fresh.updates && fresh.auto_install);
        for updates in [false, true] {
            let old = format!("[general]\nupdates = {updates}\n");
            let legacy = Config::parse(&old).general;
            assert_eq!(legacy.updates, updates);
            assert!(legacy.auto_install);
            for auto_install in [false, true] {
                let c = Config::parse(&format!("{old}auto_install = {auto_install}"));
                assert_eq!((c.general.updates, c.general.auto_install), (updates, auto_install));
                assert_eq!(Config::parse(&toml::to_string_pretty(&c).unwrap()), c);
            }
        }
    }

    #[test]
    fn monitor_profiles_inherit_once_round_trip_and_reset() {
        let mut c = Config::parse("[bar]\nall_screens=false\nicon_size=19");
        assert!(c.monitor_bars.is_empty());
        c.bar.start_pins = Some(vec!["global".into()]);
        c.edit_profile("second", |s| {
            s.general.size = Size::Large;
            s.bar.edge = Edge::Top;
            s.bar.panel_opacity = 0.45;
            s.bar.icon_style = IconStyle::Wallpaper;
            s.bar.order.clear();
            s.bar.pins = Some(vec!["local".into()]);
        });
        c.bar.icon_size = 25.;
        c.profile("other").bar.icon_size = 90.;
        c.repair();
        let restored = Config::parse(&toml::to_string(&c).unwrap());
        assert_eq!(c, restored);
        let p = &restored.monitor_bars["second"];
        assert!(!p.enabled);
        assert_eq!(p.size, Size::Large);
        assert!(p.bar.start_pins.is_none());
        assert_eq!(p.bar.icon_size, 19.);
        assert_eq!(p.bar.order.len(), 3);
        assert_eq!(p.bar.edge, Edge::Top);
        assert_eq!(restored.bar.edge, Edge::Bottom);
        assert_eq!(restored.bar.panel_opacity, 1.);
        assert_eq!(restored.monitor_bars["other"].bar.icon_size, Bar::ICON_SIZE_MAX);
        assert!(restored.needs_engine());
        c.monitor_bars.remove("second");
        assert_eq!(c.profile("second").bar.icon_size, 25.);
    }
    #[test]
    fn bar_icon_styles_preserve_existing_profiles_and_custom_icons() {
        let old = "[bar]\nicon_size = 24.0\nicons = { app = 'custom.png' }\n";
        let legacy = Config::parse(old);
        assert_eq!(legacy.bar.icon_style, IconStyle::Original);
        assert_eq!(legacy.bar.icons["app"], "custom.png");
        assert_eq!(Config::parse(&format!("{old}icon_style = 'unknown'")), legacy);
        for (name, style) in [("original", IconStyle::Original), ("smooth", IconStyle::Smooth), ("wallpaper", IconStyle::Wallpaper), ("accent", IconStyle::Accent)] {
            let c = Config::parse(&format!("{old}icon_style = '{name}'"));
            assert_eq!(c.bar.icon_style, style);
            assert_eq!(c.bar.icons, legacy.bar.icons);
            assert_eq!(Config::parse(&toml::to_string_pretty(&c).unwrap()), c);
        }
    }

    #[test]
    fn old_profiles_keep_their_appearance_and_opacity_is_bounded() {
        let old = Config::parse("[look]\naccent='#6d84fb'\n[bar]\nicon_style='smooth'");
        assert_eq!((old.bar.panel_opacity, old.bar.icon_opacity), (1.0, 1.0));
        assert!(!old.needs_engine());
        assert_eq!(old.look.palette(true, rgb(0x00ff00), Some(Some(rgb(0xf02134))), None), Palette::new(true, rgb(0x6d84fb), old.look.tint));
        let fixed = Config::parse("[bar]\npanel_opacity=-2.0\nicon_opacity=nan\n[look.colors]\naccent='broken'\ntext='#0ac8F3'\nunknown='#123456'");
        assert_eq!((fixed.bar.panel_opacity, fixed.bar.icon_opacity), (0.0, 1.0));
        assert_eq!(fixed.look.colors.len(), 1);
        assert_eq!(fixed.look.palette(false, rgb(0x8422aa), None, None).text.hex(), "#0ac8f3");
    }

    #[test]
    fn theme_and_icon_sources_are_independent_and_overrides_follow_the_role() {
        let mut cfg = Config::parse(
            "[look]\nwallpaper_engine=true\n[bar]\nwallpaper_engine=false\npanel_opacity=0.25\nicon_opacity=0.75\n[look.colors]\ntext='#FBC456CC'\naccent='#B9AE21'\non_accent='#445577'",
        );
        assert!(cfg.needs_engine());
        assert_eq!(cfg.bar.icon_style, IconStyle::Original);
        let desktop = rgb(0x2167c9);
        let engine = rgb(0xef4d53);
        for dark in [false, true] {
            let first = cfg.look.palette(dark, desktop, Some(Some(engine)), None);
            assert_eq!(first.text.hex_rgba(), "#FBC456CC");
            assert_eq!(first.accent.hex(), "#b9ae21");
            assert_eq!(first.on_accent.hex(), "#445577");
            let fallback = cfg.look.palette(dark, desktop, None, None);
            assert_eq!(first.tint, Palette::wallpaper(dark, engine, cfg.look.tint).tint);
            assert_eq!(fallback.tint, Palette::wallpaper(dark, desktop, cfg.look.tint).tint);
            assert_ne!(first.tint, fallback.tint);
            assert_eq!(first.text, fallback.text);
        }
        assert_eq!(Config::parse(&toml::to_string_pretty(&cfg).unwrap()), cfg);
        cfg.look.wallpaper_engine = false;
        cfg.bar.icon_style = IconStyle::Wallpaper;
        assert!(!cfg.needs_engine());
        cfg.bar.wallpaper_engine = true;
        assert!(cfg.needs_engine());
    }

    #[test]
    fn wallpaper_engine_defaults_on_and_remembers_an_opt_out() {
        assert!(Config::default().bar.wallpaper_engine);
        let old = "[bar]\nicon_style = 'wallpaper'\n";
        let legacy = Config::parse(old);
        assert_eq!(legacy.bar.icon_style, IconStyle::Wallpaper);
        assert!(legacy.bar.wallpaper_engine);
        let windows = Config::parse(&format!("{old}wallpaper_engine = false"));
        assert_eq!(windows.bar.icon_style, IconStyle::Wallpaper);
        assert!(!windows.bar.wallpaper_engine);
        assert_eq!(Config::parse(&toml::to_string_pretty(&windows).unwrap()), windows);
    }

    #[test]
    fn round_trip() {
        let mut c = Config::default();
        c.bar.icons.insert("app".into(), "C:\\x.png".into());
        c.weather.town = Some(Town { name: "Łódź".into(), region: "PL".into(), lat: 51.7, lon: 19.4 });
        c.bar.pins = Some(vec!["a".into()]);
        assert!(!Config::parse("[bar]\nall_screens = false").bar.floating_panels);
        c.bar.floating_panels = true;
        assert_eq!(Config::parse(&toml::to_string_pretty(&c).unwrap()), c);
    }

    #[test]
    fn always_on_top_is_optional_and_remembers_its_position() {
        assert!(!Config::default().bar.order.contains(&Island::AlwaysOnTop));
        assert!(Island::ALL.contains(&Island::AlwaysOnTop) && !Island::AlwaysOnTop.fixed());
        let c = Config::parse(
            r#"[bar]
order = ["status", "always-on-top", "pill", "apps", "always-on-top"]"#,
        );
        assert_eq!(c.bar.order, [Island::Status, Island::AlwaysOnTop, Island::Pill, Island::Apps]);
        assert_eq!(Config::parse(&toml::to_string_pretty(&c).unwrap()), c);
    }

    #[test]
    fn tray_pins_keep_their_order_and_their_place_on_the_bar() {
        let mut c = Config::parse("[bar]\norder = [\"status\", \"pill\", \"apps\"]");
        assert!(c.bar.tray_pins.is_empty() && !c.bar.order.contains(&Island::Tray));
        c.bar.toggle_tray_pin("app:chat:1");
        c.bar.toggle_tray_pin("guid:2222");
        assert_eq!(c.bar.tray_pins, ["app:chat:1", "guid:2222"]);
        assert!(c.bar.order.windows(2).any(|pair| pair == [Island::Tray, Island::Status]));
        assert_eq!(Config::parse(&toml::to_string_pretty(&c).unwrap()), c);
        c.bar.toggle_tray_pin("app:chat:1");
        assert_eq!(c.bar.tray_pins, ["guid:2222"]);
        c.bar.order.rotate_left(1);
        c.bar.toggle_tray_pin("guid:2222");
        c.bar.toggle_tray_pin("app:chat:1");
        assert_eq!(c.bar.order.last(), Some(&Island::Tray));
        assert_eq!(c.bar.order.iter().filter(|i| **i == Island::Tray).count(), 1);
    }
    #[test]
    fn refraction_has_a_safe_default_and_zero_survives_toggling() {
        let parse = |v: &str| Config::parse(&format!("[look]\nliquid_glass = true\nrefraction = {v}"));
        assert_eq!(Config::default().look.refraction, 70);
        assert_eq!(parse("230").look.refraction, 100);
        assert_eq!(parse("-12").look.refraction, 70);
        let mut c = parse("0");
        c.look.liquid_glass = false;
        let saved = Config::parse(&toml::to_string_pretty(&c).unwrap());
        assert_eq!(saved.look.refraction, 0);
    }

    #[test]
    fn liquid_glass_is_opt_in_and_keeps_background_and_custom_colours() {
        let mut c = Config::parse("[look]\nglass = \"wallpaper\"\ntint = 0.7\nwallpaper_engine = true\n");
        let palette = |c: &Config, dark| c.look.palette(dark, rgb(0x7799ee), Some(Some(rgb(0x44ccbb))), None);
        let original = palette(&c, true);
        assert!(!original.liquid);
        c.look.liquid_glass = true;
        assert_eq!(Config::parse(&toml::to_string_pretty(&c).unwrap()), c);
        assert_eq!(c.look.glass, Glass::Wallpaper);
        assert_eq!(palette(&c, true).accent, original.accent);
        assert!(palette(&c, true).liquid && palette(&c, false).liquid);
        c.look.liquid_glass = false;
        assert_eq!(palette(&c, true), original);
        c.look.liquid_glass = true;
        for key in ["rim", "tint_top", "card", "text"] {
            c.look.colors.insert(key.into(), "#568ABC90".into());
            assert_eq!(palette(&c, false).get(key), Color::parse_rgba("#568ABC90"));
        }
    }

    #[test]
    fn one_bad_value_costs_one_value() {
        let c = Config::parse("[look]\ntint = \"lots\"\nglass = \"solid\"\n[general]\nname = \"Ola\"\nsize = \"gigantic\"\n[bar]\norder = [\"cpu\", \"cpu\"]\n");
        assert_eq!((c.look.glass, c.look.tint, c.general.name.as_str(), c.general.size), (Glass::Solid, 0.62, "Ola", Size::Normal));
        for must in [Island::Pill, Island::Apps, Island::Status] {
            assert_eq!(c.bar.order.iter().filter(|i| **i == must).count(), 1);
        }
        assert_eq!(Config::parse("not toml ["), Config::default());
    }
    #[test]
    fn limits_count_down_unless_told_otherwise() {
        let ai = |s: &str| Config::parse(s).ai;
        assert_eq!((ai("").shown(0.25), ai("[ai]\ncount = \"used\"\n").shown(0.25)), (0.75, 0.25));
    }
    #[test]
    fn a_broken_file_is_kept() {
        let p = std::env::temp_dir().join(format!("smooth-{}.toml", std::process::id()));
        std::fs::write(&p, "[look\ntint = 0.5").unwrap();
        assert_eq!(Config::load(&p), Config::default());
        let copy = p.with_extension("broken.toml");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "[look\ntint = 0.5");
        let _ = (std::fs::remove_file(p), std::fs::remove_file(copy));
    }
    #[test]
    fn values_are_clamped() {
        let c = Config::parse("[look]\ntint = 9.0\naccent = \"red\"\n[alerts]\nseconds = 0\n");
        assert_eq!((c.look.tint, c.look.accent.as_str(), c.alerts.seconds), (0.95, "", 2));
        assert_eq!(Config::parse("[look]\naccent = \"windows\"\n").look.accent, "windows");
    }
}
