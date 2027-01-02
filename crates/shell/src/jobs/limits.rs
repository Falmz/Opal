//! Usage readings from local tools and user-selected sources.
use super::{claude_file, document, regular_file, Found, Latest, Link, Msg, Request, DOCUMENT_LIMIT};
use smooth_core::usage::{self, Plan};
use smooth_platform as os;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

const TAIL: u64 = 512 << 10;
const MAX_SOURCES: usize = 64;
const MAX_PROVIDERS: usize = 256;
const MAX_WINDOWS: usize = 2048;

fn modified(meta: &fs::Metadata) -> Option<i64> {
    Some(meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
}

#[derive(Default)]
pub struct Limits {
    jobs: Latest,
    cache: Arc<Mutex<Cache>>,
}

impl Limits {
    pub fn reset(&mut self, sources: &[String]) {
        self.jobs.cancel();
        self.cache.lock().unwrap().entries.retain(|url, _| sources.iter().take(MAX_SOURCES).any(|s| s == url));
    }

    pub fn refresh(&mut self, link: &Link, cfg: &smooth_core::config::Ai) {
        // Opening the widget repeatedly must not restart a slow download.
        // A settings change explicitly invalidates the current request.
        if self.jobs.current.is_some() && self.jobs.worker.strong_count() != 0 {
            return;
        }
        let (link, cache) = (link.clone(), self.cache.clone());
        let (use_codex, use_t3) = (cfg.codex, cfg.t3);
        let sources: Vec<_> = cfg.sources.iter().take(MAX_SOURCES).map(|s| (s.len() <= 8192).then(|| s.clone())).collect();
        self.jobs.run("limits", move |r| {
            let mut plans = Vec::new();
            if let Ok((text, meta)) = document(&claude_file()) {
                plans.extend(modified(&meta).and_then(|seen| usage::claude(&text, seen)));
            }
            if use_codex && r.current() {
                if let Some(home) = std::env::var_os("USERPROFILE") {
                    plans.extend(codex(&PathBuf::from(home).join(r".codex\sessions"), &r));
                }
            }
            let mut found = Found::default();
            if !r.current() {
                return;
            }
            if let Some(dir) = os::agents::root().map(|root| root.join("caches")).filter(|dir| dir.is_dir()) {
                found.t3 = Some(0);
                if use_t3 {
                    let t3 = providers(&dir, &r);
                    found.t3 = Some(t3.len());
                    plans.extend(t3);
                }
            }
            let mut remaining = MAX_WINDOWS;
            for source in sources {
                if !r.current() {
                    return;
                }
                let mut own = match source {
                    Some(s) if s.starts_with("https://") => remote(&cache, &r, &s),
                    Some(s) => document(Path::new(&s)).map(|(text, meta)| usage::own(&text, &s, modified(&meta).unwrap_or(0))).unwrap_or_default(),
                    None => Vec::new(),
                };
                limit_windows(&mut own, &mut remaining);
                found.own.push(own.len());
                plans.extend(own);
                if remaining == 0 {
                    break;
                }
            }
            if r.current() {
                link.send(Msg::Limits(r, ordered(plans), found));
            }
        });
    }
}

fn limit_windows(plans: &mut Vec<Plan>, remaining: &mut usize) {
    plans.retain_mut(|p| {
        p.windows.truncate(*remaining);
        *remaining -= p.windows.len();
        !p.windows.is_empty()
    });
}

fn ordered(plans: Vec<Plan>) -> Vec<Plan> {
    let mut plans = usage::merge(plans);
    let mut makers = HashMap::new();
    for p in &plans {
        let next = makers.len();
        if !makers.contains_key(&p.maker) {
            makers.insert(p.maker.clone(), next);
        }
    }
    plans.sort_by_cached_key(|p| match p.id.as_str() {
        "claude" => 0,
        "codex" => 1,
        _ => 2 + makers[&p.maker],
    });
    plans
}

// Only parsed allowances are retained. The source document may contain
// unrelated account data. Never hold the cache lock during a request.
#[derive(Default)]
struct Cache {
    entries: HashMap<String, (Instant, Arc<Vec<Plan>>)>,
}

impl Cache {
    fn get(&mut self, url: &str, now: Instant) -> Option<Arc<Vec<Plan>>> {
        self.entries.retain(|_, (at, _)| now.saturating_duration_since(*at) < Duration::from_secs(290));
        self.entries.get(url).map(|(_, p)| p.clone())
    }
}

fn remote(cache: &Mutex<Cache>, request: &Request, url: &str) -> Vec<Plan> {
    let cached = cache.lock().unwrap().get(url, Instant::now());
    if let Some(plans) = cached {
        return (*plans).clone();
    }
    let text = request.fetch(url, DOCUMENT_LIMIT);
    if !request.current() {
        return vec![];
    }
    let mut plans = text.map(|s| usage::own(&s, url, os::util::now())).unwrap_or_default();
    let mut remaining = MAX_WINDOWS;
    limit_windows(&mut plans, &mut remaining);
    let saved = Arc::new(plans.clone());
    let mut cache = cache.lock().unwrap();
    let count: usize = cache.entries.values().flat_map(|(_, plans)| plans.iter()).map(|p| p.windows.len()).sum();
    if request.current() && count <= remaining && cache.entries.len() < MAX_SOURCES {
        cache.entries.insert(url.into(), (Instant::now(), saved));
    }
    plans
}

fn providers(dir: &Path, request: &Request) -> Vec<Plan> {
    let mut paths = BinaryHeap::new();
    for file in fs::read_dir(dir).into_iter().flatten().flatten() {
        if !request.current() {
            return vec![];
        }
        let p = file.path();
        if p.extension().is_some_and(|e| e == "json") {
            paths.push(p);
            if paths.len() > MAX_PROVIDERS {
                paths.pop();
            }
        }
    }
    let mut plans: Vec<_> = paths.into_sorted_vec().iter().take_while(|_| request.current()).filter_map(|p| usage::t3(&document(p).ok()?.0)).collect();
    let newest = plans.iter().map(|p| p.seen).max().unwrap_or(0);
    plans.retain(|p| p.seen > newest.saturating_sub(86400));
    plans
}

fn newest_dirs(root: &Path, digits: usize, n: usize) -> Vec<PathBuf> {
    let mut dirs = BinaryHeap::new();
    for item in fs::read_dir(root).into_iter().flatten().flatten() {
        if item.file_name().to_str().is_some_and(|s| s.len() == digits && s.bytes().all(|c| c.is_ascii_digit())) && item.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) {
            dirs.push(Reverse(item.path()));
            if dirs.len() > n {
                dirs.pop();
            }
        }
    }
    dirs.into_sorted_vec().into_iter().map(|Reverse(path)| path).collect()
}

