//! What typing in Start finds.
use crate::state::*;
use crate::ui::g;
use smooth_core::i18n::tr;
use smooth_core::removal::Remove;
use smooth_core::{calc, quickadd, search};

/// Pages of Windows settings people look for, with words they might type.
const PAGES: &[(&str, &str, char)] = &[
    ("Display", "ms-settings:display", g::SCREEN),
    ("Sound", "ms-settings:sound", g::SPEAKER),
    ("Bluetooth and devices", "ms-settings:bluetooth", g::BLUETOOTH),
    ("Wi-Fi", "ms-settings:network-wifi", g::WIFI[4]),
    ("Network and internet", "ms-settings:network", g::NETWORK),
    ("Wallpaper", "ms-settings:personalization-background", g::PICTURE),
    ("Colours", "ms-settings:personalization-colors", g::BRUSH),
    ("Installed apps", "ms-settings:appsfeatures", g::APPS),
    ("Default apps", "ms-settings:defaultapps", g::APPS),
    ("Startup apps", "ms-settings:startupapps", g::APPS),
    ("Windows Update", "ms-settings:windowsupdate", g::RESTART),
    ("Power and sleep", "ms-settings:powersleep", g::POWER),
    ("Storage", "ms-settings:storagesense", g::DISK),
    ("Mouse", "ms-settings:mousetouchpad", g::SETTINGS),
    ("Keyboard", "ms-settings:easeofaccess-keyboard", g::KEYBOARD),
    ("Language and region", "ms-settings:regionlanguage", g::GLOBE),
    ("Date and time", "ms-settings:dateandtime", g::CLOCK),
    ("Printers and scanners", "ms-settings:printers", g::FILE),
    ("Accounts", "ms-settings:yourinfo", g::PERSON),
    ("Privacy and security", "ms-settings:privacy", g::SHIELD),
    ("Windows Security", "windowsdefender:", g::SHIELD),
    ("Night light", "ms-settings:nightlight", g::NIGHT),
    ("Taskbar", "ms-settings:taskbar", g::APPS),
    ("About this PC", "ms-settings:about", g::INFO),
];

fn hit(title: &str, sub: &str, icon: IconRef, kind: &'static str, act: Act, score: i32) -> Hit {
    Hit { title: title.into(), sub: sub.into(), icon, act, kind, more: vec![], score }
}

