//! Updating. The new version is fetched, checked and tried before anything is replaced. The old file
//! stays next to it, and that old program watches over the first seconds of the new one: if it does not
//! start, everything goes back to how it was.
use crate::jobs::{Link, Msg};
use crate::{guard, win};
use smooth_core::i18n::tr;
use smooth_core::release::{self, Memory, Release, LARGEST, REPO};
use smooth_core::store;
use smooth_platform::util::{sha256, thread};
use smooth_platform::web;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS};

/// What came of looking for a new version.
pub enum Answer {
    Newest(Release),
    Silence,
}

/// What is remembered between two runs.
pub fn memory_file() -> PathBuf {
    crate::app::file("update-batteryhub.json")
}
fn exe() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}
/// Older clients run <any-name>.new.exe --version and require their original product ID.
/// Keep this handshake stable even for an update of a renamed portable copy.
pub fn version_name(path: &Path) -> &'static str {
    if path.file_name().is_some_and(|s| s.to_string_lossy().ends_with(".new.exe")) {
        smooth_core::LEGACY_ID
    } else {
        smooth_core::APP
    }
}
/// The files next to the program that updating needs: the one to come and the one before.
fn new(exe: &Path) -> PathBuf {
    exe.with_extension("new.exe")
}
fn old(exe: &Path) -> PathBuf {
    exe.with_extension("old.exe")
}
/// Once nobody needs them any more.
pub fn clean() {
    for f in [new(&exe()), old(&exe())] {
        let _ = std::fs::remove_file(f);
    }
}

pub fn look(link: &Link) {
    let link = link.clone();
    thread("update", move || link.send(Msg::Release(latest(|url| web::get(url).ok()))));
}

fn latest(mut get: impl FnMut(&str) -> Option<String>) -> Answer {
    // The anonymous API quota is shared by everyone on the same public IP.
    // Releases also carry a public copy of the metadata, subject to the same checks.
    let api = format!("https://api.github.com/repos/{REPO}/releases/latest");
    if let Some(r) = get(&api).as_deref().and_then(release::read) {
        return Answer::Newest(r);
    }
    let manifest = format!("https://github.com/{REPO}/releases/latest/download/smooth-update.json");
    get(&manifest).as_deref().and_then(release::read_manifest).map_or(Answer::Silence, Answer::Newest)
}

/// These activities must survive an update request. Check both before a manual
/// download and again at handover, since either may start during the download.
pub fn blocker(recording: bool, editing: bool) -> Option<(&'static str, &'static str)> {
    if recording {
        Some((tr("Screen recording"), tr("Stop screen recording before updating.")))
    } else if editing {
        Some((tr("Image editor"), tr("Close the image editor first")))
    } else {
        None
    }
}

/// Prepare the replacement off the UI thread, but let the UI decide when to restart.
pub fn fetch(link: &Link, r: Release, automatic: bool) {
    let link = link.clone();
    thread("update", move || {
        let done = bytes(&link, &r).and_then(|b| prepare(&exe(), &b, &r));
        link.send(Msg::Prepared(done, automatic));
    });
}
fn bytes(link: &Link, r: &Release) -> Result<Vec<u8>, String> {
    let mut told = 0;
    let part = |n: usize| {
        let p = (n as u64 * 100 / r.size.max(1)).min(100);
        if p >= told + 2 {
            told = p;
            link.send(Msg::Fetched(p as f32 / 100.0));
        }
    };
    let b = web::fetch(&r.url, r.size.min(LARGEST) as usize, part).map_err(|e| e.message())?;
    if b.len() as u64 != r.size || sha256(&b) != r.sum {
        return Err(tr("What arrived is not what was published").into());
    }
    Ok(b)
}

fn prepare(exe: &Path, bytes: &[u8], r: &Release) -> Result<(), String> {
    let (new, old) = (new(exe), old(exe));
    let write = || {
        use std::io::Write;
        let mut f = std::fs::File::create(&new)?;
        f.write_all(bytes)?;
        f.sync_all()
    };
    // A folder that belongs to administrators, for example.
    write().map_err(|e| format!("{} {e}", tr("Opal cannot change its own file:")))?;
    if says(&new).as_deref() != Some(&format!("{} {}", version_name(&new), r.version)) {
        let _ = std::fs::remove_file(&new);
        return Err(tr("The new version does not start on this computer").into());
    }
    make_room(&old, Duration::from_secs(30));
    Ok(())
}

