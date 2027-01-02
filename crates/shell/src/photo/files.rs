//! Native file dialogs run on the editor's STA. Export always writes a PNG copy.
use smooth_core::i18n::tr;
use smooth_platform::{
    checked_file,
    image::{self, Pixels},
    util,
};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::SystemTime,
};
use windows::core::*;
use windows::Win32::{
    Foundation::*,
    System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
    UI::{
        Shell::{Common::COMDLG_FILTERSPEC, *},
        WindowsAndMessaging::*,
    },
};

pub(super) fn load(path: &str) -> Result<Pixels> {
    image::load_for_editing(path)
}

fn show(hwnd: HWND, dialog: &IFileDialog) -> Result<Option<String>> {
    unsafe {
        if let Err(e) = dialog.Show(Some(hwnd)) {
            return if e.code() == ERROR_CANCELLED.to_hresult() { Ok(None) } else { Err(e) };
        }
        let path = util::take(dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?);
        if path.is_empty() {
            return Err(E_INVALIDARG.into());
        }
        Ok(Some(path))
    }
}

pub(super) fn choose(hwnd: HWND) -> Result<Option<String>> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let name = HSTRING::from(tr("Picture"));
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: w!("*.png;*.jpg;*.jpeg;*.bmp;*.webp;*.tif;*.tiff") }])?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_FILEMUSTEXIST)?;
        show(hwnd, &dialog)
    }
}

fn same_image(path: &Path, original: &str) -> bool {
    let input = Path::new(original);
    if path == input {
        return true;
    }
    // Account for drive aliases, junctions, short file names and different case.
    let same_path = match (fs::canonicalize(path), fs::canonicalize(input)) {
        (Ok(a), Ok(b)) => a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase(),
        _ => path.to_string_lossy().to_lowercase() == original.to_lowercase(),
    };
    // Two hard links can have different canonical names.
    let id = |p: &Path| checked_file::identity(&File::open(p).ok()?);
    same_path || id(path).is_some_and(|a| Some(a) == id(input))
}

#[derive(PartialEq, Eq)]
struct Stamp {
    id: (u32, u32, u32),
    size: u64,
    modified: SystemTime,
}

impl Stamp {
    fn read(file: &File) -> Result<Self> {
        let meta = file.metadata()?;
        Ok(Self { id: checked_file::identity(file).ok_or_else(|| Error::from(E_FAIL))?, size: meta.len(), modified: meta.modified()? })
    }

    fn at(path: &Path) -> Result<Self> {
        Self::read(&checked_file::open(path, false).ok_or_else(|| Error::from(E_FAIL))?)
    }
}

enum Target<'a> {
    New,
    Confirmed(Stamp),
    Previous(&'a SavedCopy),
}

/// The input path is never a quick-save target. Remember only a PNG that
/// this editor instance wrote and verify its bytes before replacing it.
pub(super) struct SavedCopy {
    path: PathBuf,
    stamp: Stamp,
    digest: String,
}

impl SavedCopy {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    fn save(path: &Path, pixels: &Pixels, target: Target<'_>, original: Option<&str>) -> Result<Option<Self>> {
        if original.is_some_and(|p| same_image(path, p)) {
            return Ok(None);
        }
        // Check before encoding. Deny writes and renames while preparing the
        // new PNG, but never keep a lock while a confirmation dialog is open.
        let existing = match &target {
            Target::New => None,
            Target::Confirmed(stamp) | Target::Previous(Self { stamp, .. }) => {
                let Some(file) = checked_file::open(path, false) else {
                    if matches!(target, Target::Previous(_)) {
                        return Ok(None);
                    }
                    return Err(E_FAIL.into());
                };
                if Stamp::read(&file)? != *stamp {
                    return Ok(None);
                }
                if let Target::Previous(prev) = target {
                    if prev.path() != path || checked_file::digest((&file).take(stamp.size))? != prev.digest {
                        return Ok(None);
                    }
                }
                Some(file)
            }
        };
        let pending = encode(path, pixels)?;
        let stamp = Stamp::read(pending.file())?;
        if stamp.size == 0 {
            return Err(E_FAIL.into());
        }
        let digest = checked_file::digest(pending.file().take(stamp.size))?;
        if original.is_some_and(|p| same_image(path, p)) {
            return Ok(None);
        }
        let replace = existing.is_some();
        if let Some(ref locked) = existing {
            if Stamp::at(path)? != Stamp::read(locked)? {
                return Ok(None);
            }
        }
        // Release both rename locks only when ready to commit.
        drop(existing);
        pending.commit(replace)?;
        Ok(Some(Self { path: path.to_owned(), stamp, digest }))
    }
}

