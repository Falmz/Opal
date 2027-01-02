//! Settings. Each page is a list of rows; every change applies at once.
mod colors;
use super::bar::{limit, utc};
use super::welcome::mark;
use crate::state::*;
use crate::ui::*;
use smooth_core::config::*;
use smooth_core::date::minutes;
use smooth_core::i18n::{plural, tr};
use smooth_core::release::Version;
use smooth_core::usage::seats;
use smooth_core::{rect, Rect};
use std::rc::Rc;

pub const W: f32 = 880.0;
pub const H: f32 = 620.0;
pub(crate) const NAV: f32 = 216.0;
pub(crate) const ROW_PAD: f32 = 16.0;
pub(crate) const ROW_RADIUS: f32 = 14.0;

fn page(p: Page) -> (char, &'static str) {
    match p {
        Page::General => (g::SETTINGS, tr("General")),
        Page::Look => (g::BRUSH, tr("Appearance")),
        Page::Colors => ('\u{E790}', tr("Colours")),
        Page::Bar => (g::APPS, tr("Bar")),
        Page::Home => (g::HOME, tr("Home panel")),
        Page::Search => (g::SEARCH, tr("Start and search")),
        Page::Alerts => (g::BELL, tr("Notifications")),
        Page::Keys => (g::KEYBOARD, tr("Shortcuts")),
        Page::Typing => ('\u{E70F}', "Opal Typing"),
        Page::Ai => (g::BOLT, tr("AI limits")),
        Page::Feeds => (g::GLOBE, tr("Weather and accounts")),
        Page::Privacy => (g::SHIELD, tr("Privacy")),
        Page::About => (g::INFO, tr("About")),
    }
}

pub fn draw(ui: &mut Ui, p: Page) {
    let c = ui.c;
    let mut a = ui.p.area();
    let mut nav = a.cut_left(NAV).inset(12.0, 14.0);
    let mut top = nav.cut_top(46.0);
    top.cut_left(8.0);
    mark(ui, top.cut_left(22.0).center(20.0, 20.0));
    top.cut_left(10.0);
    ui.text(smooth_core::APP, top, 15.0, 600, c.text);
    nav.cut_top(6.0);
    let step = (nav.h / Page::ALL.len() as f32).min(40.0);
    for x in Page::ALL {
        let r = nav.cut_top(step).inset(0.0, 1.5);
        let on = x == p;
        let (gl, name) = page(x);
        // Keep a route to the reset button if the user has made their text invisible.
        let safe = x == Page::Colors && (c.text.a < 0.4 || c.text.contrast(c.tint.0) < 1.8);
        if safe {
            ui.p.fill(r, 12.0, smooth_core::color::rgb(0x353942));
        }
        if on {
            ui.out.ring = Some((r, 12.0));
        }
        ui.spot(r, name, 12.0, Act::Open(What::Settings(x))).role = Role::Radio(on);
        let mut q = r.inset(11.0, 0.0);
        ui.p.icon(gl, q.cut_left(18.0), 15.0, if on { c.accent } else { c.dim });
        q.cut_left(11.0);
        ui.text(name, q, 13.0, if on { 600 } else { 400 }, if safe { smooth_core::color::Color::WHITE } else { c.text });
        if x == Page::About && ui.st.update.newer().is_some() {
            ui.p.circle(r.right() - 14.0, r.cy(), 3.5, c.accent);
        }
    }
    ui.p.fill(rect(a.x, a.y + 16.0, 1.0, a.h - 32.0), 0.0, c.line);
    let mut a = a.inset(26.0, 16.0);
    let mut head = a.cut_top(42.0);
    ui.icon_button(head.cut_right(34.0).center(32.0, 32.0), g::CLOSE, tr("Close"), Act::Close);
    a.cut_top(8.0);
    if p == Page::Typing {
        typing::header(ui, &mut head, &mut a);
    }
    if let Some((i, _)) = selected_display(ui.st).filter(|_| p == Page::Bar) {
        ui.text(&format!("{} · {}", page(p).1, display_name(i, &ui.st.bar_displays)), head, 20.0, 600, c.text);
    } else {
        ui.text(page(p).1, head, 20.0, 600, c.text);
    }
    // Measure the page by laying it out without painting.
    let h = {
        let mut l = List { ui, a: rect(0.0, 0.0, a.w, 1e5), dry: true };
        rows(&mut l, p);
        1e5 - l.a.h
    };
    ui.out.body = Some((a, h + 12.0));
}

pub fn body(ui: &mut Ui, p: Page) {
    let a = ui.p.area();
    rows(&mut List { ui, a, dry: false }, p);
}

struct List<'u, 'a, 'p> {
    ui: &'u mut Ui<'a, 'p>,
    a: Rect,
    dry: bool,
}

type Pick<'x> = (&'x str, bool, Change);

