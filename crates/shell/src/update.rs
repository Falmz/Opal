//! Updating. The new version is fetched, checked and tried before anything is replaced. The old file
//! stays next to it, and that old program watches over the first seconds of the new one: if it does not
//! start, everything goes back to how it was.
mod verified;
use crate::jobs::{Link, Msg};
use crate::{guard, win};
use smooth_core::i18n::tr;
use smooth_core::release::{self, Memory, Release, LARGEST, REPO};
use smooth_core::store;
use smooth_platform::util::thread;
use smooth_platform::web;
use std::fs::File;
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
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
        let mut told = 0;
        let done = prepare(&exe(), &r, |file| {
            let mut received = 0;
            web::download(&r.url, r.size as usize, |chunk| {
                file.write_all(chunk)?;
                received += chunk.len() as u64;
                let p = received * 100 / r.size;
                if p >= told + 2 {
                    told = p;
                    link.send(Msg::Fetched(p as f32 / 100.0));
                }
                Ok(())
            })
            .map_err(|e| e.message())
        });
        link.send(Msg::Prepared(done, automatic));
    });
}

fn mismatch() -> String {
    tr("What arrived is not what was published").into()
}

fn change_error(e: std::io::Error) -> String {
    format!("{} {e}", tr("Opal cannot change its own file:"))
}

fn prepare(exe: &Path, r: &Release, download: impl FnOnce(&mut File) -> Result<(), String>) -> Result<(), String> {
    if !(1..=LARGEST).contains(&r.size) {
        return Err(mismatch());
    }
    let path = new(exe);
    // Never truncate an existing file or follow a link at the staging name.
    let mut file = File::options().write(true).create_new(true).share_mode(0).open(&path).map_err(change_error)?;
    let written = download(&mut file).and_then(|()| file.sync_all().map_err(change_error));
    drop(file);
    let check = written.and_then(|()| verified::check(&path, r, false).ok_or_else(mismatch));
    let checked = check.inspect_err(|_| drop(std::fs::remove_file(&path)))?;
    let version = says(&path);
    drop(checked);
    if version.as_deref() != Some(&format!("{} {}", version_name(&path), r.version)) {
        let _ = std::fs::remove_file(&path);
        return Err(tr("The new version does not start on this computer").into());
    }
    make_room(&old(exe), Duration::from_secs(30));
    Ok(())
}

pub fn discard() {
    let _ = std::fs::remove_file(new(&exe()));
}

pub fn install(r: &Release, trial: bool) -> Result<(), String> {
    replace(&exe(), r, trial)
}

fn replace(exe: &Path, r: &Release, trial: bool) -> Result<(), String> {
    swap(exe, r, |old| {
        let mut c = Command::new(old);
        c.args(["--handover", &std::process::id().to_string(), &r.version.to_string()]).args(trial.then_some("--try"));
        c.creation_flags(CREATE_NEW_PROCESS_GROUP.0 | DETACHED_PROCESS.0).spawn().map(drop).map_err(|e| e.to_string())
    })
}

// Neither the backup nor a file created between the two moves may be
// overwritten. All names are in the same directory.
fn move_into_empty(from: &Path, to: &Path) -> Result<(), String> {
    use windows::{core::HSTRING, Win32::Storage::FileSystem::MoveFileW};
    unsafe { MoveFileW(&HSTRING::from(from.as_os_str()), &HSTRING::from(to.as_os_str())) }.map_err(|e| format!("{} {e}", tr("Opal cannot change its own file:")))
}

