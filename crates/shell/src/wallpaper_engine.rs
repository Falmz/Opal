//! Colours for taskbar icons from local Wallpaper Engine projects.
//! The program does not need to start Wallpaper Engine or capture the screen.
use serde_json::Value;
use smooth_core::color::{accent, Color};
use smooth_platform::{image, util::Monitor, wallpaper};
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::SystemTime;

pub type Accents = HashMap<isize, Option<Color>>;

#[derive(Clone, PartialEq, Eq)]
struct FileKey {
    path: PathBuf,
    modified: SystemTime,
    size: u64,
}

impl FileKey {
    fn read(path: &Path) -> Option<Self> {
        let m = path.metadata().ok()?;
        if !m.is_file() || m.len() == 0 {
            return None;
        }
        Some(Self { path: path.into(), modified: m.modified().ok()?, size: m.len() })
    }

    fn json(&self) -> Option<Value> {
        const LIMIT: u64 = 16 << 20;
        if self.size > LIMIT {
            return None;
        }
        let mut bytes = vec![];
        File::open(&self.path).ok()?.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 != self.size {
            return None;
        }
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).ok()
    }
}

fn local(path: &Path) -> bool {
    let mut parts = path.components();
    path.is_absolute() && matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))) && parts.all(|part| !part.as_os_str().to_string_lossy().contains(':'))
}

fn picture(p: &Path) -> bool {
    matches!(p.extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "jpe" | "jfif")
}

fn preview_path(root: &Path, name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    if !picture(path) || name.contains(':') || !path.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) {
        return None;
    }
    Some(root.join(path))
}

fn profile<'a>(cfg: &'a Value, username: &str) -> Option<&'a Value> {
    let users = cfg.as_object()?;
    let general = |v: &'a Value| v.get("general").filter(|g| g.get("wallpaperconfig").is_some());
    if let Some((_, user)) = users.iter().find(|(name, _)| name.eq_ignore_ascii_case(username)) {
        return general(user);
    }
    // Older files may have a single profile under a different Windows account name.
    let mut candidates = users.values().filter_map(general);
    let only = candidates.next()?;
    candidates.next().is_none().then_some(only)
}

fn same_device(a: &str, b: &str) -> bool {
    a.replace('\\', "/").eq_ignore_ascii_case(&b.replace('\\', "/"))
}

/// Monitor numbers are assigned by Wallpaper Engine. Windows can enumerate displays
/// in another order, and the engine keeps old entries after unplugging a display.
fn selected(general: &Value, monitor: &Monitor, devices: &[String], desktop_origin: (i32, i32)) -> Option<PathBuf> {
    let config = &general["wallpaperconfig"];
    let projects = config["selectedwallpapers"].as_object()?;
    let get = |key: &str| projects.get(key)?.get("file")?.as_str().filter(|s| !s.is_empty()).map(PathBuf::from);
    let x = i64::from(monitor.x);
    let y = i64::from(monitor.y);
    let mut best = None;
    if let Some(map) = general["user"]["monitormap"].as_object() {
        for (device, entry) in map {
            let priority = if devices.iter().any(|id| same_device(id, device)) {
                3
            } else if entry["absx"].as_i64() == Some(x) && entry["absy"].as_i64() == Some(y) {
                2
            } else if entry["relx"].as_i64() == Some(x - i64::from(desktop_origin.0)) && entry["rely"].as_i64() == Some(y - i64::from(desktop_origin.1)) {
                1
            } else {
                continue;
            };
            if let Some(n) = entry["location"].as_u64() {
                best = best.max(Some((priority, entry["timestamp"].as_i64().unwrap_or_default(), n)));
            }
        }
    }
    let path = if let Some(path) = get("Span").or_else(|| get("All")) {
        path
    } else if config["layout"].as_u64() == Some(1) && projects.len() == 1 {
        get("Monitor0")?
    } else if let Some((_, _, n)) = best {
        get(&format!("Monitor{n}"))?
    } else if monitor.primary && projects.len() == 1 {
        get(projects.keys().next()?)?
    } else {
        return None;
    };
    local(&path).then_some(path)
}

