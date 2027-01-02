//! Where pictures come from. A key is an app id, a path, or one of these prefixes.
mod cache;
pub use cache::{Cache, Load};

use smooth_core::stash::{StashItem, StashKind};
use smooth_platform::image::Pixels;
use smooth_platform::{apps, image};
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};

/// Pixels of an app icon; depends on how fine the screens are.
pub static SIZE: AtomicI32 = AtomicI32::new(64);

/// Pictures that came with notifications.
pub const FACE: &str = "face:";

/// Pictures to look at closely: only a few of them are kept.
pub const BIG: &str = "big:";
pub const PREVIEW: &str = "preview:";

/// Keep managed PNGs separate from ordinary files, even for the same path.
pub fn clip_key(item: &StashItem, size: &str) -> Option<String> {
    let path = item.face()?;
    Some(match item.kind {
        StashKind::Image(_) => history_key(size, path),
        _ => format!("{size}{path}"),
    })
}

pub fn history_key(size: &str, path: &str) -> String {
    format!("{size}stash:{path}")
}

/// Slow; runs on a worker thread.
pub fn load(key: &str) -> Option<Pixels> {
    for (prefix, max) in [(PREVIEW, 256), (BIG, crate::jobs::BIG)] {
        if let Some(path) = key.strip_prefix(prefix).and_then(|p| p.strip_prefix("stash:")) {
            return crate::clips::pictures::preview(&smooth_platform::util::data_dir().join("stash"), path.as_ref(), max);
        }
    }
    if let Some(p) = key.strip_prefix(PREVIEW) {
        return apps::preview(p, 256);
    }
    if let Some(p) = key.strip_prefix(BIG) {
        return image::load(p, crate::jobs::BIG).ok().or_else(|| apps::preview(p, 256));
    }
    if let Some(p) = key.strip_prefix("wall:") {
        return image::load(p, 280).ok();
    }
    if let Some(p) = key.strip_prefix(FACE) {
        return image::load(p, 128).ok();
    }
    if key.starts_with("tray:") || key.is_empty() {
        return None;
    }
    let ext = std::path::Path::new(key).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    // An icon chosen by the user.
    if key.contains(":\\") && ["png", "jpg", "jpeg", "ico", "webp", "bmp"].contains(&ext.as_str()) {
        return image::load(key, 96).ok();
    }
    apps::icon(key, SIZE.load(Relaxed)).or_else(|| apps::sender_icon(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_history_cannot_reuse_an_ordinary_file_preview() {
        let path = r"C:\outside\example.png";
        let saved = StashItem { id: 1, at: 0, pinned: false, kind: StashKind::Image(path.into()), picture: None };
        let files = StashItem { kind: StashKind::Files(vec![path.into()]), ..saved.clone() };
        for size in [PREVIEW, BIG] {
            let key = clip_key(&saved, size).unwrap();
            assert_ne!(key, clip_key(&files, size).unwrap());
            assert_eq!(key, history_key(size, path));
            assert!(load(&key).is_none());
        }
    }
}