pub fn discard() {
    let _ = std::fs::remove_file(new(&exe()));
}

pub fn install(r: &Release, trial: bool) -> Result<(), String> {
    replace(&exe(), r, trial)
}

fn replace(exe: &Path, r: &Release, trial: bool) -> Result<(), String> {
    let (new, old) = (new(exe), old(exe));
    // The staged file might have been on disk for hours. Verify it again before the swap.
    let unchanged = std::fs::metadata(&new).is_ok_and(|m| m.len() == r.size && m.len() <= LARGEST) && std::fs::read(&new).is_ok_and(|b| sha256(&b) == r.sum);
    if !unchanged {
        return Err(tr("What arrived is not what was published").into());
    }
    // Windows lets a program that is running be renamed, but not overwritten.
    let swapped = std::fs::rename(exe, &old).and_then(|_| std::fs::rename(&new, exe).inspect_err(|_| drop(std::fs::rename(&old, exe))));
    swapped.map_err(|e| format!("{} {e}", tr("Opal cannot change its own file:")))?;
    let mut c = Command::new(&old);
    c.args(["--handover", &std::process::id().to_string(), &r.version.to_string()]).args(trial.then_some("--try"));
    c.creation_flags(CREATE_NEW_PROCESS_GROUP.0 | DETACHED_PROCESS.0).spawn().map(drop).map_err(|e| {
        let _ = std::fs::rename(exe, &new);
        let _ = std::fs::rename(&old, exe);
        e.to_string()
    })
}
/// Right after an update the program before it still watches over this one, and Windows keeps the file of whatever is running.
fn make_room(old: &Path, time: Duration) {
    let since = Instant::now();
    while std::fs::remove_file(old).is_err() && old.exists() && since.elapsed() < time {
        std::thread::sleep(Duration::from_millis(200));
    }
}
/// What a program answers to `--version`, if it does so within a moment.
fn says(exe: &Path) -> Option<String> {
    let mut p = Command::new(exe).arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0).spawn().ok()?;
    // Whoever looks for viruses wants to see a new program first, and may take a while.
    let end = wait(&mut p, Duration::from_secs(20));
    if end.is_none() {
        let _ = p.kill();
    }
    let out = p.wait_with_output().ok()?;
    end.filter(|ok| *ok).map(|_| String::from_utf8_lossy(&out.stdout).trim().to_string())
}
/// `Some(true)`: it has ended well. `None`: it is still running after that time.
fn wait(p: &mut Child, time: Duration) -> Option<bool> {
    let since = Instant::now();
    loop {
        if let Ok(Some(s)) = p.try_wait() {
            return Some(s.success());
        }
        if since.elapsed() > time {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The old program, started under its new name: wait for the running copy to end, start the new one,
/// and take its place again if it ends badly or never gets anywhere.
pub fn hand_over(pid: u32, version: &str, args: &[String]) {
    if !guard::ended(pid, Duration::from_secs(20)) {
        smooth_platform::wins::end(pid);
    }
    let me = exe();
    // smooth.old.exe → smooth.exe
    let exe = me.with_extension("").with_extension("exe");
    if exe == me {
        return;
    }
    let start = || Command::new(&exe).args(args).creation_flags(CREATE_NEW_PROCESS_GROUP.0 | DETACHED_PROCESS.0).spawn();
    let ok = start().is_ok_and(|mut p| match wait(&mut p, Duration::from_secs(20)) {
        // Somebody may have closed it already.
        Some(ok) => ok,
        None if win::there() => true,
        None => {
            let _ = p.kill();
            false
        }
    });
    if ok {
        return;
    }
    // Its guard may still be busy with the taskbar, so the file can be renamed but not deleted.
    let _ = std::fs::remove_file(new(&exe));
    if std::fs::rename(&exe, new(&exe)).and_then(|_| std::fs::rename(&me, &exe)).is_ok() {
        let mut m: Memory = store::load(&memory_file());
        m.failed = version.into();
        let _ = store::save(&memory_file(), &m);
    }
    let _ = start();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_recording_or_an_editor_blocks_restart_even_after_the_other_closes() {
        assert_eq!(blocker(true, true), blocker(true, false));
        assert!(blocker(true, false).is_some());
        assert!(blocker(false, true).is_some());
        assert_eq!(blocker(false, false), None);
    }
    #[test]
    fn public_metadata_works_without_the_api() {
        let json = serde_json::json!({
            "tag_name":"v9.1.0", "draft":false, "prerelease":false,
            "html_url":"https://github.com/Falmz/smooth/releases/tag/v9.1.0",
            "assets":[{"name":"smooth.exe", "size":8, "digest":format!("sha256:{}", sha256(b"contents")),
                       "url":"https://api.github.com/repos/Falmz/smooth/releases/assets/42",
                       "browser_download_url":"https://github.com/Falmz/smooth/releases/download/v9.1.0/smooth.exe"}]
        })
        .to_string();
        let mut requests = Vec::new();
        let answer = latest(|url| {
            requests.push(url.to_owned());
            (requests.len() == 2).then(|| json.clone())
        });
        assert_eq!(requests, ["https://api.github.com/repos/Falmz/Opal/releases/latest", "https://github.com/Falmz/Opal/releases/latest/download/smooth-update.json"]);
        let Answer::Newest(r) = answer else { panic!("expected the fallback manifest") };
        assert_eq!(r.version, release::Version(9, 1, 0));
        assert_eq!(r.page, "https://github.com/Falmz/Opal/releases/tag/v9.1.0");
        assert_eq!(r.api, "https://api.github.com/repos/Falmz/Opal/releases/assets/42");
        assert_eq!(r.url, "https://github.com/Falmz/Opal/releases/download/v9.1.0/smooth.exe");
        let direct = latest(|url| {
            assert_eq!(url, "https://api.github.com/repos/Falmz/Opal/releases/latest");
            Some(json.replace("Falmz/smooth", "Falmz/Opal"))
        });
        assert!(matches!(direct, Answer::Newest(current) if current == r));
        assert!(matches!(latest(|url| url.ends_with("/latest").then(|| json.clone())), Answer::Silence));
        assert!(matches!(latest(|_| Some(json.replace("Falmz", "untrusted"))), Answer::Silence));
        assert!(matches!(latest(|_| None), Answer::Silence));
    }
    #[test]
    fn product_and_staged_versions() {
        for name in ["Opal.exe", "smooth (1).exe", "portable.exe"] {
            let path = Path::new(name);
            assert_eq!(version_name(path), "Opal");
            assert_eq!(version_name(&new(path)), "Smooth");
        }
    }

    #[test]
    fn names_of_the_files() {
        let exe = Path::new(r"C:\Some.folder\smooth.exe");
        assert_eq!(new(exe), Path::new(r"C:\Some.folder\smooth.new.exe"));
        assert_eq!(old(exe).with_extension("").with_extension("exe"), exe);
    }
    /// Two updates in a row: the second one waits for the watch of the first to end.
    #[test]
    fn waits_for_a_file_in_use() {
        use std::os::windows::fs::OpenOptionsExt;
        let old = std::env::temp_dir().join(format!("smooth-room-{}.exe", std::process::id()));
        std::fs::write(&old, "the one before").unwrap();
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&old).unwrap();
        make_room(&old, Duration::from_millis(100));
        assert!(old.exists());
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        make_room(&old, Duration::from_secs(20));
        assert!(!old.exists());
        t.join().unwrap();
    }
    /// Something that is not the program must leave the running one alone.
    #[test]
    fn a_wrong_file_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("smooth-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("smooth.exe");
        std::fs::write(&exe, "the old one").unwrap();
        let r = Release { version: release::Version(9, 9, 9), notes: vec![], url: String::new(), api: String::new(), size: 0, sum: String::new(), page: String::new() };
        assert!(prepare(&exe, b"not a program", &r).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "the old one");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::write(new(&exe), b"tamper").unwrap();
        let r = Release { size: 6, sum: sha256(b"secure"), ..r };
        assert!(replace(&exe, &r, true).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "the old one");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
