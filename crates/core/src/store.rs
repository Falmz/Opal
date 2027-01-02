//! Things the user keeps: to-dos, own events, screen time. Plain JSON files, written atomically.
use crate::date::Date;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

// Settings and JSON contain text, never the pictures themselves. Limit
// both the initial allocation and a file growing while we read it.
const MAX_PROFILE: u64 = 64 * 1024 * 1024;

pub(crate) fn check_size(size: u64) -> io::Result<()> {
    if size > MAX_PROFILE {
        return Err(io::Error::new(ErrorKind::FileTooLarge, "Opal profile file exceeds 64 MiB"));
    }
    Ok(())
}

fn read_once(path: &Path) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(ErrorKind::InvalidInput, "expected a regular file"));
    }
    check_size(meta.len())?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(meta.len() as usize + 1).map_err(io::Error::other)?;
    file.take(MAX_PROFILE + 1).read_to_end(&mut bytes)?;
    check_size(bytes.len() as u64)?;
    Ok(bytes)
}

fn contents(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut delays = [50, 150, 400, 900].into_iter();
    loop {
        match read_once(path) {
            Ok(bytes) => return Ok(Some(bytes)),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                // In particular, a sharing violation does not mean corruption.
                let busy = matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted | ErrorKind::PermissionDenied) || cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33));
                let Some(ms) = delays.next().filter(|_| busy) else { return Err(e) };
                std::thread::sleep(Duration::from_millis(ms));
            }
        }
    }
}

fn decode(bytes: &[u8]) -> (Cow<'_, str>, bool) {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let unit = if bytes[0] == 0xff { u16::from_le_bytes } else { u16::from_be_bytes };
        let (words, tail) = bytes[2..].as_chunks::<2>();
        let mut damaged = !tail.is_empty();
        let text = char::decode_utf16(words.iter().copied().map(unit))
            .map(|c| {
                c.unwrap_or_else(|_| {
                    damaged = true;
                    char::REPLACEMENT_CHARACTER
                })
            })
            .collect();
        (Cow::Owned(text), damaged)
    } else {
        let text = String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes));
        let damaged = matches!(text, Cow::Owned(_));
        (text, damaged)
    }
}

