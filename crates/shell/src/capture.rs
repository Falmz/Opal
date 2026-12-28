//! Commands shared by Quick settings and Start search. Screen content stays local.
use crate::jobs::{Link, Msg};
use crate::state::Capture;
use smooth_core::i18n::{russian, tr};
use smooth_platform::{clipboard::Clip, screen, util};
use std::time::Duration;
use windows::Win32::Graphics::Dwm::DwmFlush;

/// Closing a panel starts an animation. Let the compositor finish it before
/// showing the selector or sampling pixels, without blocking the UI thread.
pub fn run(tool: Capture, link: &Link, history: bool, retreat: Duration) {
    let link = link.clone();
    util::thread("screen tools", move || {
        std::thread::sleep(retreat + Duration::from_millis(40));
        let _ = unsafe { DwmFlush() };
        // QR codes and extracted text may contain private data. Never open
        // a link automatically or repeat the contents in a notification.
        match tool {
            Capture::Picker => crate::pick::colour(&link),
            Capture::Record => crate::record::start(),
            _ => match capture(tool) {
                Ok(None) => {}
                Ok(Some(clip)) => link.copy_capture(tool.label(), clip, history),
                Err(message) => link.send(Msg::CaptureStatus(tool.label(), message)),
            },
        }
    });
}

/// With clipboard history off, only an explicit "Save and draw" writes a file.
/// Reserve its name first so a second capture cannot overwrite a saved image.
pub fn save(pixels: &smooth_platform::image::Pixels) -> Option<String> {
    use std::fs;
    use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    let folder = unsafe { util::take(SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None).ok()?) };
    let folder = std::path::PathBuf::from(folder).join("Opal");
    fs::create_dir_all(&folder).ok()?;
    let stamp = smooth_core::date::stamp(util::local_now());
    for i in 1..=1000 {
        let path = folder.join(format!("Opal {stamp}-{i}.png"));
        match fs::File::create_new(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
            Ok(file) => drop(file),
        }
        if smooth_platform::image::save_png(&path, pixels).is_err() {
            let _ = fs::remove_file(&path);
            return None;
        }
        return Some(path.to_string_lossy().into_owned());
    }
    None
}

fn capture(tool: Capture) -> Result<Option<Clip>, &'static str> {
    let failed = tr("Could not capture the screen");
    let pixels = if tool == Capture::Full { Some(screen::desktop().map_err(|_| failed)?) } else { screen::select().map_err(|_| failed)? };
    let Some(pixels) = pixels else { return Ok(None) };
    match tool {
        Capture::Region | Capture::Full => Ok(Some(Clip::Image(pixels))),
        Capture::Text => {
            let text = screen::text(&pixels, russian()).map_err(|_| tr("Text recognition is unavailable. Check your Windows language packs."))?;
            extracted(text, tr("No text found"))
        }
        Capture::Qr => extracted(screen::qr(&pixels).unwrap_or_default(), tr("No QR code found")),
        Capture::Picker | Capture::Record => unreachable!(),
    }
}

fn extracted(text: String, empty: &'static str) -> Result<Option<Clip>, &'static str> {
    if text.trim().is_empty() {
        return Err(empty);
    }
    // CF_UNICODETEXT treats the first NUL as the end of the string.
    if text.contains('\0') {
        return Err(tr("The result contains binary data"));
    }
    Ok(Some(Clip::Text(text)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_only_complete_text_without_interpreting_it() {
        assert!(extracted(" \n".into(), "empty").is_err());
        assert!(extracted("A\0B".into(), "empty").is_err());
        for input in ["https://example.invalid/", "Строка 1\nСтрока 2", " abc "] {
            assert!(matches!(extracted(input.into(), "empty"), Ok(Some(Clip::Text(t))) if t == input));
        }
    }
}