impl List<'_, '_, '_> {
    fn section(&mut self, s: &str) {
        self.a.cut_top(8.0);
        let r = self.a.cut_top(28.0);
        if !self.dry {
            self.ui.text(s, r.inset(4.0, 0.0), 12.5, 600, self.ui.c.dim);
        }
    }
    /// Inline controls use the padded content area. A switch uses the entire card.
    fn row(&mut self, title: &str, sub: &str, ctl: f32) -> Option<Rect> {
        self.card(title, sub, ctl).map(|r| r.inset(ROW_PAD, 0.0))
    }
    fn card(&mut self, title: &str, sub: &str, ctl: f32) -> Option<Rect> {
        let w = (self.a.w - 2.0 * ROW_PAD - ctl - 14.0).max(1.0);
        let sub_h = if sub.is_empty() { 0.0 } else { self.ui.p.shared().measure(sub, 12.0, 400, Some(w)).1.ceil().max(18.0) };
        let r = self.a.cut_top(if sub.is_empty() { 50.0 } else { 44.0 + sub_h }).inset(0.0, 3.0);
        if self.dry {
            return None;
        }
        let c = self.ui.c;
        self.ui.material(r, ROW_RADIUS, c.card);
        let q = r.inset(ROW_PAD, 0.0);
        if sub.is_empty() {
            self.ui.text(title, rect(q.x, q.y, w, q.h), 13.5, 400, c.text);
        } else {
            self.ui.text(title, rect(q.x, q.y + 9.0, w, 20.0), 13.5, 400, c.text);
            self.ui.para(sub, rect(q.x, q.y + 29.0, w, sub_h), 12.0, c.faint);
        }
        Some(r)
    }
    fn toggle(&mut self, title: &str, sub: &str, on: bool, f: fn(&mut Config)) {
        self.switch(title, sub, on, Act::Set(Rc::new(f)));
    }
    fn switch(&mut self, title: &str, sub: &str, on: bool, act: Act) {
        if let Some(r) = self.card(title, sub, 44.0) {
            self.ui.toggle(r, ROW_PAD, ROW_RADIUS, on, title, act);
        }
    }
    fn pick(&mut self, title: &str, sub: &str, items: &[Pick]) {
        let w = items.iter().map(|i| self.ui.p.measure(i.0, 12.5, 600)).fold(0.0, f32::max) + 26.0;
        let w = (w * items.len() as f32).min((self.a.w - 2.0 * ROW_PAD) * 0.62);
        let Some(q) = self.row(title, sub, w) else { return };
        let r = rect(q.right() - w, q.cy() - 17.0, w, 34.0);
        let v: Vec<_> = items.iter().map(|(l, on, f)| (l.to_string(), *on, Act::Set(f.clone()))).collect();
        let from = self.ui.out.spots.len();
        self.ui.segments(r, &v);
        // Whoever cannot see the row hears which one it is.
        self.ui.out.spots[from..].iter_mut().for_each(|s| s.detail = title.into());
    }
    fn button(&mut self, title: &str, sub: &str, label: &str, act: Act) {
        let w = self.ui.p.measure(label, 13.0, 600) + 32.0;
        if let Some(q) = self.row(title, sub, w) {
            self.ui.button(rect(q.right() - w, q.cy() - 16.0, w, 32.0), None, label, Kind::Normal, act).detail =
                [title, sub].iter().filter(|s| !s.is_empty()).map(|s| s.to_string()).collect::<Vec<_>>().join(", ");
        }
    }
    fn field(&mut self, title: &str, sub: &str, f: Field, hint: &str) {
        let w = (self.a.w - 2.0 * ROW_PAD) * 0.36;
        if let Some(q) = self.row(title, sub, w) {
            self.ui.field(rect(q.right() - w, q.cy() - 17.0, w, 34.0), f, hint, None, 13.0);
            if let Some(s) = self.ui.out.spots.last_mut() {
                s.detail = title.into();
            }
        }
    }
    fn note(&mut self, s: &str) {
        let w = self.a.w - 8.0;
        let h = self.ui.p.shared().measure(s, 12.5, 400, Some(w)).1;
        let r = self.a.cut_top(h + 12.0);
        if !self.dry {
            self.ui.para(s, rect(r.x + 4.0, r.y + 4.0, w, h), 12.5, self.ui.c.dim);
        }
    }
}

macro_rules! picks {
    ($cur:expr, $a:ident . $b:ident; $($label:expr => $val:expr),+ $(,)?) => {
        &[$(($label, $cur == $val, Rc::new(|c: &mut Config| c.$a.$b = $val) as Change)),+]
    };
}

mod typing;

pub fn island_name(i: Island) -> &'static str {
    match i {
        Island::Status => tr("Clock and status"),
        Island::Tray => tr("Tray icons"),
        Island::Pill => tr("Pill"),
        Island::Apps => tr("Apps"),
        Island::Memory => tr("Memory"),
        Island::Cpu => tr("Processor"),
        Island::Disk => tr("Disks"),
        Island::Network => tr("Network"),
        Island::BatteryHub => "BatteryHub",
        Island::Ai => tr("AI limits"),
        Island::Github => "GitHub",
        Island::ScreenTime => tr("Screen time"),
        Island::AlwaysOnTop => tr("Always on top"),
        Island::Wallpaper => tr("Wallpaper"),
    }
}

fn display_name(i: usize, displays: &[BarDisplay]) -> String {
    let display = &displays[i];
    if display.name.trim().is_empty() {
        format!("{} {}", tr("Display"), i + 1)
    } else if displays.iter().any(|other| other.id != display.id && other.name == display.name) {
        format!("{} · {}", i + 1, display.name)
    } else {
        display.name.clone()
    }
}

/// Keep the scope visible while the user scrolls past the monitor cards.
fn selected_display(st: &State) -> Option<(usize, &BarDisplay)> {
    let target = st.bar_target?;
    st.bar_displays.iter().enumerate().find(|(_, d)| d.id == target)
}

