//! UI-thread cache. Keep live tray entries until the tray replaces them.
//! Other pictures share a byte budget as well as a limit on key count.
use super::BIG;
use smooth_compose::Bitmap;
use smooth_platform::image::Pixels;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const ENTRIES: usize = 500;
const BYTES: usize = 32 * 1024 * 1024;
const LARGE: usize = 12;
const RETRY: Duration = Duration::from_secs(60);

/// Only the slot that started this load owns a strong reference. Removal,
/// replacement and DPI changes invalidate even a result waiting in the UI queue.
pub struct Load {
    pub key: String,
    owner: Weak<()>,
}

impl Load {
    pub fn current(&self) -> bool {
        self.owner.strong_count() != 0
    }
}

struct Entry {
    image: Option<Rc<Bitmap>>,
    _loading: Option<Arc<()>>,
    retry: Option<Instant>,
    used: Cell<u64>,
}

#[derive(Default)]
struct Usage {
    count: usize,
    bytes: usize,
    large: usize,
}

impl Usage {
    fn cost(key: &str, entry: &Entry) -> usize {
        key.len() + entry.image.as_ref().map_or(0, |b| b.bgra.capacity())
    }

    fn remove(&mut self, key: &str, entry: &Entry) {
        if !key.starts_with("tray:") {
            self.count -= 1;
            self.bytes -= Self::cost(key, entry);
            self.large -= usize::from(key.starts_with(BIG));
        }
    }
}

#[derive(Default)]
pub struct Cache {
    entries: HashMap<String, Entry>,
    clock: Cell<u64>,
    usage: Usage,
}

impl Cache {
    fn stamp(&self) -> u64 {
        let n = self.clock.get().wrapping_add(1);
        self.clock.set(n);
        n
    }

    /// The outer option distinguishes a miss from a pending or failed load.
    pub fn get(&self, key: &str) -> Option<&Option<Rc<Bitmap>>> {
        let e = self.entries.get(key)?;
        if e.retry.is_some_and(|at| Instant::now() >= at) {
            return None;
        }
        e.used.set(self.stamp());
        Some(&e.image)
    }

    pub fn remove(&mut self, key: &str) {
        if let Some(e) = self.entries.remove(key) {
            self.usage.remove(key, &e);
        }
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.entries.retain(|key, entry| {
            let stay = keep(key);
            if !stay {
                self.usage.remove(key, entry);
            }
            stay
        });
    }

    pub fn release_large(&mut self, keep: Option<&str>) {
        if self.usage.large != 0 {
            self.retain(|k| !k.starts_with(BIG) || Some(k) == keep);
        }
    }

    fn put(&mut self, key: String, image: Option<Rc<Bitmap>>, loading: Option<Arc<()>>) {
        self.remove(&key);
        let tray = key.starts_with("tray:");
        let retry = (!tray && image.is_none() && loading.is_none()).then(|| Instant::now() + RETRY);
        let entry = Entry { image, _loading: loading, retry, used: Cell::new(self.stamp()) };
        if !tray {
            self.usage.count += 1;
            self.usage.bytes += Usage::cost(&key, &entry);
            self.usage.large += usize::from(key.starts_with(BIG));
        }
        self.entries.insert(key, entry);
        while self.usage.count > ENTRIES || self.usage.bytes > BYTES || self.usage.large > LARGE {
            let large_only = self.usage.large > LARGE;
            let victim = self.entries.iter().filter(|(k, _)| !k.starts_with("tray:") && (!large_only || k.starts_with(BIG))).min_by_key(|(_, e)| e.used.get());
            let Some((key, _)) = victim else { break };
            self.remove(&key.clone());
        }
    }

    pub fn insert(&mut self, key: String, image: Option<Rc<Bitmap>>) {
        self.put(key, image, None);
    }

    pub fn begin(&mut self, key: String) -> Option<Load> {
        if key.is_empty() || key.starts_with("tray:") || self.get(&key).is_some() {
            return None;
        }
        let owner = Arc::new(());
        let load = Load { key: key.clone(), owner: Arc::downgrade(&owner) };
        self.put(key, None, Some(owner));
        Some(load)
    }

    /// Return whether a new picture needs painting. Failed loads keep the
    /// same placeholder as pending ones until the next retry.
    pub fn finish(&mut self, load: Load, pixels: Option<Pixels>) -> bool {
        if !load.current() {
            return false;
        }
        let image = pixels.and_then(|p| {
            let (w, h) = (p.w, p.h);
            ((1..=1024).contains(&w) && (1..=1024).contains(&h) && p.bgra.len() == (w * h * 4) as usize).then(|| Bitmap::new(w, h, p.bgra))
        });
        let changed = image.is_some();
        self.insert(load.key, image);
        changed
    }
}

