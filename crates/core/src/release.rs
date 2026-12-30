//! New versions: what GitHub says about the newest one, and what is remembered from one run to the next.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

/// Where releases come from.
pub const REPO: &str = "Falmz/Opal";
/// The file of a release that is the program.
const FILE: &str = "Opal.exe";
const LEGACY_FILE: &str = "smooth.exe";
/// Maximum accepted executable size, shared by both manifests, download and installation.
pub const LARGEST: u64 = 128 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);
impl Version {
    /// `0.2.0`, also with a `v` in front. A beta has more after that and is not for everybody, so it is none.
    pub fn parse(s: &str) -> Option<Version> {
        let mut n = s.trim().trim_start_matches('v').split('.').map(|p| p.parse::<u32>().ok().filter(|_| p.bytes().all(|b| b.is_ascii_digit())));
        let v = Version(n.next()??, n.next()??, n.next()??);
        n.next().is_none().then_some(v)
    }
    /// The one that is running.
    pub fn own() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or_default()
    }
}
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    Head(String),
    Item(String),
    Text(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    pub notes: Vec<Note>,
    /// Where the program can be fetched, and the same for somebody who has signed in.
    pub url: String,
    pub api: String,
    pub size: u64,
    /// SHA-256 in small hexadecimal letters.
    pub sum: String,
    pub page: String,
}

/// Only the current repository is valid in a GitHub API response.
pub fn read(json: &str) -> Option<Release> {
    read_for(json, REPO)
}

/// The release asset smooth-update.json keeps the URL shape that installed
/// Smooth and Opal versions through 0.7.12 require. Fetch it from REPO only.
pub fn read_manifest(json: &str) -> Option<Release> {
    read_for(json, "Falmz/smooth")
}

fn read_for(json: &str, repo: &str) -> Option<Release> {
    let v: Value = serde_json::from_str(json).ok()?;
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    if v.get("draft")?.as_bool()? || v.get("prerelease")?.as_bool()? {
        return None;
    }
    let tag = v.get("tag_name")?.as_str()?;
    let version = Version::parse(tag)?;
    if tag != format!("v{version}") {
        return None;
    }
    let assets = v.get("assets")?.as_array()?;
    let (name, file) = [FILE, LEGACY_FILE].into_iter().find_map(|name| {
        let file = assets.iter().find(|a| a.get("name").and_then(Value::as_str) == Some(name))?;
        Some((name, file))
    })?;
    let digest = text(file, "digest").to_lowercase();
    let api = file.get("url")?.as_str()?;
    let id = api.strip_prefix(&format!("https://api.github.com/repos/{repo}/releases/assets/"))?;
    if id.is_empty()
        || !id.bytes().all(|b| b.is_ascii_digit())
        || text(file, "browser_download_url") != format!("https://github.com/{repo}/releases/download/{tag}/{name}")
        || text(&v, "html_url") != format!("https://github.com/{repo}/releases/tag/{tag}")
    {
        return None;
    }
    // Never navigate to or download from the historical repository name.
    let r = Release {
        version,
        notes: notes(&text(&v, "body")),
        url: format!("https://github.com/{REPO}/releases/download/{tag}/{name}"),
        api: format!("https://api.github.com/repos/{REPO}/releases/assets/{id}"),
        size: file.get("size")?.as_u64()?,
        sum: digest.strip_prefix("sha256:")?.into(),
        page: format!("https://github.com/{REPO}/releases/tag/{tag}"),
    };
    let whole = r.sum.len() == 64 && r.sum.bytes().all(|b| b.is_ascii_hexdigit()) && (1..=LARGEST).contains(&r.size);
    whole.then_some(r)
}