fn display_cards(l: &mut List, selected: Option<isize>) {
    let displays = &l.ui.st.bar_displays;
    if displays.is_empty() {
        return;
    }
    l.section(tr("Choose a display"));
    let n = displays.len() + 1;
    let columns = (((l.a.w + 6.) / 190.).floor().clamp(1., 3.) as usize).min(n);
    for start in (0..n).step_by(columns) {
        let row = l.a.cut_top(66.).inset(0., 3.);
        if l.dry {
            continue;
        }
        for (i, r) in (start..n).zip(row.columns(columns, 6.)) {
            let (target, title, sub) = if i == 0 {
                (None, tr("Shared").to_owned(), tr("Default settings").to_owned())
            } else {
                let display = &displays[i - 1];
                let resolution = format!("{} × {}", display.width, display.height);
                let sub = if display.primary { format!("{} · {resolution}", tr("Primary")) } else { resolution };
                (Some(display.id), display_name(i - 1, displays), sub)
            };
            let active = target == selected;
            let c = l.ui.c;
            l.ui.material(r, ROW_RADIUS, c.card);
            let mut q = r.inset(14., 0.);
            let mut top = q.cut_top(30.);
            top.y += 4.;
            if active {
                l.ui.p.stroke(r.inset(1., 1.), ROW_RADIUS, 2., c.accent);
                l.ui.p.icon(g::CHECK, top.cut_right(18.), 13., c.accent);
            }
            l.ui.text(&title, top, 13.5, 600, c.text);
            l.ui.text(&sub, q.cut_top(20.), 12., 400, c.dim);
            let spot = l.ui.spot(r, &title, ROW_RADIUS, Act::SelectBar(target));
            spot.role = Role::Radio(active);
            spot.detail = sub;
        }
    }
}