#[derive(Default)]
struct Project {
    manifest: Option<FileKey>,
    preferred: Option<PathBuf>,
    cached: Option<(FileKey, Option<Color>)>,
}

impl Project {
    fn preview(&mut self, file: &Path) -> Option<FileKey> {
        if picture(file) {
            return FileKey::read(file);
        }
        let root = file.parent()?;
        let key = FileKey::read(&root.join("project.json"));
        if self.manifest != key {
            self.preferred = key.as_ref().and_then(FileKey::json).and_then(|meta| preview_path(root, meta["preview"].as_str()?));
            self.manifest = key;
        }
        self.preferred
            .as_deref()
            .and_then(FileKey::read)
            .or_else(|| ["preview.jpg", "preview.png", "preview.gif", "preview.jpeg", "preview.webp"].into_iter().find_map(|name| FileKey::read(&root.join(name))))
    }

    /// A valid greyscale preview is different from a missing or unreadable one.
    fn colour(&mut self, file: &Path) -> Option<Option<Color>> {
        let key = self.preview(file)?;
        if let Some((old, colour)) = &self.cached {
            if old == &key {
                return Some(*colour);
            }
        }
        let pixels = image::load(key.path.to_str()?, 320).ok()?;
        let colour = accent(&pixels.rgba());
        self.cached = Some((key, colour));
        Some(colour)
    }
}

/// Owned by the worker during a poll. Only the active projects and their colours
/// survive between polls, never the full config, preview pixels or screen contents.
#[derive(Default)]
pub struct Sampler {
    source: Option<(FileKey, u64)>,
    files: HashMap<isize, PathBuf>,
    projects: HashMap<PathBuf, Project>,
}

impl Sampler {
    pub fn sample(&mut self, revision: u64, monitors: &[Monitor]) -> Accents {
        let key = wallpaper::engine_config().as_deref().filter(|p| local(p)).and_then(FileKey::read);
        self.read(key, revision, monitors)
    }