fn codex(root: &Path, request: &Request) -> Option<Plan> {
    let days = newest_dirs(root, 4, 2).into_iter().flat_map(|y| newest_dirs(&y, 2, 2)).flat_map(|m| newest_dirs(&m, 2, 4));
    let mut latest = BinaryHeap::new();
    for day in days.take(6) {
        for entry in fs::read_dir(day).into_iter().flatten().flatten() {
            if !request.current() {
                return None;
            }
            let path = entry.path();
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("jsonl")) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            if let Ok(at) = meta.modified() {
                latest.push(Reverse((at, path)));
                if latest.len() > 5 {
                    latest.pop();
                }
            }
        }
    }
    latest.into_sorted_vec().into_iter().take_while(|_| request.current()).find_map(|Reverse((_, path))| {
        let (mut file, meta) = regular_file(&path).ok()?;
        let size = meta.len();
        file.seek(SeekFrom::Start(size.saturating_sub(TAIL))).ok()?;
        // Don't chase writes appended after this snapshot.
        let mut bytes = vec![];
        file.take(size.min(TAIL)).read_to_end(&mut bytes).ok()?;
        usage::codex(&String::from_utf8_lossy(&bytes), modified(&meta)?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("Opal-limits-{:?}", windows::core::GUID::new().unwrap()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn plan(id: &str, maker: &str, seen: i64) -> Plan {
        Plan { id: id.into(), maker: maker.into(), seen, ..Default::default() }
    }

    #[test]
    fn provider_order_preserves_newest_reading_and_first_service_order() {
        let v = ordered(vec![plan("x", "Cloud", 2), plan("b", "Budget", 3), plan("codex", "Codex", 0), plan("x", "Cloud", 9), plan("y", "Cloud", 4), plan("claude", "Claude", 1)]);
        assert_eq!(v.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["claude", "codex", "x", "y", "b"]);
        assert_eq!(v[2].seen, 9);
    }

    #[test]
    fn provider_files_must_be_regular_bounded_and_current() {
        let fixture = Fixture::new();
        let dir = &fixture.0;
        for (id, seen) in [("old", 1), ("new", 86401), ("live", 86400)] {
            let json = serde_json::json!({"instanceId":id, "usageLimits":{"checkedAt":seen, "windows":[{"usedPercent":10}]}});
            fs::write(dir.join(format!("{id}.json")), json.to_string()).unwrap();
        }
        let large = dir.join("oversize.json");
        fs::File::create(&large).unwrap().set_len(DOCUMENT_LIMIT as u64 + 1).unwrap();
        assert_eq!(document(&large).unwrap_err().kind(), std::io::ErrorKind::FileTooLarge);
        assert!(document(dir).is_err());
        let owner = Arc::new(());
        let r = Request(Arc::downgrade(&owner));
        assert_eq!(providers(dir, &r).iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["live", "new"]);
        drop(owner);
        assert!(providers(dir, &r).is_empty());
    }

    #[test]
    fn codex_uses_only_recent_jsonl_tails() {
        let fixture = Fixture::new();
        let owner = Arc::new(());
        let r = Request(Arc::downgrade(&owner));
        let root = &fixture.0;
        let dir = root.join(r"2026\12\31");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir(root.join("other")).unwrap();
        let limits = r#"{"rate_limits":{"primary":{"used_percent":55,"resets_at":123}}}"#;
        fs::write(dir.join("skip.txt"), limits).unwrap();
        let path = dir.join("example.jsonl");
        fs::write(&path, format!("{limits}\n{}", "x".repeat(TAIL as usize))).unwrap();
        assert!(codex(root, &r).is_none());
        fs::write(path, format!("{}\n{limits}\npartial", "x".repeat(TAIL as usize))).unwrap();
        assert_eq!(codex(root, &r).unwrap().windows[0].used, 55.0);
        drop(owner);
        assert!(codex(root, &r).is_none());
    }

    #[test]
    fn changing_sources_expires_queued_replies_and_only_keeps_configured_urls() {
        let mut limits = Limits::default();
        let (send, receive) = channel();
        let now = Instant::now();
        for url in ["keep", "remove"] {
            limits.cache.lock().unwrap().entries.insert(url.to_owned(), (now, Arc::default()));
        }
        limits.jobs.run("test-limits", move |r| send.send(r).unwrap());
        let ticket = receive.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(ticket.current());
        limits.reset(&["keep".to_owned()]);
        assert!(!ticket.current());
        let mut cache = limits.cache.lock().unwrap();
        assert!(cache.get("remove", now).is_none());
        assert!(cache.get("keep", now + Duration::from_secs(289)).is_some());
        assert!(cache.get("keep", now + Duration::from_secs(290)).is_none());
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn source_budget_stops_between_windows_without_creating_empty_plans() {
        let mut plans = usage::own(r#"[{"name":"A","windows":[{"used":0},{"used":10}]},{"name":"B","windows":[{"used":5}]}]"#, "test", 0);
        let mut left = 1;
        limit_windows(&mut plans, &mut left);
        assert_eq!((plans.len(), plans[0].windows.len(), left), (1, 1, 0));
    }
}