fn rows(l: &mut List, p: Page) {
    let st = l.ui.st;
    let cfg = &st.cfg;
    match p {
        Page::Typing => typing::rows(l),
        Page::General => {
            l.section(tr("Basics"));
            l.pick(tr("Language"), "", picks!(cfg.general.language, general.language; tr("Automatic") => Lang::Auto, "English" => Lang::En, "Polski" => Lang::Pl, "Русский" => Lang::Ru));
            l.field(tr("What to call you"), "", Field::Name, st.user.split(' ').next().unwrap_or(""));
            l.pick(tr("Size"), "", picks!(cfg.general.size, general.size; tr("Small") => Size::Small, tr("Normal") => Size::Normal, tr("Large") => Size::Large, tr("Larger") => Size::Larger));
            l.pick(tr("Clock"), "", picks!(cfg.general.clock, general.clock; tr("Automatic") => Clock::Auto, tr("24 h") => Clock::H24, tr("12 h") => Clock::H12));
            l.toggle(tr("Week starts on Monday"), "", cfg.general.week_starts_monday, |c| c.general.week_starts_monday ^= true);
            l.section("Windows");
            l.switch(tr("Start with Windows"), "", st.autostart, Act::Autostart(!st.autostart));
            l.toggle(tr("Replace the taskbar"), tr("The Windows taskbar hides while this runs"), cfg.general.replace_taskbar, |c| c.general.replace_taskbar ^= true);
            l.toggle(tr("Step aside for games"), tr("Hides everything and lets go of the keyboard while a game is full screen"), cfg.games.step_aside, |c| c.games.step_aside ^= true);
        }
        Page::Look => {
            l.section(tr("Glass"));
            l.toggle("Liquid Glass", tr("Glass edges and reflections on panels, icons and controls"), cfg.look.liquid_glass, |c| c.look.liquid_glass ^= true);
            l.pick(tr("Theme"), "", picks!(cfg.look.theme, look.theme; tr("Dark") => Theme::Dark, tr("Light") => Theme::Light, tr("Like Windows") => Theme::Auto));
            l.pick(
                tr("Background"),
                tr("Live blurs what is behind; wallpaper costs less"),
                picks!(cfg.look.glass, look.glass; tr("Live") => Glass::Live, tr("Wallpaper") => Glass::Wallpaper, tr("Solid") => Glass::Solid),
            );
            if cfg.look.liquid_glass && st.look.transparency && cfg.look.glass != Glass::Solid {
                let (title, hint) = if cfg.look.glass == Glass::Wallpaper || !smooth_platform::util::win11() {
                    (tr("Refraction"), tr("Bend the background near the edges"))
                } else {
                    (tr("Edge lighting"), tr("Boost light and colour at the edges of live glass"))
                };
                if let Some(q) = l.row(&format!("{title} · {}%", cfg.look.refraction), hint, 230.0) {
                    let r = rect(q.right() - 220.0, q.cy() - 15.0, 220.0, 30.0);
                    l.ui.slider(r, f32::from(cfg.look.refraction) / 100., None, title, Slide::Refraction);
                }
            }
            if let Some(q) = l.row(tr("Tint"), tr("How strongly the glass is coloured"), 230.0) {
                let r = rect(q.right() - 220.0, q.cy() - 15.0, 220.0, 30.0);
                l.ui.slider(r, (cfg.look.tint - 0.3) / 0.65, None, tr("Tint"), Slide::Tint);
            }
            if !cfg.look.wallpaper_engine {
                accent(l);
            }
            l.button(tr("Interface colours"), tr("Wallpaper Engine and custom colours"), tr("Colours"), Act::Open(What::Settings(Page::Colors)));
            l.field(tr("Typeface"), tr("Name of an installed font; empty for the system one"), Field::Font, "Segoe UI");
            l.section(tr("Motion"));
            l.pick(tr("Character"), "", picks!(cfg.look.style, look.style; tr("Springy") => MotionStyle::Springy, tr("Calm") => MotionStyle::Calm));
            l.pick(tr("Speed"), "", picks!(cfg.look.speed, look.speed; tr("Relaxed") => MotionSpeed::Relaxed, tr("Normal speed") => MotionSpeed::Normal, tr("Snappy") => MotionSpeed::Snappy));
            l.toggle(tr("Scroll long titles"), "", cfg.look.marquee, |c| c.look.marquee ^= true);
            l.toggle(tr("Colour from the album cover"), "", cfg.look.album_colour, |c| c.look.album_colour ^= true);
            if !st.look.animations {
                l.note(tr("Animation effects are switched off in Windows, so everything appears at once here too."));
            }
        }
        Page::Colors => colors::editor(l),
        Page::Bar => {
            let selected = selected_display(st).map(|(_, d)| d);
            let target = selected.map(|d| d.id);
            display_cards(l, target);
            let bar = target.map_or(&cfg.bar, |id| st.bar_for(id));
            let monitor = target.unwrap_or(l.ui.ctx.monitor);
            let first = l.ui.out.spots.len();
            let mut visible = true;
            if let Some(display) = selected {
                let id = display.id;
                if cfg.monitor_bars.contains_key(&display.key) {
                    l.button(tr("Separate settings"), tr("Shared changes do not affect this display."), tr("Use shared settings"), Act::ResetBar(id));
                } else {
                    l.button(tr("Shared settings"), tr("The first change below applies only to this display."), tr("Customise separately"), Act::SetBar(id, Rc::new(|_| {})));
                }
                if !display.primary {
                    visible = display.enabled(cfg);
                    l.switch(tr("Show the bar on this display"), "", visible, Act::ShowBar(id, !visible));
                }
                l.pick(tr("Size"), "", picks!(st.size_for(id), general.size; tr("Small") => Size::Small, tr("Normal") => Size::Normal, tr("Large") => Size::Large, tr("Larger") => Size::Larger));
            } else {
                l.toggle(tr("On every screen"), tr("Default for displays without separate settings"), cfg.bar.all_screens, |c| c.bar.all_screens ^= true);
            }
            l.section(tr("Transparency"));
            transparency(l, tr("Panel transparency"), bar.panel_opacity, Slide::PanelTransparency);
            transparency(l, tr("Icon transparency"), bar.icon_opacity, Slide::IconTransparency);
            l.section(tr("Position"));
            l.pick(tr("Place on the screen"), "", picks!(bar.edge, bar.edge; tr("Bottom") => Edge::Bottom, tr("Top") => Edge::Top));
            if target.is_some() || cfg.bar.all_screens || st.bar_displays.len() > 1 {
                l.pick(
                    tr("Open apps"),
                    tr("On the bar of each screen"),
                    picks!(bar.apps_on, bar.apps_on; tr("All") => AppsOn::Everywhere, tr("All on main") => AppsOn::MainAndOwn, tr("Only its own") => AppsOn::Own),
                );
            }
            l.toggle(tr("Floating panels"), tr("Open panels without moving the icons on the bar"), bar.floating_panels, |c| c.bar.floating_panels ^= true);
            l.pick(
                tr("Hide by itself"),
                tr("Touch the edge of the screen to bring it back"),
                picks!(bar.hide, bar.hide; tr("Never") => Hide::Never, tr("When in the way") => Hide::Covered, tr("Always") => Hide::Always),
            );
            match bar.hide {
                Hide::Never => l.toggle(tr("Keep space for the bar"), tr("Maximised windows end above it"), bar.reserve_space, |c| c.bar.reserve_space ^= true),
                Hide::Covered => l.note(tr("The bar leaves while a window reaches it. The pill still comes out for notifications, codes and the volume.")),
                Hide::Always => l.note(tr("The pill still comes out for notifications, codes and the volume.")),
            }
            l.section(tr("Islands"));
            l.note(tr("Drag islands along the bar to arrange them."));
            if visible {
                let tray = target.map_or(Act::Open(What::Quick(Quick::SharedTray)), Act::OpenBarTray);
                l.button(tr("Tray icons"), "", tr("Choose"), tray);
            }
            for i in Island::ALL.iter().copied().filter(|i| !i.fixed() && *i != Island::Tray) {
                let on = bar.order.contains(&i);
                let sub = match i {
                    Island::BatteryHub => tr("Battery levels of wireless devices"),
                    Island::AlwaysOnTop => tr("Click to pin the active window. Right-click to choose."),
                    _ => "",
                };
                l.switch(island_name(i), sub, on, Act::Set(Rc::new(move |c| if on { c.bar.order.retain(|x| *x != i) } else { c.bar.order.push(i) })));
            }
            if bar.order.contains(&Island::Disk) {
                l.pick(tr("On the disk island"), "", picks!(bar.disk, bar.disk; tr("Free space") => DiskShows::Free, tr("Activity") => DiskShows::Activity));
            }
            l.section(tr("Apps"));
            l.toggle(tr("Middle-click to close an app"), tr("Closes all its windows instead of opening a new one"), bar.middle_click_closes, |c| c.bar.middle_click_closes ^= true);
            l.pick(
                tr("Icon style"),
                match bar.icon_style {
                    IconStyle::Original => tr("Keep the original shapes and colours"),
                    IconStyle::Smooth => tr("Embossed icons match the light or dark theme"),
                    IconStyle::Wallpaper => tr("Icon colours follow the wallpaper"),
                    IconStyle::Accent => tr("Uses the accent from Colours"),
                },
                picks!(bar.icon_style, bar.icon_style; tr("Original") => IconStyle::Original, smooth_core::APP => IconStyle::Smooth, tr("Wallpaper") => IconStyle::Wallpaper, tr("Accent colour") => IconStyle::Accent),
            );
            if bar.icon_style == IconStyle::Wallpaper {
                let active = bar.wallpaper_engine && st.engine_accents.contains_key(&monitor);
                let source = if active { tr("Colour from the Wallpaper Engine preview") } else { tr("Using the Windows wallpaper") };
                let from = l.ui.out.spots.len();
                l.toggle(tr("Use Wallpaper Engine"), source, bar.wallpaper_engine, |c| c.bar.wallpaper_engine ^= true);
                // Expose the detected source to screen readers as well as the switch state.
                if let Some(spot) = l.ui.out.spots.get_mut(from) {
                    spot.detail = source.into();
                }
            }
            let preview = target.and_then(|id| st.local_tasks.get(&id)).map_or(&st.tasks, |local| &local.tasks);
            if !preview.is_empty() {
                if let Some(q) = l.row(tr("Icon preview"), "", 260.0).filter(|r| l.ui.p.sees(*r)) {
                    let local = target.map(|id| st.tasks_on(id));
                    let tasks = local.as_ref().unwrap_or(preview);
                    let ids = &tasks[..tasks.len().min(6)];
                    let size = bar.icon_size;
                    for (n, task) in ids.iter().enumerate() {
                        let x = q.right() - (ids.len() - n) as f32 * super::bar::SLOT;
                        let icon = crate::bar_icons::preview_icon(st, monitor, &task.id, &st.app_name(&task.id), bar);
                        draw_sprite(l.ui.p, &l.ui.c, &icon, rect(x, q.y, super::bar::SLOT, q.h).center(size, size));
                    }
                }
            }
            if let Some(q) = l.row(tr("App icon size"), "", 250.0) {
                let size = bar.icon_size;
                let slider = rect(q.right() - 198.0, q.cy() - 14.0, 132.0, 28.0);
                let range = Bar::ICON_SIZE_MAX - Bar::ICON_SIZE_MIN;
                l.ui.slider(slider, (size - Bar::ICON_SIZE_MIN) / range, None, tr("App icon size"), Slide::IconSize);
                let color = l.ui.c.text;
                l.ui.right(&format!("{} {}", size as u32, tr("px")), rect(q.right() - 58.0, q.y, 58.0, q.h), 12.5, 400, color);
            }
            l.toggle(tr("Magnify icons"), "", bar.magnify, |c| c.bar.magnify ^= true);
            l.toggle(tr("Show names while pointing"), "", bar.labels, |c| c.bar.labels ^= true);
            for id in &bar.hidden_apps {
                let k = id.clone();
                l.button(&st.app_name(id), tr("Hidden from the bar"), tr("Show again"), Act::Set(Rc::new(move |c| c.bar.hidden_apps.retain(|x| *x != k))));
            }
            // Scope existing buttons, switches and segments to the selected display.
            // Sliders follow bar_target throughout their drag in the input handler.
            if let Some(id) = target {
                for spot in &mut l.ui.out.spots[first..] {
                    if let Act::Set(change) = &spot.act {
                        spot.act = Act::SetBar(id, change.clone());
                    }
                }
            }
        }
        Page::Home => {
            l.section(tr("What the pill opens"));
            l.toggle(tr("Music"), "", cfg.home.media, |c| c.home.media ^= true);
            l.toggle(tr("Timer and focus"), "", cfg.home.timer, |c| c.home.timer ^= true);
            l.toggle(tr("Stash"), tr("Remembers what you copied"), cfg.home.stash, |c| c.home.stash ^= true);
            l.toggle(tr("To do"), "", cfg.home.todo, |c| c.home.todo ^= true);
            l.toggle(tr("Notifications"), "", cfg.home.notifications, |c| c.home.notifications ^= true);
            l.toggle(tr("Calendar"), "", cfg.home.calendar, |c| c.home.calendar ^= true);
            l.section(tr("Focus"));
            l.pick(tr("Length"), "", picks!(cfg.home.focus_minutes, home.focus_minutes; "15" => 15, "25" => 25, "45" => 45, "60" => 60, "90" => 90));
        }
        Page::Search => {
            l.section(tr("Search"));
            l.pick(
                tr("Search the web with"),
                "",
                picks!(cfg.search.engine, search.engine; "Google" => Engine::Google, "DuckDuckGo" => Engine::DuckDuckGo, "Bing" => Engine::Bing, "Brave" => Engine::Brave),
            );
            l.toggle(tr("Find files"), tr("Uses the index Windows already keeps"), cfg.search.files, |c| c.search.files ^= true);
            l.section(tr("Start"));
            l.toggle(tr("Show recent files"), "", cfg.search.recent, |c| c.search.recent ^= true);
            l.toggle(tr("Show all apps"), tr("Without them only the pinned ones; search still finds everything"), cfg.search.all_apps, |c| c.search.all_apps ^= true);
            l.section(tr("Good to know"));
            l.note(tr("Type a sum to calculate it, “timer 10” to start a timer, “yt”, “gh”, “wiki” or “maps” and a few words to search there."));
        }
        Page::Alerts => {
            l.section(tr("Notifications"));
            l.toggle(tr("Do not disturb"), tr("New ones wait quietly in the home panel"), cfg.alerts.do_not_disturb, |c| c.alerts.do_not_disturb ^= true);
            l.toggle(tr("Show in the pill"), "", cfg.alerts.in_pill, |c| c.alerts.in_pill ^= true);
            l.pick(tr("For how long"), "", picks!(cfg.alerts.seconds, alerts.seconds; tr("4 s") => 4, tr("6 s") => 6, tr("10 s") => 10, tr("20 s") => 20));
            l.toggle(tr("Offer login codes"), tr("A code from a message is one click from the clipboard"), cfg.alerts.codes, |c| c.alerts.codes ^= true);
            l.toggle(tr("Screenshots"), tr("They wait in the pill for a moment, to be dragged where you need them"), cfg.alerts.shots, |c| c.alerts.shots ^= true);
            l.section("T3 Code");
            l.pick(
                tr("Agents"),
                if st.found.t3.is_some() { tr("The pill tells, a click opens the thread") } else { tr("T3 Code is not on this computer") },
                picks!(cfg.alerts.agents, alerts.agents; tr("Off") => Agents::Off, tr("When needed") => Agents::Needed, tr("Also when done") => Agents::All),
            );
            l.section(tr("From other programs"));
            for id in &cfg.alerts.muted {
                let k = id.clone();
                l.button(&st.app_name(id), tr("Muted"), tr("Unmute"), Act::Set(Rc::new(move |c| c.alerts.muted.retain(|x| *x != k))));
            }
            if st.notes_denied {
                l.button(tr("Windows is not sharing notifications"), tr("Allow access in Windows settings"), tr("Open settings"), Act::Url("ms-settings:privacy-notifications".into()));
            }
            l.button(tr("Windows shows its own banners too"), tr("You can switch them off there"), tr("Open settings"), Act::Url("ms-settings:notifications".into()));
        }
        Page::Keys => {
            l.section(tr("Taken over from Windows"));
            l.toggle(tr("Windows key"), tr("Start, Win+1–9, Win+A, Win+B, Win+S"), cfg.general.win_key, |c| c.general.win_key ^= true);
            l.toggle("Alt+Tab", tr("Live window switcher; type to filter, Del closes"), cfg.general.alt_tab, |c| c.general.alt_tab ^= true);
            l.toggle(tr("Volume keys"), tr("The pill shows the volume instead of the Windows bubble"), cfg.general.media_keys, |c| c.general.media_keys ^= true);
            l.toggle(
                "Win+V",
                if cfg.feeds.clipboard { tr("What you copied, with pictures and a search") } else { tr("Needs “Remember what I copy”, under Privacy") },
                cfg.general.clips_key,
                |c| c.general.clips_key ^= true,
            );
            l.section(tr("All shortcuts"));
            for (k, t) in [
                ("Win", tr("Start and search")),
                ("Win + 1…9", tr("Open or switch to an app on the bar")),
                ("Win + Shift + 1…9", tr("New window of that app")),
                ("Win + A", tr("Quick settings")),
                ("Win + B", tr("Apps in the background")),
                ("Win + V", tr("What you copied")),
                ("Alt + Tab", tr("Switch windows")),
                ("Ctrl + ↵", tr("Open a result as administrator")),
                ("Esc", tr("Close")),
            ] {
                if let Some(q) = l.row(t, "", 190.0) {
                    let w = l.ui.p.measure(k, 12.5, 600) + 20.0;
                    let r = rect(q.right() - w, q.cy() - 13.0, w, 26.0);
                    l.ui.material(r, 8.0, l.ui.c.track);
                    l.ui.center(k, r, 12.5, 600, l.ui.c.dim);
                }
            }
            l.note(tr("While a window that runs as administrator is in front, Windows keeps these keys to itself."));
        }
        Page::Ai => {
            l.section(tr("Where the numbers come from"));
            match st.found.t3 {
                Some(_) if !cfg.ai.t3 => l.toggle("T3 Code", "", false, |c| c.ai.t3 = true),
                Some(n) => {
                    let sub = format!(
                        "{} {}",
                        tr("Found:"),
                        plural(
                            n as u64,
                            "account with limits",
                            "accounts with limits",
                            ["konto z limitami", "konta z limitami", "kont z limitami"],
                            ["аккаунт с лимитами", "аккаунта с лимитами", "аккаунтов с лимитами"]
                        )
                    );
                    l.toggle("T3 Code", &sub, cfg.ai.t3, |c| c.ai.t3 ^= true)
                }
                None => {
                    l.row("T3 Code", tr("Not on this PC. It knows the limits of all accounts you use in it"), 0.0);
                }
            }
            if st.claude_ready {
                l.row("Claude Code", tr("Connected: limits update while you use it"), 0.0);
            } else {
                l.button("Claude Code", tr("Reads your limits from its status line, never your account"), tr("Connect"), Act::ClaudeSetup);
            }
            l.toggle("Codex", tr("Reads what it writes down on this PC"), cfg.ai.codex, |c| c.ai.codex ^= true);
            for (i, s) in cfg.ai.sources.iter().enumerate() {
                let name = if s.starts_with("https://") { short_url(s) } else { smooth_platform::util::file_stem(s) };
                let sub = match st.found.own.get(i) {
                    Some(0) => tr("No limits in there").to_string(),
                    Some(n) => plural(
                        *n as u64,
                        "account with limits",
                        "accounts with limits",
                        ["konto z limitami", "konta z limitami", "kont z limitami"],
                        ["аккаунт с лимитами", "аккаунта с лимитами", "аккаунтов с лимитами"],
                    ),
                    None => String::new(),
                };
                let gone = s.clone();
                l.button(&name, &sub, tr("Remove"), Act::Set(Rc::new(move |c| c.ai.sources.retain(|x| *x != gone))));
            }
            l.field(tr("Something else"), tr("A JSON file or an https:// address"), Field::Limits, "C:\\…\\limits.json");
            l.button(tr("Example of such a file"), tr("Any program or script can write one"), tr("Copy"), Act::Copy(EXAMPLE.into()));
            if !st.accounts.is_empty() {
                l.section(tr("Accounts"));
                for (p, seat) in st.accounts.iter().zip(seats(&cfg.ai, &st.accounts)) {
                    let used = p.main(cfg.ai.number, utc(st)).map_or(String::new(), |w| limit(&cfg.ai, w.used));
                    let sub = if p.maker == p.name { used } else { format!("{}, {used}", p.maker) };
                    let to = |s: Seat| -> Change {
                        let id = p.id.clone();
                        Rc::new(move |c: &mut Config| {
                            c.ai.accounts.insert(id.clone(), s);
                        })
                    };
                    l.pick(&p.name, &sub, &[(tr("On the bar"), Seat::Bar), (tr("In the panel"), Seat::Panel), (tr("Hidden"), Seat::Hidden)].map(|(n, s)| (n, seat == s, to(s))));
                }
            }
            l.section(tr("On the bar"));
            l.pick(
                tr("How much to show"),
                tr("A click always shows everything"),
                picks!(cfg.ai.detail, ai.detail; tr("Only rings") => Detail::Rings, tr("Numbers") => Detail::Numbers, tr("Names too") => Detail::Names),
            );
            l.pick(tr("Numbers and rings show"), "", picks!(cfg.ai.count, ai.count; tr("What is left") => Count::Left, tr("What is used") => Count::Used));
            l.pick(tr("Which limit"), "", picks!(cfg.ai.number, ai.number; tr("The most used") => Number::Fullest, tr("Session") => Number::Session, tr("Week") => Number::Week));
            let on = cfg.bar.order.contains(&Island::Ai);
            l.switch(tr("Show this island"), "", on, Act::Set(Rc::new(move |c| if on { c.bar.order.retain(|x| *x != Island::Ai) } else { c.bar.order.push(Island::Ai) })));
            l.section(tr("Notifications"));
            l.toggle(tr("Tell me about my limits"), tr("When one is nearly used up, and when it is back"), cfg.ai.warn, |c| c.ai.warn ^= true);
        }
        Page::Feeds => {
            l.section(tr("Weather"));
            match &cfg.weather.town {
                Some(t) => l.button(&t.name, &t.region, tr("Remove"), Act::Set(Rc::new(|c| c.weather.town = None))),
                None => {
                    l.field(tr("Town"), tr("Weather comes from Open-Meteo once you choose one"), Field::Town, tr("Search for a town"));
                    for t in st.towns.iter().take(6) {
                        l.button(&t.name, &t.region, tr("Choose"), Act::Town(t.clone()));
                    }
                }
            }
            l.pick(tr("Units"), "", picks!(cfg.weather.units, weather.units; "°C" => Units::Celsius, "°F" => Units::Fahrenheit));
            l.section(tr("Calendars"));
            for (i, u) in cfg.feeds.calendars.iter().enumerate() {
                l.button(
                    &short_url(u),
                    tr("Refreshes every half hour"),
                    tr("Remove"),
                    Act::Set(Rc::new(move |c| {
                        if i < c.feeds.calendars.len() {
                            c.feeds.calendars.remove(i);
                        }
                    })),
                );
            }
            l.field(tr("Add a calendar"), tr("Private .ics address from Google, Outlook or Apple"), Field::Calendar, "https://…");
            l.section(tr("Accounts"));
            l.field("GitHub", tr("Shows public contributions of this user"), Field::Github, tr("User name"));
        }
        Page::Privacy => {
            l.section(tr("What stays here"));
            l.note(tr("There is no account and no tracking. Notes, codes, clipboard and screen time live in one folder on this PC and are never sent anywhere."));
            l.toggle(tr("Remember what I copy"), tr("Passwords from password managers are always skipped"), cfg.feeds.clipboard, |c| c.feeds.clipboard ^= true);
            l.section(tr("What goes online"));
            l.note(tr("Opal gets updates from Falmz/Opal on GitHub. You can turn off update checks or automatic installation under About. Weather from Open-Meteo, calendars you add and public GitHub activity are optional. Web searches open in your browser."));
            l.button(tr("Your data"), "", tr("Open folder"), Act::Url(smooth_platform::util::data_dir().to_string_lossy().into_owned()));
        }
        Page::About => {
            l.section(smooth_core::APP);
            let u = &st.update;
            let title = format!("{} {}", tr("Version"), Version::own());
            let last = || u.looked.map_or(String::new(), |t| format!("{} {}", tr("looked at"), st.clock(minutes(t))));
            match (&u.stage, u.newer()) {
                (Stage::Fetching(_), _) => drop(l.row(&title, tr("Fetching the new version"), 0.0)),
                (Stage::Ready, _) => drop(l.row(&title, tr("Starting it"), 0.0)),
                (Stage::Pending, _) => l.button(&title, tr("Update downloaded. Waiting for the PC to be idle."), tr("See what is new"), Act::Open(What::Update)),
                (Stage::ManualPending, _) => l.button(&title, tr("Update downloaded. Click Update now to continue."), tr("Update now"), Act::Update),
                (Stage::Looking, _) => drop(l.row(&title, tr("Looking for a new version…"), 0.0)),
                (Stage::Failed(e), Some(_)) => l.button(&title, e, tr("See what is new"), Act::Open(What::Update)),
                (Stage::Failed(e), None) => l.button(&title, e, tr("Look again"), Act::LookForUpdate),
                (Stage::Rest, Some(r)) => l.button(&title, &tr("Opal {} is here").replace("{}", &r.version.to_string()), tr("See what is new"), Act::Open(What::Update)),
                (Stage::Rest, None) if u.looked.is_some() => l.button(&title, &format!("{} · {}", tr("This is the newest version"), last()), tr("Look again"), Act::LookForUpdate),
                (Stage::Rest, None) => l.button(&title, "", tr("Look for a new one"), Act::LookForUpdate),
            }
            l.toggle(tr("Look for new versions"), tr("Checks Falmz/Opal on GitHub every 6 hours"), cfg.general.updates, |c| c.general.updates ^= true);
            if cfg.general.updates {
                l.toggle(tr("Install automatically"), tr("Opal restarts to install updates when the PC is idle"), cfg.general.auto_install, |c| c.general.auto_install ^= true);
            }
            l.note(tr("Free software under the GPL 3.0 licence. An independent project, not connected with Microsoft."));
            l.button(tr("Quit"), tr("The Windows taskbar comes back at once"), tr("Quit"), Act::Quit);
        }
    }
}