    fn read(&mut self, key: Option<FileKey>, revision: u64, monitors: &[Monitor]) -> Accents {
        let Some(key) = key else {
            *self = Self::default();
            return Accents::new();
        };
        let source = (key, revision);
        if self.source.as_ref() != Some(&source) {
            let Some(cfg) = source.0.json() else { return Accents::new() };
            let username = std::env::var("USERNAME").unwrap_or_default();
            let origin = (monitors.iter().map(|m| m.x).min().unwrap_or(0), monitors.iter().map(|m| m.y).min().unwrap_or(0));
            self.files.clear();
            if let Some(general) = profile(&cfg, &username) {
                for m in monitors {
                    if let Some(file) = selected(general, m, &wallpaper::device_ids(&m.name), origin) {
                        self.files.insert(m.id, file);
                    }
                }
            }
            self.projects.retain(|p, _| self.files.values().any(|current| p == current));
            self.source = Some(source);
        }
        self.files
            .iter()
            .filter_map(|(&id, file)| {
                let colour = self.projects.entry(file.clone()).or_default().colour(file)?;
                Some((id, colour))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn screen(id: isize, x: i32) -> Monitor {
        Monitor { id, x, y: 0, w: 1920, h: 1080, scale: 1.0, name: String::new(), primary: id == 1 }
    }

    #[test]
    fn device_ids_win_over_stale_positions_and_other_users() {
        let config = json!({
            "other": {"general":{"wallpaperconfig":{}}},
            "Robin": {"general":{
                "user":{"monitormap":{
                    "//?/DISPLAY#Old":{"absx":0,"absy":0,"location":0,"timestamp":9},
                    "//?/DISPLAY#Main":{"absx":1920,"absy":0,"location":3,"timestamp":2},
                    "//?/DISPLAY#Left":{"absx":-1920,"absy":0,"location":2,"timestamp":3}
                }},
                "wallpaperconfig":{"layout":0,"selectedwallpapers":{
                    "Monitor0":{"file":"D:/old/wall.mp4"},
                    "Monitor2":{"file":"D:/left/scene.pkg"},
                    "Monitor3":{"file":"D:/right/video.mp4"}
                }}
            }}
        });
        assert!(profile(&config, "unknown").is_none());
        let g = profile(&config, "robin").unwrap();
        let origin = (-1920, 0);
        let devices = [r"\\?\display#main".into()];
        assert_eq!(selected(g, &screen(1, 0), &devices, origin), Some("D:/right/video.mp4".into()));
        assert_eq!(selected(g, &screen(2, -1920), &[], origin), Some("D:/left/scene.pkg".into()));
        assert_eq!(selected(g, &screen(3, 3840), &[], origin), None);
    }

    #[test]
    fn only_use_local_images_in_the_project() {
        let root = Path::new("C:/scene");
        for bad in ["../other.png", "C:/file.png", r"\\server\file.jpg", "https://example.org/a.png", "a.txt:art.png", "x.exe"] {
            assert_eq!(preview_path(root, bad), None);
        }
        assert_eq!(preview_path(root, "images/проект.GIF"), Some(root.join("images/проект.GIF")));
        for bad in ["C:local.jpg", r"\\host\file.jpg", "https://example.org/video.mp4", "../other.pkg"] {
            assert!(!local(Path::new(bad)));
        }
    }

    #[test]
    fn switching_project_reloading_preview_and_stopping_engine() {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
        let owned = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
        let dir = std::env::temp_dir().join(format!("smooth-engine-{}-{}", std::process::id(), smooth_platform::util::now()));
        fs::create_dir(&dir).unwrap();
        let png = |name: &str, bgra: [u8; 4], w: u32| {
            let pixels = image::Pixels { w, h: 8, bgra: bgra.repeat((w * 8) as usize) };
            image::save_png(&dir.join(name), &pixels).unwrap();
        };
        let config = dir.join("config.json");
        let select = |name: &str| {
            let cfg = json!({"user":{"general":{"wallpaperconfig":{"selectedwallpapers":{"Monitor0":{"file":dir.join(name)}}}}}});
            fs::write(&config, cfg.to_string()).unwrap();
            FileKey::read(&config)
        };
        let mut sampler = Sampler::default();
        let screens = &[screen(1, 0)];
        let file = dir.join("project.json");
        fs::write(&file, r#"{"preview":"colour.png"}"#).unwrap();
        png("colour.png", [10, 20, 240, 255], 8);
        let key = select("scene.pkg");
        let first = sampler.read(key.clone(), 1, screens);
        assert!(first[&1].is_some_and(|c| c.r > c.b));
        assert_eq!(first, sampler.read(key.clone(), 1, screens));
        fs::remove_file(dir.join("colour.png")).unwrap();
        assert!(sampler.read(key.clone(), 1, screens).is_empty());
        png("colour.png", [240, 20, 10, 255], 19);
        assert!(sampler.read(key, 1, screens)[&1].is_some_and(|c| c.b > c.r));
        png("grey.png", [80, 80, 80, 255], 8);
        assert_eq!(sampler.read(select("grey.png"), 1, screens)[&1], None);
        assert_eq!(sampler.projects.len(), 1);
        fs::write(&config, b"{").unwrap();
        assert!(sampler.read(FileKey::read(&config), 1, screens).is_empty());
        assert!(!sampler.read(select("movie.mp4"), 2, screens).is_empty());
        assert!(sampler.read(None, 2, screens).is_empty());
        assert!(sampler.projects.is_empty() && sampler.files.is_empty());
        fs::remove_dir_all(dir).unwrap();
        if owned {
            unsafe { CoUninitialize() };
        }
    }
}
