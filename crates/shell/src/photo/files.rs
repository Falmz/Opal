//! Native file dialogs run on the editor's STA. Export always writes a PNG copy.
use smooth_core::i18n::tr;
use smooth_platform::{
    image::{self, Pixels},
    util,
};
use std::{fs, path::Path, time::SystemTime};
use windows::core::*;
use windows::Win32::{
    Foundation::*,
    Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH},
    System::Com::{CoCreateGuid, CoCreateInstance, CLSCTX_INPROC_SERVER},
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
    match (fs::canonicalize(path), fs::canonicalize(input)) {
        (Ok(a), Ok(b)) => a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase(),
        _ => path.to_string_lossy().to_lowercase() == original.to_lowercase(),
    }
}

pub(super) fn save_as(hwnd: HWND, pixels: &Pixels, original: Option<&str>) -> Result<Option<String>> {
    let title = HSTRING::from(tr("Save a PNG copy"));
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
        let replace = path.try_exists()?;
        if replace {
            let text = HSTRING::from(format!("{}\n\n{name}", tr("Replace the existing PNG file?")));
            if unsafe { MessageBoxW(Some(hwnd), &text, &title, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) } != IDYES {
                continue;
            }
        }
        write_copy(path, pixels, replace)?;
        return Ok(Some(name));
    }
}

pub(super) fn write_copy(path: &Path, pixels: &Pixels, replace: bool) -> Result<()> {
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) {
        return Err(E_INVALIDARG.into());
    }
    // Commit the encoded file in one rename on the same volume. If another
    // program creates the requested name in the meantime, keep its file.
    let tmp = path.with_file_name(format!(".opal-{:?}.tmp", unsafe { CoCreateGuid()? }));
    drop(fs::File::create_new(&tmp)?);
    let result = image::save_png(&tmp, pixels).and_then(|()| {
        let mut flags = MOVEFILE_WRITE_THROUGH;
        if replace {
            flags |= MOVEFILE_REPLACE_EXISTING;
        }
        unsafe { MoveFileExW(&HSTRING::from(tmp.as_os_str()), &HSTRING::from(path.as_os_str()), flags) }
    });
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

    struct TestFolder(std::path::PathBuf);
    impl Drop for TestFolder {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("Копия.PNG"));
            let _ = fs::remove_dir(&self.0);
            unsafe { CoUninitialize() };
        }
    }

    #[test]
    fn translucent_png_round_trip_and_overwrite_guard() -> Result<()> {
        let directory = std::env::temp_dir().join(format!("opal-editor-{:?}", unsafe { CoCreateGuid()? }));
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        if let Err(error) = fs::create_dir(&directory) {
            unsafe { CoUninitialize() };
            return Err(error.into());
        }
        let folder = TestFolder(directory);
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
        assert_eq!(fs::read_dir(&folder.0)?.count(), 1);
        Ok(())
    }
}