fn swap(exe: &Path, r: &Release, start: impl FnOnce(&Path) -> Result<(), String>) -> Result<(), String> {
    let (new, old) = (new(exe), old(exe));
    // The staged file might have been on disk for hours. Verify it again before the swap.
    let checked = verified::check(&new, r, true).ok_or_else(mismatch)?;
    let original = verified::open(exe, true).ok_or_else(mismatch)?;
    move_into_empty(exe, &old)?;
    if let Err(error) = move_into_empty(&new, exe) {
        move_into_empty(&old, exe)?;
        return Err(error);
    }
    let launch = || {
        let _installed = verified::after_move(exe, &checked).ok_or_else(mismatch)?;
        let _backup = verified::after_move(&old, &original).ok_or_else(mismatch)?;
        start(&old)
    };
    if let Err(error) = launch() {
        move_into_empty(exe, &new)?;
        move_into_empty(&old, exe)?;
        return Err(error);
    }
    Ok(())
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

fn handover_target(me: &Path, pid: u32, version: &str, args: &[String]) -> Option<PathBuf> {
    let target = me.with_extension("").with_extension("exe");
    let next = release::Version::parse(version)?;
    if pid == 0 || pid == std::process::id() || old(&target) != me || next <= release::Version::own() || version != next.to_string() {
        return None;
    }
    if !args.is_empty() && !matches!(args, [flag] if flag == "--try") {
        return None;
    }
    Some(target)
}

/// The old program, started under its new name: wait for the running copy to end, start the new one,
/// and take its place again if it ends badly or never gets anywhere.
pub fn hand_over(pid: u32, version: &str, args: &[String]) {
    let me = exe();
    let Some(exe) = handover_target(&me, pid, version, args) else { return };
    // A numeric PID is not proof of ownership. Never terminate a process
    // supplied on the command line or start a competing panel on timeout.
    if !guard::ended(pid, Duration::from_secs(20)) {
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
        if let Ok(previous) = store::try_load::<Memory>(&memory_file()) {
            let mut m = previous.unwrap_or_default();
            m.failed = version.into();
            let _ = store::save(&memory_file(), &m);
        }
    }
    let _ = start();
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_platform::util::sha256;

    struct Fixture(PathBuf);
    impl Fixture {
        fn create() -> Self {
            let dir = std::env::temp_dir().join(format!("Opal-update-{:?}", windows::core::GUID::new().unwrap()));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn release_for(bytes: &[u8]) -> Release {
        Release { version: release::Version(9, 9, 9), notes: vec![], url: String::new(), api: String::new(), size: bytes.len() as u64, sum: sha256(bytes), page: String::new() }
    }

    #[test]
    fn handover_accepts_only_the_expected_backup_and_restart_arguments() {
        let exe = Path::new(r"C:\Portable.app\My.Opal.exe");
        let backup = old(exe);
        let pid = std::process::id() + 1;
        let next = format!("{}.0.0", release::Version::own().0 + 1);
        for args in [vec![], vec!["--try".to_string()]] {
            assert_eq!(handover_target(&backup, pid, &next, &args).as_deref(), Some(exe));
        }
        for path in [exe.to_owned(), new(exe), exe.with_extension("other.exe")] {
            assert!(handover_target(&path, pid, &next, &[]).is_none());
        }
        for bad in ["", "0.0.0", "v9.9.9", "9.9.9 ", env!("CARGO_PKG_VERSION")] {
            assert!(handover_target(&backup, pid, bad, &[]).is_none());
        }
        assert!(handover_target(&backup, 0, &next, &[]).is_none());
        assert!(handover_target(&backup, std::process::id(), &next, &[]).is_none());
        assert!(handover_target(&backup, pid, &next, &["--install".into()]).is_none());
        assert!(handover_target(&backup, pid, &next, &["--try".into(), "--try".into()]).is_none());
    }

    #[test]
    fn interrupted_short_and_corrupt_downloads_allow_a_fresh_retry() {
        let dir = Fixture::create();
        let exe = dir.0.join("Opal.exe");
        std::fs::write(&exe, b"original").unwrap();
        let release = release_for(b"verified");
        let failed = prepare(&exe, &release, |f| {
            f.write_all(b"first").unwrap();
            Err("interrupted".to_owned())
        });
        assert_eq!(failed.unwrap_err(), "interrupted");
        assert!(!new(&exe).exists());
        for bytes in [b"short".as_slice(), b"modified", b"verified+"] {
            assert_eq!(prepare(&exe, &release, |f| f.write_all(bytes).map_err(change_error)).unwrap_err(), mismatch());
            assert!(!new(&exe).exists());
        }
        for size in [0, LARGEST + 1] {
            let invalid = Release { size, ..release.clone() };
            assert_eq!(prepare(&exe, &invalid, |_| panic!("unexpected download")).unwrap_err(), mismatch());
        }
        assert_eq!(std::fs::read(&exe).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    fn staging_never_truncates_an_existing_hard_link() {
        let dir = Fixture::create();
        let exe = dir.0.join("Opal.exe");
        std::fs::write(&exe, b"original").unwrap();
        std::fs::hard_link(&exe, new(&exe)).unwrap();
        let r = release_for(b"download");
        assert!(prepare(&exe, &r, |_| panic!("unexpected write")).is_err());
        for path in [&exe, &new(&exe)] {
            assert_eq!(std::fs::read(path).unwrap(), b"original");
        }
    }

    #[test]
    fn failed_handover_restores_the_original_and_can_retry_without_starting_a_panel() {
        let dir = Fixture::create();
        let exe = dir.0.join("Opal.exe");
        let r = release_for(b"verified");
        std::fs::write(&exe, b"original").unwrap();
        std::fs::write(new(&exe), b"verified").unwrap();
        std::fs::write(old(&exe), b"occupied").unwrap();
        assert!(swap(&exe, &r, |_| panic!("backup already exists")).is_err());
        assert_eq!(std::fs::read(old(&exe)).unwrap(), b"occupied");
        std::fs::remove_file(old(&exe)).unwrap();
        let failed = swap(&exe, &r, |backup| {
            assert_eq!(std::fs::read(backup).unwrap(), b"original");
            assert_eq!(std::fs::read(&exe).unwrap(), b"verified");
            assert!(std::fs::write(backup, b"changed").is_err());
            assert!(std::fs::write(&exe, b"changed").is_err());
            Err("handover failed".to_owned())
        });
        assert_eq!(failed.unwrap_err(), "handover failed");
        assert_eq!(std::fs::read(&exe).unwrap(), b"original");
        assert_eq!(std::fs::read(new(&exe)).unwrap(), b"verified");
        assert!(!old(&exe).exists());
        swap(&exe, &r, |_| Ok(())).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"verified");
        assert_eq!(std::fs::read(old(&exe)).unwrap(), b"original");
        assert!(!new(&exe).exists());
    }

    #[test]
    fn verifies_large_files_in_chunks_and_pins_the_renamed_file() {
        let dir = Fixture::create();
        let exe = dir.0.join("portable.exe");
        let staged = new(&exe);
        let bytes: Vec<_> = (0..200_003).map(|i| (i % 251) as u8).collect();
        let r = release_for(&bytes);
        std::fs::write(&staged, &bytes).unwrap();
        let probe = verified::check(&staged, &r, false).unwrap();
        assert!(std::fs::write(&staged, b"changed").is_err());
        assert!(std::fs::rename(&staged, &exe).is_err());
        drop(probe);
        let checked = verified::check(&staged, &r, true).unwrap();
        std::fs::rename(&staged, &exe).unwrap();
        let installed = verified::after_move(&exe, &checked).unwrap();
        assert!(std::fs::write(&exe, b"changed").is_err());
        assert!(std::fs::rename(&exe, &staged).is_err());
        drop(installed);
        std::fs::rename(&exe, &staged).unwrap();
        std::fs::write(&exe, &bytes).unwrap();
        assert!(verified::after_move(&exe, &checked).is_none());
    }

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
        let dir = Fixture::create();
        let old = dir.0.join("Opal.old.exe");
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
        let dir = Fixture::create();
        let exe = dir.0.join("smooth.exe");
        std::fs::write(&exe, "the old one").unwrap();
        let bad = b"not a program";
        let r = release_for(bad);
        assert!(prepare(&exe, &r, |f| f.write_all(bad).map_err(change_error)).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "the old one");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
        std::fs::write(new(&exe), b"tamper").unwrap();
        let r = Release { size: 6, sum: sha256(b"secure"), ..r };
        assert!(replace(&exe, &r, true).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "the old one");
    }
}