fn app_hit(st: &State, app: &smooth_platform::apps::App, score: i32) -> Hit {
    let id = &app.id;
    let key = st.cfg.bar.icons.get(id).unwrap_or(id).clone();
    let game = id.starts_with("steam:");
    hit(&app.name, "", IconRef::App(key), if game { tr("Game") } else { tr("App") }, Act::Launch(id.clone()), score)
}
/// Where the program of an app is.
pub fn place(st: &State, id: &str) -> Option<(char, &'static str, Act)> {
    let a = st.app(id);
    let act = match a {
        // A pinned program goes by its path.
        None if id.contains(":\\") => Act::Reveal(id.into()),
        Some(a) if a.target.contains(":\\") => Act::Reveal(a.target.clone()),
        Some(a) if !a.place.is_empty() => Act::Url(a.place.clone()),
        _ => return None,
    };
    Some((g::FOLDER, tr("Open file location"), act))
}
/// What else can be done with an app: to run it, to have it at hand, to be rid of it.
pub fn with_app(st: &State, id: &str) -> [Vec<(char, &'static str, Act)>; 3] {
    let mut run = vec![];
    if !id.starts_with("steam:") {
        run.push((g::SHIELD, tr("Run as administrator"), Act::Admin(id.into())));
    }
    run.extend(place(st, id));
    if let Some((family, _)) = id.split_once('!') {
        run.push((g::SETTINGS, tr("App settings"), Act::Url(format!("ms-settings:appsfeatures-app?{family}"))));
    }
    let mut v = vec![];
    let start = crate::views::start::pinned(st).iter().any(|p| p == id);
    v.push(if start { (g::UNPIN, tr("Unpin from Start"), Act::StartPin(id.into(), false)) } else { (g::PIN, tr("Pin to Start"), Act::StartPin(id.into(), true)) });
    let bar = st.pins().iter().any(|p| p == id);
    v.push(if bar { (g::UNPIN, tr("Unpin from the bar"), Act::Unpin(id.into())) } else { (g::PIN, tr("Pin to the bar"), Act::Pin(id.into())) });
    let gone = match st.app(id).map_or(&Remove::No, |a| &a.remove) {
        Remove::No => vec![],
        // Steam asks by itself, and the list of Windows has a button of its own.
        Remove::Steam(_) => vec![(g::DELETE, tr("Uninstall…"), Act::Uninstall(id.into()))],
        Remove::List => vec![(g::DELETE, tr("Uninstall…"), Act::Url("ms-settings:appsfeatures".into()))],
        Remove::Package(_) | Remove::Entry(_) => vec![(g::DELETE, tr("Uninstall…"), Act::Open(What::Menu(Menu::Uninstall(id.into()))))],
    };
    [run, v, gone]
}
/// After something was pinned or unpinned, with the results still on the screen.
pub fn pins_changed(st: &mut State) {
    let mut hits = std::mem::take(&mut st.results);
    app_actions(st, &mut hits);
    st.results = hits;
}

fn app_actions(st: &State, hits: &mut [Hit]) {
    for h in hits.iter_mut().take(crate::views::start::ROWS) {
        if let Act::Launch(id) = &h.act {
            h.more = with_app(st, id).concat();
        }
    }
}
pub fn file_hit(f: &smooth_platform::files::Hit) -> Hit {
    let dir = std::path::Path::new(&f.path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let mut h = hit(&f.name, &dir, IconRef::File(f.path.clone()), if f.folder { tr("Folder") } else { tr("File") }, Act::Url(f.path.clone()), 60);
    h.more = vec![(g::FOLDER, tr("Show in folder"), Act::Reveal(f.path.clone())), (g::COPY, tr("Copy the path"), Act::Copy(f.path.clone()))];
    h
}

/// Everything that can be answered at once. Files arrive later, from `file_hit`.
pub fn results(st: &State, query: &str) -> Vec<Hit> {
    let q = query.trim();
    if q.is_empty() {
        return vec![];
    }
    let mut v = vec![];
    if let Some(x) = calc::eval(q) {
        let s = calc::show(x);
        v.push(hit(&s, q, IconRef::Glyph(g::CALC), tr("Result"), Act::Copy(s.replace(' ', "")), 1000));
    }
    let words: Vec<&str> = q.split_whitespace().collect();
    if words.len() > 1 && ["timer", "minutnik", "таймер"].contains(&words[0].to_lowercase().as_str()) {
        let start = if words[1].to_lowercase() == "на" { 2 } else { 1 };
        if let Some(s) = quickadd::duration(&words[start..].join(" ")) {
            v.push(hit(&format!("{} {}", tr("Timer"), smooth_core::date::exact(s)), "", IconRef::Glyph(g::TIMER), tr("Command"), Act::Timer(s), 990));
        }
    }
    if let Some((name, url)) = search::shortcut(q) {
        v.push(hit(&format!("{}: {}", name, words[1..].join(" ")), "", IconRef::Glyph(g::GLOBE), tr("Web"), Act::Url(url), 950));
    }
    let matcher = search::Query::new(q);
    for a in &st.apps {
        if let Some(s) = matcher.score(&a.name) {
            // Something already open or pinned is more likely to be meant.
            let known = st.tasks.iter().any(|t| t.id == a.id) as i32 * 25;
            v.push(app_hit(st, a, s.saturating_add(known)));
        }
    }
    let commands: [(&'static str, char, Act); 13] = [
        ("Settings", g::SETTINGS, Act::Open(What::Settings(Page::General))),
        ("Lock", g::LOCK, Act::Session(Session::Lock)),
        ("Sleep", g::MOON, Act::Session(Session::Sleep)),
        ("Restart", g::RESTART, Act::Session(Session::Restart)),
        ("Shut down", g::POWER, Act::Session(Session::ShutDown)),
        ("Sign out", g::SIGN_OUT, Act::Session(Session::SignOut)),
        ("Focus", g::FOCUS, Act::Focus),
        ("Quick settings", g::SETTINGS, Act::Open(What::Quick(Quick::Main))),
        ("Screenshot", g::PICTURE, Act::Open(What::Quick(Quick::Capture))),
        ("Clipboard", g::STASH, Act::Open(What::Clips)),
        ("Colour picker", g::PICKER, Act::Capture(Capture::Picker)),
        ("Task Manager", g::SPEED, Act::Url("taskmgr.exe".into())),
        ("Weather", g::SUN, Act::Open(What::Weather)),
    ];
    for (name, glyph, act) in commands {
        if name == "Weather" && st.weather.is_none() {
            continue;
        }
        if let Some(s) = matcher.score(tr(name)).max(matcher.score(name)) {
            v.push(hit(tr(name), smooth_core::APP, IconRef::Glyph(glyph), tr("Command"), act, s - 30));
        }
    }
    for (name, url, glyph) in PAGES {
        if let Some(s) = matcher.score(tr(name)).max(matcher.score(name)) {
            v.push(hit(tr(name), tr("Windows settings"), IconRef::Glyph(*glyph), tr("Settings"), Act::Url(url.to_string()), s - 45));
        }
    }
    for w in &st.wins {
        if q.chars().count() >= 3 {
            if let Some(s) = matcher.score(&w.title).filter(|s| *s > 100) {
                let id = st.owner.get(&w.hwnd).cloned().unwrap_or_default();
                v.push(hit(&w.title, &st.app_name(&id), IconRef::App(id), tr("Open window"), Act::Window(w.hwnd), s - 70));
            }
        }
    }
    if let Some(u) = search::as_url(q) {
        v.push(hit(q, tr("Open in the browser"), IconRef::Glyph(g::GLOBE), tr("Web"), Act::Url(u), 940));
    }
    let e = st.cfg.search.engine;
    v.push(hit(q, &format!("{} {}", tr("Search with"), e.name()), IconRef::Glyph(g::GLOBE), tr("Web"), Act::Url(e.url(q)), 40));
    sort(&mut v);
    app_actions(st, &mut v);
    v
}
fn sort(v: &mut [Hit]) {
    v.sort_by(|a, b| b.score.cmp(&a.score).then(a.title.len().cmp(&b.title.len())));
}

// Two files can share a name and a button label. A result that moved under
// the pointer while the button was down must not inherit the click.
pub fn target<'a>(st: &'a State, act: &'a Act) -> Option<&'a str> {
    let act = match act {
        Act::Result(i) => &st.results.get(*i)?.act,
        other => other,
    };
    match act {
        Act::Url(s) | Act::Launch(s) | Act::Admin(s) | Act::Copy(s) | Act::Reveal(s) | Act::Pin(s) | Act::Unpin(s) | Act::StartPin(s, _) | Act::Uninstall(s) => Some(s),
        _ => None,
    }
}

fn selection(st: &State) -> Option<Hit> {
    // The automatic top suggestion follows the best match until the user
    // navigates down the list. Keep a file stable across the two index reads.
    st.results.get(st.selected).filter(|h| st.selected != 0 || matches!(h.icon, IconRef::File(_))).cloned()
}

fn restore(st: &mut State, selected: Option<Hit>) {
    st.selected = selected
        .and_then(|old| {
            st.results.iter().take(crate::views::start::ROWS).position(|h| {
                h.icon == old.icon
                    && h.title == old.title
                    && h.sub == old.sub
                    && match (&h.act, &old.act) {
                        (Act::Window(a), Act::Window(b)) => a == b,
                        _ => target(st, &h.act) == target(st, &old.act),
                    }
            })
        })
        .unwrap_or(0);
}

pub fn replace_results(st: &mut State, hits: Vec<Hit>) {
    let selected = selection(st);
    st.results = hits;
    restore(st, selected);
}

pub fn merge_files(st: &mut State, files: &[smooth_platform::files::Hit]) {
    let selected = selection(st);
    st.results.retain(|h| !matches!(h.icon, IconRef::File(_)));
    st.results.extend(files.iter().map(file_hit));
    sort(&mut st.results);
    restore(st, selected);
}
/// Recompute search results after the app list changed, keeping file hits that arrived earlier.
pub fn refresh(st: &State, query: &str, previous: &[Hit]) -> Vec<Hit> {
    let mut v = results(st, query);
    if st.cfg.search.files && !v.is_empty() {
        v.extend(previous.iter().filter(|h| matches!(h.icon, IconRef::File(_))).cloned());
        sort(&mut v);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state() -> State {
        let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, language: smooth_core::config::Lang::En, accent: None };
        let mut st = State::new(Default::default(), look);
        st.apps = ["Notepad", "Notion", "Steam", "Calculator"].iter().map(|n| smooth_platform::apps::App { id: n.to_lowercase(), name: n.to_string(), ..Default::default() }).collect();
        st
    }
    #[test]
    fn the_obvious_answer_comes_first() {
        let st = state();
        let first = |q: &str| results(&st, q)[0].title.clone();
        assert_eq!(first("notep"), "Notepad");
        assert_eq!(first("2+2*3"), "8");
        assert_eq!(first("timer 10"), "Timer 10m");
        assert_eq!(first("yt lofi beats"), "YouTube: lofi beats");
        assert_eq!(first("rust-lang.org"), "rust-lang.org");
        assert_eq!(first("shut"), "Shut down");
        assert_eq!(first("how tall is the eiffel tower"), "how tall is the eiffel tower");
        assert!(results(&st, "  ").is_empty());
    }
    #[test]
    fn russian_timer_and_app_search() {
        let mut st = state();
        st.apps.push(smooth_platform::apps::App { id: "report".into(), name: "Отчёт".into(), ..Default::default() });
        assert!(matches!(results(&st, "Таймер на 1 час 5 минут")[0].act, Act::Timer(3900)));
        assert!(matches!(results(&st, "таймер 10")[0].act, Act::Timer(600)));
        assert!(matches!(&results(&st, "ОТЧЕТ")[0].act, Act::Launch(id) if id == "report"));
    }
    #[test]
    fn pinning_from_the_results_can_be_taken_back() {
        let mut st = state();
        st.results = results(&st, "notep");
        let can = |st: &State, on: bool| st.results[0].more.iter().any(|m| matches!(&m.2, Act::StartPin(id, x) if id == "notepad" && *x == on));
        assert!(can(&st, true) && !can(&st, false));
        st.cfg.bar.start_pins = Some(vec!["notepad".into()]);
        pins_changed(&mut st);
        assert!(can(&st, false) && !can(&st, true));
        assert!(st.results.iter().filter(|h| !matches!(h.act, Act::Launch(_))).all(|h| h.more.is_empty()));
    }
    #[test]
    fn an_app_can_be_found_and_removed() {
        let mut st = state();
        let what = |st: &State, id: &str| with_app(st, id).concat().iter().map(|m| m.1).collect::<Vec<_>>();
        let (at, off) = ("Open file location", "Uninstall…");
        assert!(![at, off].iter().any(|t| what(&st, "notepad").contains(t)));
        (st.apps[0].target, st.apps[0].remove) = (r"C:\Notes\n.exe".into(), Remove::Entry(Default::default()));
        assert!([at, off].iter().all(|t| what(&st, "notepad").contains(t)));
        // Nothing goes without a question.
        assert!(with_app(&st, "notepad")[2].iter().all(|m| matches!(&m.2, Act::Open(What::Menu(Menu::Uninstall(id))) if id == "notepad")));
        (st.apps[1].id, st.apps[1].place) = ("Notion_x!App".into(), r"C:\Apps\Notion".into());
        assert!([at, "App settings"].iter().all(|t| what(&st, "Notion_x!App").contains(t)));
        assert!(what(&st, r"D:\tool.exe").contains(&at));
    }
    /// Reads the sources, so that no text of the interface is forgotten.
    #[test]
    fn everything_has_a_translation() {
        fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
            for f in std::fs::read_dir(dir).unwrap().flatten() {
                if f.path().is_dir() {
                    walk(&f.path(), out);
                } else if f.path().extension().is_some_and(|e| e == "rs") {
                    let s = std::fs::read_to_string(f.path()).unwrap();
                    let source = s.split("mod tests {").next().unwrap_or_default();
                    for (i, prefix) in source.match_indices("tr(\"") {
                        if source[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                            continue;
                        }
                        if let Some((key, _)) = source[i + prefix.len()..].split_once('"') {
                            out.push(key.to_owned());
                        }
                    }
                }
            }
        }
        let mut all: Vec<String> = PAGES.iter().map(|p| p.0.to_string()).collect();
        let shell = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        walk(&shell.join("src"), &mut all);
        walk(&shell.join("../core/src"), &mut all);
        assert!(all.len() > 300);
        let missing: Vec<_> = all.iter().filter(|t| !smooth_core::i18n::known(t)).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
    #[test]
    fn the_web_is_always_an_option() {
        assert!(results(&state(), "zzzz").iter().any(|h| matches!(&h.act, Act::Url(u) if u.contains("zzzz"))));
    }
    #[test]
    fn a_late_file_result_keeps_the_chosen_path_even_if_names_match() {
        let mut st = state();
        let file = |path: &str| smooth_platform::files::Hit { name: "notes.txt".into(), path: path.into(), folder: false };
        let chosen = file(r"C:\home\notes.txt");
        let other = file(r"D:\archive\notes.txt");
        merge_files(&mut st, std::slice::from_ref(&chosen));
        let button = Act::Result(0);
        let pressed = target(&st, &button).unwrap().to_owned();
        merge_files(&mut st, &[other, chosen]);
        assert_ne!(target(&st, &button).unwrap(), pressed);
        assert_eq!(st.selected, 1);
        assert_eq!(target(&st, &Act::Result(st.selected)).unwrap(), pressed);
        merge_files(&mut st, &[]);
        assert_eq!(st.selected, 0);
        assert!(target(&st, &button).is_none());
    }

    #[test]
    fn a_file_batch_does_not_change_a_keyboard_choice_or_keep_disabled_hits() {
        let mut st = state();
        st.results = results(&st, "notep");
        st.selected = st.results.iter().position(|h| h.score == 40).unwrap();
        let selected = st.results[st.selected].title.clone();
        merge_files(&mut st, &[smooth_platform::files::Hit { name: "note.txt".into(), path: r"C:\note.txt".into(), folder: false }]);
        assert_eq!(st.results[st.selected].title, selected);
        assert!(st.results.iter().any(|h| matches!(h.icon, IconRef::File(_))));
        st.cfg.search.files = false;
        assert!(!refresh(&st, "notep", &st.results).iter().any(|h| matches!(h.icon, IconRef::File(_))));
    }

    #[test]
    fn only_visible_app_rows_need_action_menus() {
        let mut st = state();
        st.apps = (0..200).map(|i| smooth_platform::apps::App { id: format!("app{i}"), name: format!("Opal test {i}"), ..Default::default() }).collect();
        st.results = results(&st, "opal test");
        for _ in 0..2 {
            let rows = crate::views::start::ROWS;
            assert!(st.results[..rows].iter().all(|h| !h.more.is_empty()));
            assert!(st.results[rows..].iter().all(|h| h.more.is_empty()));
            pins_changed(&mut st);
        }
    }

    #[test]
    fn refresh_drops_uninstalled_apps_and_keeps_files() {
        let mut st = state();
        let mut prev = results(&st, "notep");
        prev.push(file_hit(&smooth_platform::files::Hit { name: "notes.txt".into(), path: r"C:\notes.txt".into(), folder: false }));
        st.apps.retain(|a| a.id != "notepad");
        let after = refresh(&st, "notep", &prev);
        assert!(!after.iter().any(|h| matches!(&h.act, Act::Launch(id) if id == "notepad")));
        assert!(after.iter().any(|h| matches!(&h.icon, IconRef::File(p) if p == r"C:\notes.txt")));
    }
}