impl Extend<(String, Option<Rc<Bitmap>>)> for Cache {
    fn extend<T: IntoIterator<Item = (String, Option<Rc<Bitmap>>)>>(&mut self, iter: T) {
        for (key, image) in iter {
            self.insert(key, image);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icon() -> Option<Rc<Bitmap>> {
        Some(Bitmap::new(1, 1, vec![1, 2, 3, 255]))
    }

    #[test]
    fn overflowing_cache_keeps_recent_icons_and_tray_entries() {
        let mut cache = Cache::default();
        cache.insert("tray:0".into(), icon());
        for i in 0..ENTRIES {
            cache.insert(i.to_string(), icon());
        }
        let hot = cache.get("0").unwrap().clone().unwrap();
        cache.insert("new".into(), icon());
        assert_eq!(cache.usage.count, ENTRIES);
        assert!(cache.get("1").is_none());
        assert!(Rc::ptr_eq(&hot, cache.get("0").unwrap().as_ref().unwrap()));
        assert!(cache.get("new").is_some() && cache.get("tray:0").is_some());
        cache.retain(|k| k.starts_with("tray:"));
        assert_eq!((cache.usage.count, cache.usage.bytes), (0, 0));
        assert_eq!(cache.entries.len(), 1);
    }

    #[test]
    fn pixel_budget_is_independent_of_entry_count() {
        let mut cache = Cache::default();
        let image = Bitmap::new(1024, 1024, vec![0; 1024 * 1024 * 4]);
        for i in 0..12 {
            cache.insert(format!("wall:{i}"), Some(image.clone()));
        }
        assert!(cache.usage.bytes <= BYTES);
        assert_eq!(cache.usage.count, 7);
        assert!(cache.get("wall:4").is_none() && cache.get("wall:5").is_some());
        cache.insert("wall:5".into(), icon());
        assert_eq!(cache.usage.count, 7);
        assert!(cache.usage.bytes < 25 * 1024 * 1024);
        cache.retain(|_| false);
        assert_eq!((cache.usage.count, cache.usage.bytes, cache.usage.large), (0, 0, 0));
    }

    #[test]
    fn large_previews_age_independently_and_release_inflight_slots() {
        let mut cache = Cache::default();
        cache.insert("app".into(), icon());
        for i in 0..LARGE {
            cache.insert(format!("big:{i}"), icon());
        }
        assert!(cache.get("big:0").is_some());
        let load = cache.begin("big:next".into()).unwrap();
        assert_eq!(cache.usage.large, LARGE);
        assert!(cache.get("big:1").is_none());
        assert!(cache.get("app").is_some());
        cache.release_large(Some("big:0"));
        assert!(!load.current());
        assert!(!cache.finish(load, None));
        assert!(cache.get("big:next").is_none());
        assert_eq!((cache.usage.large, cache.usage.count), (1, 2));
        cache.release_large(None);
        assert_eq!((cache.usage.large, cache.usage.count), (0, 1));
    }

    #[test]
    fn an_old_load_cannot_overwrite_a_replacement_or_a_new_request() {
        let mut cache = Cache::default();
        let first = cache.begin("face:person".into()).unwrap();
        assert!(cache.begin("face:person".into()).is_none());
        cache.remove("face:person");
        let later = cache.begin("face:person".into()).unwrap();
        assert!(!first.current() && later.current());
        assert!(!cache.finish(first, None));
        assert!(later.current());
        let fresh = icon().unwrap();
        cache.insert("face:person".into(), Some(fresh.clone()));
        assert!(!cache.finish(later, None));
        assert!(Rc::ptr_eq(&fresh, cache.get("face:person").unwrap().as_ref().unwrap()));
        assert!(cache.begin("tray:0".into()).is_none());
    }

    #[test]
    fn malformed_results_are_not_drawn_and_can_be_retried_on_demand() {
        let mut cache = Cache::default();
        let bad = [Pixels { w: 0, h: 1, bgra: vec![] }, Pixels { w: u32::MAX, h: u32::MAX, bgra: vec![] }, Pixels { w: 1, h: 1, bgra: vec![1, 2, 3] }];
        for pixels in bad {
            let item = cache.begin("bad".into()).unwrap();
            assert!(!cache.finish(item, Some(pixels)));
            assert!(matches!(cache.get("bad"), Some(None)));
            assert!(cache.begin("bad".into()).is_none());
            cache.entries.get_mut("bad").unwrap().retry = Some(Instant::now());
        }
        let item = cache.begin("bad".into()).unwrap();
        assert!(cache.finish(item, Some(Pixels { w: 1, h: 1, bgra: vec![0; 4] })));
        assert!(matches!(cache.get("bad"), Some(Some(_))));
    }
}