/// Limits from anywhere, in the format of `usage::own`.
const EXAMPLE: &str = r#"{"name": "Budget", "windows": [{"label": "Tokens", "used": 40, "of": 200, "resets_at": "2027-02-01", "minutes": 43200}]}"#;

fn transparency(l: &mut List, label: &str, opacity: f32, slide: Slide) {
    let value = 1.0 - opacity;
    if let Some(q) = l.row(label, "", 278.0) {
        l.ui.slider(rect(q.right() - 274.0, q.cy() - 15.0, 216.0, 30.0), value, None, label, slide);
        l.ui.right(&format!("{:.0}%", value * 100.0), q, 13.0, 600, l.ui.c.text);
    }
}

fn accent(l: &mut List) {
    let st = l.ui.st;
    let cur = st.cfg.look.colors.get("accent").and_then(|s| smooth_core::color::Color::parse_rgba(s)).map(|c| c.hex()).unwrap_or_else(|| st.cfg.look.accent.clone());
    let Some(q) = l.row(tr("Accent"), tr("Automatic follows the wallpaper"), 321.0) else { return };
    let c = l.ui.c;
    let choices = ["", "windows", "#7aa2f7", "#a78bfa", "#f472b6", "#fb7185", "#fb923c", "#facc15", "#4ade80", "#2dd4bf"];
    let mut x = q.right();
    for hex in choices.iter().rev() {
        let r = rect(x - 28.0, q.cy() - 13.0, 26.0, 26.0);
        x -= 31.0;
        let letter = match *hex {
            "" => "A",
            "windows" => "W",
            _ => "",
        };
        let own = st.look.accent.filter(|_| *hex == "windows").map(|c| smooth_core::color::readable(smooth_core::color::rgb(c)));
        let col = own.or(smooth_core::color::Color::parse(hex)).unwrap_or(st.accent);
        l.ui.p.circle(r.cx(), r.cy(), 10.0, col);
        if !letter.is_empty() {
            l.ui.center(letter, r, 11.0, 600, smooth_core::color::rgb(0x101014));
        }
        if *hex == cur {
            l.ui.p.ring(r.cx(), r.cy(), 12.6, 1.8, 1.0, c.text, c.text);
        }
        let v = hex.to_string();
        let name = match *hex {
            "" => tr("Automatic"),
            "windows" => tr("As in Windows"),
            _ => hex,
        };
        l.ui.spot(
            r,
            name,
            13.0,
            Act::Set(Rc::new(move |c| {
                c.look.colors.remove("accent");
                c.look.accent = v.clone();
            })),
        )
        .role = Role::Radio(*hex == cur);
    }
}