/// The Markdown of a release as plain lines.
fn notes(md: &str) -> Vec<Note> {
    let mut v: Vec<Note> = vec![];
    // Whether the next line still belongs to the last one.
    let mut on = false;
    for l in md.lines().map(str::trim) {
        if l.is_empty() || l.starts_with("<!--") {
            on = false;
        } else if l.starts_with('#') {
            v.push(Note::Head(plain(l.trim_start_matches('#'))));
            on = false;
        } else if let Some(t) = l.strip_prefix("- ").or(l.strip_prefix("* ")) {
            v.push(Note::Item(plain(t)));
            on = true;
        } else if let (true, Some(Note::Item(t) | Note::Text(t))) = (on, v.last_mut()) {
            *t = format!("{t} {}", plain(l));
        } else {
            v.push(Note::Text(plain(l)));
            on = true;
        }
    }
    v.retain(|n| !matches!(n, Note::Head(t) | Note::Item(t) | Note::Text(t) if t.is_empty()));
    v.truncate(60);
    v
}
/// Without the signs that make words bold, and with links reduced to their words.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find('[') {
        let Some((b, c)) = rest[a..].find("](").and_then(|b| Some((a + b, a + b + rest[a + b..].find(')')?))) else { break };
        out += &rest[..a];
        out += &rest[a + 1..b];
        rest = &rest[c + 1..];
    }
    out += rest;
    out.replace("**", "").replace('`', "").trim().chars().take(400).collect()
}