/// Back up the bytes we actually parsed, never a later version of the
/// source. Existing backup files, links and directories are left alone.
fn preserve(path: &Path, extension: &str, bytes: &[u8]) -> io::Result<()> {
    for index in 0..128 {
        let backup = if index == 0 { path.with_extension(extension) } else { path.with_extension(format!("{index}.{extension}")) };
        match Pending::create(backup.clone()) {
            Ok(mut pending) => {
                pending.file().write_all(bytes)?;
                pending.file().sync_all()?;
                pending.keep();
                return Ok(());
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                if backup != path && fs::symlink_metadata(&backup).is_ok_and(|m| m.is_file() && m.len() == bytes.len() as u64) && read_once(&backup).is_ok_and(|old| old == bytes) {
                    return Ok(());
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(ErrorKind::AlreadyExists, "no unused recovery name"))
}

pub(crate) fn parse_file<T>(path: &Path, extension: &str, parse: impl FnOnce(&str) -> Option<T>) -> io::Result<Option<T>> {
    let Some(bytes) = contents(path)? else { return Ok(None) };
    let (text, damaged) = decode(&bytes);
    let parsed = if damaged { None } else { parse(&text) };
    if parsed.is_none() {
        preserve(path, extension, &bytes)?;
    }
    Ok(parsed)
}

pub fn read(path: &Path) -> Option<String> {
    let bytes = contents(path).ok()??;
    let (text, damaged) = decode(&bytes);
    if damaged {
        preserve(path, "bad", &bytes).ok()?;
    }
    Some(text.into_owned())
}

// Import the legacy profile without modifying it or its siblings.
pub(crate) fn import<T>(path: &Path, parse: impl FnOnce(&str) -> T) -> io::Result<Option<T>> {
    let Some(bytes) = contents(path)? else { return Ok(None) };
    let (text, damaged) = decode(&bytes);
    if damaged {
        return Err(io::Error::new(ErrorKind::InvalidData, "invalid profile encoding"));
    }
    Ok(Some(parse(&text)))
}

pub fn try_load<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    parse_file(path, "bad", |text| serde_json::from_str(text).ok())
}

pub fn load<T: DeserializeOwned + Default>(path: &Path) -> T {
    try_load(path).ok().flatten().unwrap_or_default()
}

/// Track files for which startup could not obtain a safe snapshot. Keep
/// their contents before the first write, even if a lock has since cleared.
#[derive(Default)]
pub struct Profile {
    unread: BTreeSet<PathBuf>,
}

impl Profile {
    pub fn config(&mut self, dir: &Path) -> crate::config::Config {
        use crate::config::Config;
        Config::try_for_shell(dir).unwrap_or_else(|_| {
            self.unread.insert(dir.join(Config::FILE));
            Config::recovery()
        })
    }

    pub fn load<T: DeserializeOwned + Default>(&mut self, path: &Path) -> T {
        try_load(path)
            .unwrap_or_else(|_| {
                self.unread.insert(path.to_owned());
                None
            })
            .unwrap_or_default()
    }

    pub fn save<T: Serialize>(&mut self, path: &Path, value: &T) -> io::Result<()> {
        self.save_with(path, || save(path, value))
    }

    pub fn save_config(&mut self, path: &Path, value: &crate::config::Config) -> io::Result<()> {
        self.save_with(path, || value.save(path))
    }

    fn save_with(&mut self, path: &Path, write: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        if self.unread.contains(path) {
            match read_once(path) {
                Ok(bytes) => preserve(path, "unread", &bytes)?,
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        write()?;
        self.unread.remove(path);
        Ok(())
    }
}

// Apply the limit to buffered chunks, before they reach the disk.
struct ProfileWriter<W> {
    inner: W,
    written: u64,
}

impl<W: Write> Write for ProfileWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        check_size(self.written.saturating_add(buf.len() as u64))?;
        let n = self.inner.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    replace(path, |file| {
        let mut out = BufWriter::with_capacity(32 * 1024, ProfileWriter { inner: file, written: 0 });
        serde_json::to_writer_pretty(&mut out, value)?;
        out.flush()
    })
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace(path, |file| file.write_all(bytes))
}

// Create a different sibling for every attempt, including concurrent writes
// to the same file. Never truncate a pre-existing temporary file.
fn replace(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    for _ in 0..128 {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!(".opal-{}-{id}.tmp", std::process::id()));
        if tmp == path {
            continue;
        }
        let mut pending = match Pending::create(tmp) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            result => result?,
        };
        write(pending.file())?;
        pending.file().sync_all()?;
        pending.close();
        fs::rename(&pending.path, path)?;
        pending.keep();
        return Ok(());
    }
    Err(io::Error::new(ErrorKind::AlreadyExists, "no unused temporary name"))
}

struct Pending {
    path: PathBuf,
    file: Option<File>,
    remove: bool,
}

impl Pending {
    fn create(path: PathBuf) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&path)?;
        Ok(Self { path, file: Some(file), remove: true })
    }

    fn file(&mut self) -> &mut File {
        self.file.as_mut().unwrap()
    }

    fn close(&mut self) {
        self.file = None;
    }

    fn keep(mut self) {
        self.remove = false;
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.remove {
            self.close();
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// A timer that outlives a restart of the program.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeptTimer {
    pub total: i64,
    /// Milliseconds that were left when it was written down.
    pub left: i64,
    /// That moment, in seconds since 1970.
    pub at: i64,
    pub paused: bool,
    pub focus: bool,
}
impl KeptTimer {
    /// Milliseconds left now, if it still runs.
    pub fn now(&self, utc: i64) -> Option<i64> {
        if !(1..=86_400).contains(&self.total) || !(1..=self.total * 1000).contains(&self.left) {
            return None;
        }
        let gone = if self.paused { 0 } else { utc.saturating_sub(self.at).max(0).saturating_mul(1000) };
        (self.left > gone).then_some(self.left - gone)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Todo {
    pub text: String,
    pub done: bool,
    pub day: Date,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OwnEvent {
    pub title: String,
    pub start: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ScreenTime {
    /// Day → app → seconds.
    pub days: BTreeMap<String, BTreeMap<String, i64>>,
}

impl ScreenTime {
    pub fn add(&mut self, day: Date, app: &str, secs: i64) {
        if secs <= 0 {
            return;
        }
        let apps = self.days.entry(day.key()).or_default();
        if let Some(total) = apps.get_mut(app) {
            *total = (*total).max(0).saturating_add(secs);
        } else {
            apps.insert(app.to_owned(), secs);
        }
        let oldest = day.add(-60).key();
        self.days.retain(|k, _| *k >= oldest);
    }
    pub fn total(&self, day: Date) -> i64 {
        self.days.get(&day.key()).map_or(0, |d| d.values().fold(0i64, |sum, &secs| sum.saturating_add(secs.max(0))))
    }
    pub fn top(&self, day: Date, n: usize) -> Vec<(String, i64)> {
        let mut v: Vec<_> = self.days.get(&day.key()).into_iter().flatten().filter(|(_, s)| **s > 0).collect();
        let by_time = |a: &(&String, &i64), b: &(&String, &i64)| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0));
        if n < v.len() {
            v.select_nth_unstable_by(n, by_time);
        }
        v.truncate(n);
        v.sort_unstable_by(by_time);
        v.into_iter().map(|(app, &secs)| (app.clone(), secs)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("Opal-store-{}-{name}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn concurrent_writers_publish_whole_files_without_touching_siblings() {
        let dir = Fixture::new("writers");
        let p = dir.0.join("todos.json");
        let other = p.with_extension("tmp");
        fs::write(&other, "untouched").unwrap();
        let data = [1, 2, 3, 4].map(|v| vec![v; 100_000]);
        let barrier = std::sync::Barrier::new(data.len());
        std::thread::scope(|scope| {
            for bytes in &data {
                scope.spawn(|| {
                    barrier.wait();
                    write_atomic(&p, bytes).unwrap();
                });
            }
        });
        assert!(data.contains(&fs::read(p).unwrap()));
        assert_eq!(fs::read(other).unwrap(), b"untouched");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    }

    #[test]
    fn failed_writes_keep_the_old_file_and_clean_up() {
        let dir = Fixture::new("failed");
        let p = dir.0.join("todos.json");
        fs::write(&p, b"old").unwrap();
        assert!(replace(&p, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("write failed"))
        })
        .is_err());
        assert!(save(&p, &BTreeMap::from([((1, 2), true)])).is_err());
        assert_eq!(fs::read(&p).unwrap(), b"old");
        fs::create_dir(dir.0.join("blocked")).unwrap();
        assert!(write_atomic(&dir.0.join("blocked"), b"new").is_err());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    }

    #[test]
    fn output_limit_stops_before_writing_an_oversized_chunk() {
        let mut writer = ProfileWriter { inner: Vec::new(), written: MAX_PROFILE - 2 };
        writer.write_all(b"ok").unwrap();
        assert_eq!(writer.write_all(b"overflow").unwrap_err().kind(), ErrorKind::FileTooLarge);
        assert_eq!(writer.inner, b"ok");
    }

    #[test]
    fn oversized_profiles_are_neither_read_nor_replaced() {
        let dir = Fixture::new("oversized");
        let p = dir.0.join("stash.json");
        File::create(&p).unwrap().set_len(MAX_PROFILE + 1).unwrap();
        let mut profile = Profile::default();
        assert!(profile.load::<Vec<String>>(&p).is_empty());
        assert_eq!(profile.save(&p, &vec!["new"]).unwrap_err().kind(), ErrorKind::FileTooLarge);
        assert_eq!(fs::metadata(&p).unwrap().len(), MAX_PROFILE + 1);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn locked_at_startup_preserves_original_before_first_successful_save() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = Fixture::new("locked");
        let p = dir.0.join("todos.json");
        fs::write(&p, b"[1]").unwrap();
        let lock = OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
        let mut profile = Profile::default();
        assert!(profile.load::<Vec<u32>>(&p).is_empty());
        assert!(profile.save(&p, &[2]).is_err());
        drop(lock);
        assert_eq!(fs::read(&p).unwrap(), b"[1]");
        profile.save(&p, &[2]).unwrap();
        profile.save(&p, &[3]).unwrap();
        assert_eq!(load::<Vec<u32>>(&p), [3]);
        assert_eq!(fs::read(p.with_extension("unread")).unwrap(), b"[1]");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    }

    #[test]
    fn recovery_keeps_exact_bytes_and_never_overwrites_older_backups() {
        let dir = Fixture::new("recovery");
        let p = dir.0.join("events.json");
        fs::write(p.with_extension("bad"), "previous").unwrap();
        let bytes = b"\xff\xfe[\0]\0a";
        fs::write(&p, bytes).unwrap();
        for _ in 0..2 {
            assert_eq!(try_load::<Vec<i32>>(&p).unwrap(), None);
        }
        assert_eq!(fs::read(&p).unwrap(), bytes);
        assert_eq!(fs::read(p.with_extension("bad")).unwrap(), b"previous");
        assert_eq!(fs::read(p.with_extension("1.bad")).unwrap(), bytes);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 3);
        fs::write(&p, b"\xfe\xff\0[\0\"\xd8\x3d\xde\x00\0\"\0]").unwrap();
        assert_eq!(load::<Vec<String>>(&p), ["😀"]);
        fs::write(&p, b"[\"\xff\"]").unwrap();
        assert_eq!(try_load::<Vec<String>>(&p).unwrap(), None);
        assert_eq!(fs::read(p.with_extension("2.bad")).unwrap(), b"[\"\xff\"]");
    }

    #[test]
    fn broken_settings_do_not_enable_history_or_installation() {
        use crate::config::Config;
        let dir = Fixture::new("settings");
        let check = || {
            let cfg = Config::for_shell(&dir.0);
            assert!(!cfg.feeds.clipboard && !cfg.general.auto_install);
        };
        assert_eq!(Config::for_shell(&dir.0), Config::default());
        let legacy = dir.0.join("config.toml");
        fs::write(&legacy, "[invalid").unwrap();
        check();
        assert_eq!(fs::read(&legacy).unwrap(), b"[invalid");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
        let p = dir.0.join(Config::FILE);
        for text in ["[broken", "", "[feeds]\nclipboard = 'no'\n[general]\nupdates = 0"] {
            fs::write(&p, text).unwrap();
            check();
            assert_eq!(fs::read_to_string(&p).unwrap(), text);
        }
        assert_eq!(fs::read(p.with_extension("broken.toml")).unwrap(), b"[broken");
        assert_eq!(fs::read(p.with_extension("1.broken.toml")).unwrap(), b"");
    }

    #[test]
    fn timer_rejects_bad_durations_and_survives_extreme_clocks() {
        let t = KeptTimer { total: 86_400, left: 86_400_000, at: i64::MIN, ..Default::default() };
        assert_eq!(t.now(i64::MAX), None);
        assert_eq!(KeptTimer { at: i64::MAX, ..t }.now(i64::MIN), Some(t.left));
        for (total, left) in [(i64::MAX, 1), (86_401, 1), (1, 1001), (1, i64::MIN)] {
            assert_eq!(KeptTimer { total, left, paused: true, ..t }.now(0), None);
        }
    }

    #[test]
    fn screen_ranking_handles_ties_and_damaged_counts() {
        let mut s = ScreenTime::default();
        let d = Date::new(2026, 12, 24);
        s.days.insert(d.key(), BTreeMap::from([("A".into(), 5), ("B".into(), 5), ("C".into(), i64::MAX), ("D".into(), i64::MIN)]));
        s.add(d, "C", 1);
        assert_eq!(s.total(d), i64::MAX);
        assert!(!crate::date::span(s.total(d)).is_empty());
        assert!(s.top(d, 0).is_empty());
        assert_eq!(s.top(d, 2), [("C".into(), i64::MAX), ("A".into(), 5)]);
        assert_eq!(s.top(d, 10).len(), 3);
        s.add(d, "D", 2);
        assert_eq!(s.top(d, 10)[3], ("D".into(), 2));
    }

    #[test]
    fn a_timer_goes_on() {
        let t = KeptTimer { total: 600, left: 90_000, at: 1000, paused: false, focus: true };
        assert_eq!((t.now(1002), t.now(990), t.now(1090)), (Some(88_000), Some(90_000), None));
        assert_eq!(KeptTimer { paused: true, ..t }.now(5000), Some(90_000));
        assert_eq!(KeptTimer::default().now(0), None);
    }
    #[test]
    fn broken_file_is_kept() {
        let p = std::env::temp_dir().join(format!("smooth-test-{}.json", std::process::id()));
        std::fs::write(&p, "{oops").unwrap();
        let v: Vec<Todo> = load(&p);
        assert!(v.is_empty() && p.with_extension("bad").exists());
        save(&p, &vec![Todo { text: "x".into(), done: true, day: Date::new(2026, 1, 2) }]).unwrap();
        assert_eq!(load::<Vec<Todo>>(&p).len(), 1);
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(p.with_extension("bad"));
    }
    #[test]
    fn reads_what_editors_write() {
        let p = std::env::temp_dir().join(format!("smooth-read-{}.txt", std::process::id()));
        let bad = p.with_extension("bad");
        assert_eq!(read(&p), None);
        for (bytes, text, kept) in [(&b"\xef\xbb\xbf\xc5\xbb"[..], "Ż", false), (b"\xff\xfe\x7b\x01a\0", "Ża", false), (b"a = \xaf", "a = \u{fffd}", true)] {
            std::fs::write(&p, bytes).unwrap();
            assert_eq!((read(&p).as_deref(), bad.exists()), (Some(text), kept));
        }
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(&bad);
    }
    #[test]
    fn screen_time() {
        let mut s = ScreenTime::default();
        let d = Date::new(2026, 12, 24);
        s.add(d.add(-100), "Old", 5);
        s.add(d, "Edge", 60);
        s.add(d, "Notepad", 90);
        s.add(d, "Edge", 60);
        assert_eq!((s.total(d), s.top(d, 1)), (210, vec![("Edge".into(), 120)]));
        assert_eq!(s.days.len(), 1);
    }
}
