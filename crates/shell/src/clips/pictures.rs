//! Only manage PNGs in the two layouts written by Opal. Paths loaded from
//! the history file must not grant access to unrelated files.
use smooth_core::{date, i18n::tr};
use smooth_platform::{
    clipboard::MAX_PNG_BYTES,
    image::{self, Pixels},
    util,
};
use std::{
    fs::{self, File},
    io::{Read, Seek},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

fn key(p: &Pixels) -> String {
    // Preserve existing names for even pixel counts. The last BGRA pixel
    // of an odd-sized image used to be discarded, including all 1x1 images.
    let mix = |sum: u64, v: u64| (sum.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    let (pairs, last) = p.bgra.as_chunks::<8>();
    let mut sum = pairs.iter().fold(u64::from(p.w) * 31 + u64::from(p.h), |sum, c| mix(sum, u64::from_le_bytes(*c)));
    if let Ok(pixel) = <[u8; 4]>::try_from(last) {
        sum = mix(sum, u64::from(u32::from_le_bytes(pixel)) | 1 << 32);
    }
    format!("{sum:016x}")
}

fn valid_key(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

// The prefix is translated. Only the date and time are locale independent.
fn picture_name(name: &str) -> bool {
    let Some((prefix, time)) = name.strip_suffix(".png").and_then(|s| s.rsplit_once(' ')) else { return false };
    let Some((label, day)) = prefix.rsplit_once(' ') else { return false };
    !label.is_empty()
        && !label.contains(':')
        && day.len() == 10
        && day.bytes().enumerate().all(|(i, b)| if matches!(i, 4 | 7) { b == b'-' } else { b.is_ascii_digit() })
        && time.len() == 6
        && time.bytes().all(|b| b.is_ascii_digit())
}

fn layout(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else { return false };
    let mut parts = relative.components();
    let Some(Component::Normal(first)) = parts.next() else { return false };
    let Some(first) = first.to_str() else { return false };
    match parts.next() {
        None => first.strip_suffix(".png").is_some_and(valid_key),
        Some(Component::Normal(name)) if valid_key(first) && parts.next().is_none() => name.to_str().is_some_and(picture_name),
        _ => false,
    }
}

// Hold directory handles without FILE_SHARE_DELETE during the operation.
// Open the directory itself, without following a junction or symlink.
fn directory(path: &Path) -> Option<File> {
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    let file = File::options().access_mode(FILE_READ_ATTRIBUTES.0).share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0).custom_flags(flags.0).open(path).ok()?;
    let meta = file.metadata().ok()?;
    (meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0).then_some(file)
}

fn regular(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 && m.len() > 0)
}

pub(super) fn remove(root: &Path, path: &Path) -> Option<()> {
    if !layout(root, path) {
        return None;
    }
    let _root = directory(root)?;
    let parent = path.parent()?;
    let folder = if parent != root { Some(directory(parent)?) } else { None };
    if !regular(path) {
        return None;
    }
    fs::remove_file(path).ok()?;
    if folder.is_some() {
        drop(folder);
        let _ = fs::remove_dir(parent);
    }
    Some(())
}

fn open_png(root: &Path, path: &Path) -> Option<(File, usize)> {
    if !layout(root, path) {
        return None;
    }
    let _root = directory(root)?;
    let parent = path.parent()?;
    let _folder = if parent != root { Some(directory(parent)?) } else { None };
    let mut file = File::options().read(true).share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 || !(1..=MAX_PNG_BYTES as u64).contains(&meta.len()) {
        return None;
    }
    let mut magic = [0; 8];
    file.read_exact(&mut magic).ok()?;
    if &magic != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    file.rewind().ok()?;
    Some((file, meta.len() as usize))
}

pub(crate) fn preview(root: &Path, path: &Path, max: u32) -> Option<Pixels> {
    let (file, _) = open_png(root, path)?;
    image::png_preview(&file, max).ok()
}

pub(super) fn read(root: &Path, path: &Path) -> Option<Vec<u8>> {
    let (mut file, len) = open_png(root, path)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).ok()?;
    bytes.resize(len, 0);
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

pub(crate) fn keep(root: &Path, p: &Pixels, png: Option<&[u8]>, shot: bool) -> Option<PathBuf> {
    fs::create_dir_all(root).ok()?;
    let _root = directory(root)?;
    let own = root.join(key(p));
    let legacy = own.with_extension("png");
    if regular(&legacy) {
        return Some(legacy);
    }
    fs::create_dir_all(&own).ok()?;
    let _folder = directory(&own)?;
    let existing = || fs::read_dir(&own).ok()?.flatten().map(|e| e.path()).find(|path| layout(root, path) && regular(path));
    if let Some(path) = existing() {
        return Some(path);
    }
    let what = if shot { tr("Screenshot") } else { tr("Picture") };
    let path = own.join(format!("{what} {}.png", date::stamp(util::local_now())));
    match image::store_picture(&path, p, png) {
        Ok(()) => Some(path),
        Err(_) => existing(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);
    impl Temp {
        fn new(case: &str) -> Self {
            let path = std::env::temp_dir().join(format!("Opal-history-{}-{case}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sample(blue: u8) -> Pixels {
        Pixels { w: 1, h: 1, bgra: vec![blue, 20, 30, 255] }
    }

    #[test]
    fn history_uses_every_pixel_and_preserves_even_sized_keys() {
        assert_ne!(key(&sample(1)), key(&sample(2)));
        let pixels = Pixels { w: 2, h: 1, bgra: vec![0; 8] };
        let old = 63u64.rotate_left(5).wrapping_mul(0x517c_c1b7_2722_0a95);
        assert_eq!(key(&pixels), format!("{old:016x}"));
    }

    #[test]
    fn history_paths_accept_only_the_two_storage_layouts() {
        let root = Path::new(r"C:\Opal\stash");
        for bad in [
            r"unrelated.png",
            r"..\0123456789abcdef.png",
            r"0123456789abcdef\..\0123456789abcdef.png",
            r"0123456789abcdef\sub\test.png",
            r"0123456789abcdef\test.png:stream.png",
            r"0123456789abcdef\unrelated.png",
            r"0123456789abcdef\picture:stream 2026-03-16 102033.png",
            r"0123456789abcdef\test.exe",
            r"unrelated\test.png",
            r"C:\Opal\stash-other\0123456789abcdef.png",
        ] {
            assert!(!layout(root, &root.join(bad)), "{bad}");
        }
        assert!(layout(root, &root.join(r"0123456789abcdef.png")));
        assert!(layout(root, &root.join(r"0123456789abcdef\Снимок экрана 2026-03-16 102033.png")));
    }

    #[test]
    fn previews_use_the_checked_file_even_after_path_replacement() {
        let _apartment = util::mta().unwrap();
        let Temp(ref root) = Temp::new("preview");
        let original = sample(10);
        let path = keep(root, &original, None, true).unwrap();
        let (handle, _) = open_png(root, &path).unwrap();
        let moved = root.join("moved.png");
        fs::rename(&path, &moved).unwrap();
        fs::write(&path, b"not a PNG").unwrap();
        assert_eq!(image::png_preview(&handle, 256).unwrap(), original);
        assert!(preview(root, &moved, 256).is_none());
        assert!(preview(root, &path, 256).is_none());
        assert!(read(root, &path).is_none());
        drop(handle);
        fs::rename(&moved, &path).unwrap();
        assert_eq!(preview(root, &path, 720), Some(original));
    }

    #[test]
    fn native_png_round_trip_and_collision_leave_no_temporary_copy() {
        let _apartment = util::mta().unwrap();
        let Temp(ref root) = Temp::new("roundtrip");
        let p = sample(10);
        assert!(directory(root).is_some());
        let path = keep(root, &p, None, true).unwrap();
        let bytes = read(root, &path).unwrap();
        assert_eq!(image::decode(&bytes, 0).unwrap(), p);
        let unrelated = path.parent().unwrap().join("personal.png");
        fs::write(&unrelated, b"preserve").unwrap();
        assert!(remove(root, &unrelated).is_none());
        assert_eq!(fs::read(&unrelated).unwrap(), b"preserve");
        fs::remove_file(unrelated).unwrap();
        assert_eq!(keep(root, &p, Some(&bytes), false).unwrap(), path);
        assert!(image::store_picture(&path, &sample(11), None).is_err());
        assert_eq!(read(root, &path).unwrap(), bytes);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        remove(root, &path).unwrap();
        assert!(!path.parent().unwrap().exists());
        let again = keep(root, &p, Some(&bytes), false).unwrap();
        assert_eq!(read(root, &again).unwrap(), bytes);
        remove(root, &again).unwrap();
        let legacy = root.join(key(&p)).with_extension("png");
        fs::write(&legacy, &bytes).unwrap();
        assert_eq!(preview(root, &legacy, 256).as_ref(), Some(&p));
        assert_eq!(keep(root, &p, None, false).unwrap(), legacy);
        remove(root, &legacy).unwrap();
        assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    }

    #[test]
    fn directory_link_cannot_redirect_history_operations() {
        let Temp(ref base) = Temp::new("link");
        let root = base.join("stash");
        let other = base.join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&other).unwrap();
        let p = sample(11);
        let folder = root.join(key(&p));
        let target = other.join("Picture 2026-01-01 001122.png");
        fs::write(&target, b"preserve").unwrap();
        if let Err(e) = std::os::windows::fs::symlink_dir(&other, &folder) {
            if e.raw_os_error() == Some(1314) {
                eprintln!("Windows did not grant symlink creation");
                return;
            }
            panic!("{e}");
        }
        let path = folder.join(target.file_name().unwrap());
        assert!(preview(&root, &path, 256).is_none());
        assert!(read(&root, &path).is_none());
        assert!(remove(&root, &path).is_none());
        assert!(keep(&root, &p, Some(b"wrong"), false).is_none());
        assert_eq!(fs::read(&target).unwrap(), b"preserve");
        assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
        fs::remove_dir(&folder).unwrap();
    }
}