pub(super) fn save(hwnd: HWND, pixels: &Pixels, original: Option<&str>, previous: Option<&SavedCopy>) -> Result<Option<SavedCopy>> {
    let title = HSTRING::from(tr("Save a PNG copy"));
    if let Some(copy) = previous {
        if let Some(saved) = SavedCopy::save(copy.path(), pixels, Target::Previous(copy), original)? {
            return Ok(Some(saved));
        }
        let warning = HSTRING::from(tr("The saved copy has changed or is missing. Choose a new file to keep your edits."));
        unsafe { MessageBoxW(Some(hwnd), &warning, &title, MB_OK | MB_ICONWARNING) };
    }
    loop {
        let selected = unsafe {
            let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetTitle(&title)?;
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("PNG"), pszSpec: w!("*.png") }])?;
            dialog.SetDefaultExtension(w!("png"))?;
            let timestamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis();
            dialog.SetFileName(&HSTRING::from(format!("Opal-{timestamp}.png")))?;
            // Ask for replacement only after ruling out the original.
            let options = FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_PATHMUSTEXIST | FOS_STRICTFILETYPES | FOS_NOTESTFILECREATE;
            dialog.SetOptions((dialog.GetOptions()? | options) & !FOS_OVERWRITEPROMPT)?;
            show(hwnd, &dialog)?
        };
        let Some(name) = selected else { return Ok(None) };
        let path = Path::new(&name);
        if original.is_some_and(|p| same_image(path, p)) {
            let text = HSTRING::from(tr("Choose a different name to keep the original image."));
            unsafe { MessageBoxW(Some(hwnd), &text, &title, MB_OK | MB_ICONINFORMATION) };
            continue;
        }
        let target = if path.try_exists()? {
            let stamp = Stamp::at(path)?;
            let text = HSTRING::from(format!("{}\n\n{name}", tr("Replace the existing PNG file?")));
            if unsafe { MessageBoxW(Some(hwnd), &text, &title, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) } != IDYES {
                continue;
            }
            Target::Confirmed(stamp)
        } else {
            Target::New
        };
        if let Some(saved) = SavedCopy::save(path, pixels, target, original)? {
            return Ok(Some(saved));
        }
    }
}

pub(super) fn write_copy(path: &Path, pixels: &Pixels, replace: bool) -> Result<()> {
    encode(path, pixels)?.commit(replace)
}