fn short_url(u: &str) -> String {
    let host = u.split("//").nth(1).unwrap_or(u).split('/').next().unwrap_or(u);
    format!("{host}/…")
}

#[test]
fn liquid_glass_switch_round_trips_the_profile_and_rendered_controls() -> windows::core::Result<()> {
    use smooth_compose::Gfx;
    use windows::Win32::System::WinRT::*;

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() }
        }
    }
    unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
    let _apt = Apartment;
    let _queue =
        unsafe { CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA })? };
    let gfx = Gfx::new()?;
    let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, language: Lang::En, accent: None };
    let mut st = State::new(Config::default(), look);
    let original = st.cfg.clone();
    let ctx = Ctx { apps: 10, monitor: 1, w: 1920., h: 1080. };
    let draw = |st: &State| -> windows::core::Result<_> {
        let mut action = None;
        let pixels = gfx.offscreen(620, 550, 1., |p| {
            let mut ui = Ui::new(p, st, ctx);
            body(&mut ui, Page::Look);
            let switch = ui.out.spots.iter().find(|s| s.label == "Liquid Glass").unwrap();
            assert_eq!(switch.role, Role::Toggle(st.cfg.look.liquid_glass));
            let slider = ui.out.spots.iter().find(|s| matches!(s.act, Act::Slide(Slide::Refraction)));
            assert_eq!(slider.is_some(), st.pal.liquid && st.look.transparency && st.cfg.look.glass != Glass::Solid);
            if let Some(slider) = slider {
                assert_eq!(slider.role, Role::Slider);
                assert_eq!(slider.value, f32::from(st.cfg.look.refraction) / 100.);
            }
            let Act::Set(change) = &switch.act else { panic!("missing settings action") };
            action = Some(change.clone());
        })?;
        Ok((pixels, action.unwrap()))
    };
    st.pal = st.cfg.look.palette(true, st.accent, None, None);
    // A cached logo must survive a round trip without reloading its source.
    let icon = smooth_compose::Bitmap::new(32, 32, [30, 65, 160, 255].repeat(32 * 32));
    let sprite = |st: &State, opacity| gfx.offscreen(48, 48, 1., |p| draw_sprite(p, &st.pal, &Drawn::Icon(icon.clone(), opacity), rect(8., 8., 32., 32.)));
    let check_opacity = |st: &State| -> windows::core::Result<()> {
        let letter = |opacity| {
            gfx.offscreen(48, 48, 1., |p| {
                p.bar_contrast(0.);
                draw_sprite(p, &st.pal, &Drawn::Letter("Opal".into(), None, opacity), rect(8., 8., 32., 32.));
            })
        };
        let full = [sprite(st, 1.)?, letter(1.)?];
        for opacity in [0., 0.25, 0.5, 0.75] {
            let frames = [sprite(st, opacity)?, letter(opacity)?];
            for (&actual, &original) in frames.iter().flatten().zip(full.iter().flatten()) {
                let expected = (f32::from(original) * opacity).round() as u8;
                assert!(actual.abs_diff(expected) <= 1, "opacity {opacity}: {actual} instead of {expected}");
            }
        }
        Ok(())
    };
    let plain = sprite(&st, 1.)?;
    check_opacity(&st)?;
    let (before, enable) = draw(&st)?;
    enable(&mut st.cfg);
    st.pal = st.cfg.look.palette(true, st.accent, None, None);
    assert!(st.pal.liquid);
    let glass = sprite(&st, 1.)?;
    assert!(glass != plain && sprite(&st, 1.)? == glass);
    check_opacity(&st)?;
    let (after, disable) = draw(&st)?;
    assert!(before != after);
    st.cfg.look.glass = Glass::Solid;
    draw(&st)?;
    st.cfg.look.glass = original.look.glass;
    st.look.transparency = false;
    draw(&st)?;
    st.look.transparency = true;
    disable(&mut st.cfg);
    st.pal = st.cfg.look.palette(true, st.accent, None, None);
    assert_eq!(st.cfg, original);
    assert!(draw(&st)?.0 == before);
    assert!(sprite(&st, 1.)? == plain);
    Ok(())
}