/// Kept in `update-batteryhub.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    /// The version that ran last.
    pub ran: String,
    /// The newest one the user was told about.
    pub told: String,
    /// One that did not start and was taken back.
    pub failed: String,
    /// Highest version tried automatically or rolled back, even after the notification is dismissed.
    #[serde(default)]
    pub attempted: String,
}
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    Updated,
    Failed(String),
}
impl Memory {
    /// Called once at every start: is there something to say about the version now running?
    pub fn begin(&mut self, own: Version) -> Option<News> {
        let was = Version::parse(&std::mem::replace(&mut self.ran, own.to_string()));
        match std::mem::take(&mut self.failed) {
            f if !f.is_empty() => {
                if Version::parse(&f) > Version::parse(&self.attempted) {
                    self.attempted.clone_from(&f);
                }
                Some(News::Failed(f))
            }
            _ => was.filter(|w| *w < own).map(|_| News::Updated),
        }
    }
    /// Only for unattended installs. A user can still explicitly retry a newer release.
    pub fn can_install(&self, v: Version) -> bool {
        v > Version::own() && Version::parse(&self.attempted).is_none_or(|last| v > last)
    }
    /// Whether this version is still news. It is only once.
    pub fn tell(&mut self, v: Version) -> bool {
        let new = Version::parse(&self.told).is_none_or(|t| t < v);
        if new {
            self.told = v.to_string();
        }
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Value {
        serde_json::json!({
            "tag_name": "v0.3.0", "draft": false, "prerelease": false, "html_url": "https://github.com/Falmz/Opal/releases/tag/v0.3.0",
            "body": "## New\r\n\r\n- **Updates** from the [program](https://x.y/z) itself,\r\n  with `notes`\r\n* Second\r\n\r\nThanks!\r\n",
            "assets": [{
                "name": "smooth.exe", "size": 3000000, "digest": "sha256:BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD",
                "url": "https://api.github.com/repos/Falmz/Opal/releases/assets/1",
                "browser_download_url": "https://github.com/Falmz/Opal/releases/download/v0.3.0/smooth.exe",
            }],
        })
    }

    fn answer(change: impl Fn(&mut Value)) -> Option<Release> {
        let mut v = example();
        change(&mut v);
        read(&v.to_string())
    }

    #[test]
    fn size_limit_covers_both_the_api_and_legacy_manifest() {
        for size in [0_u64, 64 << 20, (64 << 20) + 1, 128 << 20, (128 << 20) + 1] {
            let mut v = example();
            v["assets"][0]["size"] = size.into();
            let api = v.to_string().replace("smooth.exe", "Opal.exe");
            let manifest = api.replace("Falmz/Opal", "Falmz/smooth");
            let expected = (1..=(128 << 20)).contains(&size);
            assert_eq!(read(&api).is_some(), expected);
            assert_eq!(read_manifest(&manifest).is_some(), expected);
            assert!(read(&api.replace("sha256:", "missing:")).is_none());
        }
    }
    #[test]
    fn old_manifest_is_checked_then_mapped_to_the_current_repository() {
        let api = example().to_string();
        for api in [api.clone(), api.replace("smooth.exe", "Opal.exe")] {
            let legacy = api.replace("Falmz/Opal", "Falmz/smooth");
            let release = read(&api).unwrap();
            assert_eq!(read_manifest(&legacy), Some(release));
            assert_eq!(read(&legacy), None);
            for broken in [
                legacy.replace("Falmz/smooth/releases/tag", "Falmz/Opal/releases/tag"),
                legacy.replace("Falmz/smooth/releases/download", "Falmz/Opal/releases/download"),
                legacy.replace("Falmz/smooth/releases/assets", "Falmz/Opal/releases/assets"),
                legacy.replace("Falmz/smooth", "other/smooth"),
                legacy.replace("assets/1", "assets/1?x"),
                legacy.replace("download/v0.3.0", "download/v0.3.1"),
                legacy.replace("sha256:", "missing:"),
            ] {
                assert_eq!(read_manifest(&broken), None);
            }
        }
    }

    #[test]
    fn versions() {
        let v = |s| Version::parse(s);
        assert_eq!(v("v0.2.10"), Some(Version(0, 2, 10)));
        assert!(v("0.2.10") > v("0.2.9") && v("1.0.0") > v("0.99.99"));
        for bad in ["", "v", "1.2", "1.2.3.4", "0.3.0-beta", "1.+2.3", "1.2.99999999999"] {
            assert_eq!(v(bad), None, "{bad}");
        }
        assert_eq!(Version::own().to_string(), env!("CARGO_PKG_VERSION"));
    }
    #[test]
    fn a_release() {
        let r = answer(|_| {}).unwrap();
        assert_eq!((r.version, r.size), (Version(0, 3, 0), 3_000_000));
        assert!(r.sum.starts_with("ba7816bf"));
        assert_eq!(r.notes, [Note::Head("New".into()), Note::Item("Updates from the program itself, with notes".into()), Note::Item("Second".into()), Note::Text("Thanks!".into())]);
    }
    #[test]
    fn prefers_opal_with_the_matching_download_path() {
        let add_opal = |v: &mut Value| {
            let mut file = v["assets"][0].clone();
            file["name"] = "Opal.exe".into();
            file["browser_download_url"] = "https://github.com/Falmz/Opal/releases/download/v0.3.0/Opal.exe".into();
            v["assets"].as_array_mut().unwrap().push(file);
        };
        assert!(answer(add_opal).unwrap().url.ends_with("/Opal.exe"));
        assert!(answer(|v| {
            add_opal(v);
            v["assets"].as_array_mut().unwrap().remove(0);
        })
        .is_some());
        assert_eq!(answer(|v| v["assets"][0]["name"] = "Opal.exe".into()), None);
        assert_eq!(
            answer(|v| {
                add_opal(v);
                v["assets"][1]["digest"] = Value::Null;
            }),
            None
        );
    }
    /// Whatever cannot be checked, or comes from somewhere else, is not offered.
    #[test]
    fn not_a_release() {
        assert_eq!(answer(|v| v["draft"] = true.into()), None);
        assert_eq!(answer(|v| v["draft"] = Value::Null), None);
        assert_eq!(answer(|v| v["prerelease"] = true.into()), None);
        assert_eq!(answer(|v| v["prerelease"] = "false".into()), None);
        assert_eq!(answer(|v| v["assets"][0]["name"] = "smooth-arm64.exe".into()), None);
        assert_eq!(answer(|v| v["assets"][0]["digest"] = Value::Null), None);
        assert_eq!(answer(|v| v["assets"][0]["digest"] = "sha256:12".into()), None);
        assert_eq!(answer(|v| v["assets"][0]["size"] = (1u64 << 40).into()), None);
        assert_eq!(answer(|v| v["assets"][0]["browser_download_url"] = "https://github.com/fursonek/smooth-shell/releases/download/v0.3.0/smooth.exe".into()), None);
        assert_eq!(answer(|v| v["assets"][0]["browser_download_url"] = "https://github.com/fursonek/smooth/releases/download/v0.3.0/smooth.exe".into()), None);
        assert_eq!(answer(|v| v["assets"][0]["browser_download_url"] = "http://github.com/Falmz/Opal/releases/download/v0.3.0/smooth.exe".into()), None);
        assert_eq!(read(r#"{"message": "Not Found"}"#), None);
    }
    #[test]
    fn asset_and_page_must_match_the_canonical_tag() {
        for tag in ["v0.3.1", "0.3.0", "v00.3.0", "vv0.3.0", "v0.3.0 "] {
            assert_eq!(answer(|v| v["tag_name"] = tag.into()), None);
        }
        assert_eq!(answer(|v| v["html_url"] = "https://github.com/Falmz/Opal/releases/tag/v0.3.1".into()), None);
        for file in ["v0.3.1/smooth.exe", "v0.3.0/other.exe", "v0.3.0/smooth.exe?redirect", "v0.3.0/../smooth.exe"] {
            assert_eq!(answer(|v| v["assets"][0]["browser_download_url"] = format!("https://github.com/Falmz/Opal/releases/download/{file}").into()), None);
        }
        for id in ["", "123/456", "123?", "abc", "+123", "123#"] {
            assert_eq!(answer(|v| v["assets"][0]["url"] = format!("https://api.github.com/repos/Falmz/Opal/releases/assets/{id}").into()), None);
        }
    }
    #[test]
    fn rollback_blocks_automatic_retry_across_restarts() {
        let own = Version::own();
        let next = Version(own.0, own.1, own.2 + 1);
        let later = Version(own.0, own.1, own.2 + 2);
        let mut m: Memory = serde_json::from_str(r#"{"ran":"0.5.0","told":"0.6.0","failed":""}"#).unwrap();
        assert!(!m.can_install(own));
        assert!(m.can_install(next));
        m.failed = next.to_string();
        assert_eq!(m.begin(own), Some(News::Failed(next.to_string())));
        let mut m: Memory = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(m.begin(own), None);
        assert!(!m.can_install(next));
        assert!(m.can_install(later));
        // A manual retry of an older version must not re-enable a higher failed release.
        m.attempted = later.to_string();
        m.failed = next.to_string();
        assert_eq!(m.begin(own), Some(News::Failed(next.to_string())));
        assert!(!m.can_install(next) && !m.can_install(later));
    }
    #[test]
    fn told_once() {
        let mut m = Memory::default();
        assert!(m.tell(Version(0, 3, 0)) && !m.tell(Version(0, 3, 0)) && !m.tell(Version(0, 2, 9)) && m.tell(Version(0, 3, 1)));
    }
    #[test]
    fn after_an_update() {
        let mut m = Memory::default();
        // The very first start is no update.
        assert_eq!(m.begin(Version(0, 2, 0)), None);
        assert_eq!(m.begin(Version(0, 3, 0)), Some(News::Updated));
        assert_eq!(m.begin(Version(0, 3, 0)), None);
        // Back to an old one by hand.
        assert_eq!(m.begin(Version(0, 2, 0)), None);
        m.failed = "0.3.1".into();
        assert_eq!(m.begin(Version(0, 2, 0)), Some(News::Failed("0.3.1".into())));
        assert_eq!(m.begin(Version(0, 2, 0)), None);
    }
}