fn encode<'a>(path: &'a Path, pixels: &Pixels) -> Result<image::PendingPicture<'a>> {
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) || path.file_name().is_some_and(|s| s.as_encoded_bytes().contains(&b':')) {
        return Err(E_INVALIDARG.into());
    }
    image::PendingPicture::png(path, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{CoCreateGuid, CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

    struct TestFolder(std::path::PathBuf);
    impl Drop for TestFolder {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("Копия.PNG"));
            let _ = fs::remove_file(self.0.join("other.png"));
            let _ = fs::remove_dir(&self.0);
            unsafe { CoUninitialize() };
        }
    }

    fn folder() -> Result<TestFolder> {
        let directory = std::env::temp_dir().join(format!("opal-editor-{:?}", unsafe { CoCreateGuid()? }));
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        if let Err(error) = fs::create_dir(&directory) {
            unsafe { CoUninitialize() };
            return Err(error.into());
        }
        Ok(TestFolder(directory))
    }

    fn sample() -> Pixels {
        Pixels { w: 1, h: 1, bgra: vec![30, 20, 10, 255] }
    }

    #[test]
    fn a_replacement_during_confirmation_is_not_the_confirmed_file() -> Result<()> {
        let folder = folder()?;
        let path = folder.0.join("Копия.PNG");
        let other = folder.0.join("other.png");
        let saved = SavedCopy::save(&path, &sample(), Target::New, None)?.unwrap();
        let confirmed = Stamp::at(&path)?;
        fs::copy(&path, &other)?;
        File::options().write(true).open(&other)?.set_modified(confirmed.modified)?;
        fs::rename(&other, &path)?;
        let replacement = Stamp::at(&path)?;
        assert_ne!(replacement.id, confirmed.id);
        assert_eq!(replacement.modified, confirmed.modified);
        assert!(SavedCopy::save(&path, &sample(), Target::Confirmed(confirmed), None)?.is_none());
        assert!(SavedCopy::save(&path, &sample(), Target::Previous(&saved), None)?.is_none());
        assert_eq!(Stamp::at(&path)?.id, replacement.id);
        assert_eq!(fs::read_dir(&folder.0)?.count(), 1);
        Ok(())
    }

    #[test]
    fn quick_save_rejects_modified_bytes_before_encoding_even_with_matching_metadata() -> Result<()> {
        let folder = folder()?;
        let path = folder.0.join("Копия.PNG");
        // A noisy image forces several 64 KiB reads even after PNG compression.
        let mut pixels = Pixels { w: 256, h: 256, bgra: Vec::new() };
        let mut state = 17u32;
        for _ in 0..pixels.w * pixels.h {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let [_, b, g, r] = state.to_le_bytes();
            pixels.bgra.extend_from_slice(&[b, g, r, 255]);
        }
        let saved = SavedCopy::save(&path, &pixels, Target::New, None)?.unwrap();
        let mut external = fs::read(&path)?;
        assert!(external.len() > 2 * 64 * 1024);
        assert_eq!(saved.digest, util::sha256(&external));
        *external.last_mut().unwrap() ^= 1;
        fs::write(&path, &external)?;
        File::options().write(true).open(&path)?.set_modified(saved.stamp.modified)?;
        assert!(Stamp::at(&path)? == saved.stamp);
        // A malformed buffer would fail if passed to the encoder.
        let invalid = Pixels { w: 1, h: 1, bgra: vec![] };
        assert!(SavedCopy::save(&path, &invalid, Target::Previous(&saved), None)?.is_none());
        assert_eq!(fs::read(&path)?, external);
        Ok(())
    }

    #[test]
    fn original_hard_link_and_busy_copy_are_protected() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = folder()?;
        let path = folder.0.join("Копия.PNG");
        let saved = SavedCopy::save(&path, &sample(), Target::New, None)?.unwrap();
        let alias = folder.0.join("other.png");
        fs::hard_link(&path, &alias)?;
        assert!(same_image(&path, alias.to_str().unwrap()));
        assert!(SavedCopy::save(&path, &sample(), Target::Previous(&saved), alias.to_str())?.is_none());
        fs::remove_file(&alias)?;
        let busy = File::options().write(true).share_mode(0).open(&path)?;
        assert!(SavedCopy::save(&path, &sample(), Target::Previous(&saved), None)?.is_none());
        drop(busy);
        assert_eq!(Stamp::at(&path)?.id, saved.stamp.id);
        assert!(SavedCopy::save(&path, &sample(), Target::Previous(&saved), None)?.is_some());
        Ok(())
    }

    #[test]
    fn pending_png_cannot_be_modified_or_renamed_while_being_checked() -> Result<()> {
        let folder = folder()?;
        let path = folder.0.join("Копия.PNG");
        let pending = encode(&path, &sample())?;
        let staged = fs::read_dir(&folder.0)?.next().unwrap()?.path();
        assert!(fs::write(&staged, b"changed").is_err());
        assert!(fs::rename(&staged, folder.0.join("other.png")).is_err());
        pending.commit(false)?;
        assert_eq!(load(path.to_str().unwrap())?, sample());
        assert!(!staged.exists());
        Ok(())
    }

    #[test]
    fn failed_cancelled_or_conflicting_export_cleans_up_only_the_pending_png() -> Result<()> {
        let folder = folder()?;
        let path = folder.0.join("Копия.PNG");
        let invalid = Pixels { w: 2, h: 1, bgra: vec![] };
        assert!(encode(&path, &invalid).is_err());
        assert!(encode(&folder.0.join("image:stream.png"), &sample()).is_err());
        assert_eq!(fs::read_dir(&folder.0)?.count(), 0);
        drop(encode(&path, &sample())?);
        assert_eq!(fs::read_dir(&folder.0)?.count(), 0);
        let pending = encode(&path, &sample())?;
        fs::write(&path, b"another program")?;
        assert!(pending.commit(false).is_err());
        assert_eq!(fs::read(&path)?, b"another program");
        assert_eq!(fs::read_dir(&folder.0)?.count(), 1);
        Ok(())
    }

    #[test]
    fn translucent_png_round_trip_and_overwrite_guard() -> Result<()> {
        let folder = folder()?;
        let path = folder.0.join("Копия.PNG");
        let p = Pixels { w: 2, h: 1, bgra: vec![0, 0, 128, 128, 0, 0, 0, 0] };
        write_copy(&path, &p, false)?;
        let name = path.to_str().unwrap();
        assert_eq!(load(name)?, p);
        assert!(same_image(&folder.0.join("копия.png"), name));
        let q = Pixels { w: 1, h: 1, bgra: vec![10, 100, 50, 255] };
        assert!(write_copy(&path, &q, false).is_err());
        assert_eq!(load(name)?, p);
        write_copy(&path, &q, true)?;
        assert_eq!(load(name)?, q);
        // Repeated saves update only the last exported PNG. Protect the
        // original, as well as a replacement with the same byte length.
        let saved = SavedCopy::save(&path, &p, Target::Confirmed(Stamp::at(&path)?), None)?.unwrap();
        assert!(SavedCopy::save(&path, &q, Target::Previous(&saved), Some(name))?.is_none());
        assert_eq!(load(name)?, p);
        let saved = SavedCopy::save(&path, &q, Target::Previous(&saved), None)?.unwrap();
        assert_eq!(load(name)?, q);
        let external = vec![17; saved.stamp.size as usize];
        fs::write(&path, &external)?;
        assert!(SavedCopy::save(&path, &p, Target::Previous(&saved), None)?.is_none());
        assert_eq!(fs::read(&path)?, external);
        assert_eq!(fs::read_dir(&folder.0)?.count(), 1);
        fs::remove_file(&path)?;
        assert!(SavedCopy::save(&path, &p, Target::Previous(&saved), None)?.is_none());
        assert_eq!(fs::read_dir(&folder.0)?.count(), 0);
        Ok(())
    }
}
