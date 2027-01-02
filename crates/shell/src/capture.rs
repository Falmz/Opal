//! Commands shared by Quick settings and Start search. Screen content stays local.
use crate::jobs::{Link, Msg};
use crate::state::Capture;
use smooth_core::config::{Config, Lang};
use smooth_core::i18n::{language, tr};
use smooth_platform::{clipboard::Clip, image, screen, util};
use std::time::Duration;
use windows::Win32::Graphics::Dwm::DwmFlush;

/// Closing a panel starts an animation. Let the compositor finish it before
/// showing the selector or sampling pixels, without blocking the UI thread.
pub fn run(tool: Capture, link: &Link, history: bool, shot_text: bool, retreat: Duration) {
    // Reserve before the animation so a double invocation cannot open
    // a second selector after the first was cancelled.
    let recording = if tool == Capture::Record {
        let Some(session) = crate::record::Session::reserve() else { return };
        Some(session)
    } else {
        None
    };
    let link = link.clone();
    util::thread("screen tools", move || {
        std::thread::sleep(retreat + Duration::from_millis(40));
        let _ = unsafe { DwmFlush() };
        if let Some(session) = recording {
            return session.run();
        }
        // QR codes and extracted text may contain private data. Never open
        // a link automatically or repeat the contents in a notification.
        match tool {
            Capture::Picker => crate::pick::colour(&link),
            _ => match capture(tool) {
                Ok(None) => {}
                Ok(Some(clip)) => link.copy_capture(tool.label(), clip, history, shot_text),
                Err(message) => link.send(Msg::CaptureStatus(tool.label(), message)),
            },
        }
    });
}

fn capture(tool: Capture) -> Result<Option<Clip>, &'static str> {
    let failed = tr("Could not capture the screen");
    let pixels = if tool == Capture::Full { Some(screen::desktop().map_err(|_| failed)?) } else { screen::select().map_err(|_| failed)? };
    let Some(pixels) = pixels else { return Ok(None) };
    match tool {
        Capture::Region | Capture::Full => Ok(Some(Clip::Image(pixels))),
        Capture::Text => extracted(recognize(&pixels)?, tr("No text found")),
        Capture::Qr => extracted(screen::qr(&pixels).unwrap_or_default(), tr("No QR code found")),
        Capture::Picker | Capture::Record => unreachable!(),
    }
}

pub(crate) fn recognize(pixels: &image::Pixels) -> Result<String, &'static str> {
    screen::text(pixels, language()).map_err(|_| tr("Text recognition is unavailable. Check your Windows language packs."))
}

/// An explicit OCR language bypasses the profile. Otherwise read the UI language
/// without the normal loader's repair/backup side effects.
pub fn ocr_language(args: &[String], system: Lang) -> Option<Lang> {
    if args.first()?.is_empty() || args.len() > 2 {
        return None;
    }
    match args.get(1).map(String::as_str) {
        Some("ru") => Some(Lang::Ru),
        Some("en") => Some(Lang::En),
        Some("pl") => Some(Lang::Pl),
        Some(_) => None,
        None => {
            let dir = util::data_dir();
            let path = dir.join(Config::FILE);
            let data = std::fs::read_to_string(if path.exists() { path } else { dir.join("config.toml") });
            Some(data.map_or(system, |s| Config::parse(s.trim_start_matches('\u{feff}')).general.language.resolve(system)))
        }
    }
}

/// Use the same recognizer as a screen selection without interacting with the desktop or clipboard.
pub fn ocr_file(path: &str) -> Result<String, &'static str> {
    use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() }
        }
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| tr("Text recognition is unavailable. Check your Windows language packs."))?;
    let _apartment = Apartment;
    let mut pixels = image::load_for_editing(path).map_err(|_| tr("Could not open the image"))?;
    flatten_on_white(&mut pixels);
    recognize(&pixels)
}

pub(crate) fn flatten_on_white(pixels: &mut image::Pixels) {
    // WIC returns premultiplied BGRA. Composite transparent areas on white.
    for [b, g, r, a] in pixels.bgra.as_chunks_mut::<4>().0 {
        let white = 255 - *a;
        *b = b.saturating_add(white);
        *g = g.saturating_add(white);
        *r = r.saturating_add(white);
        *a = 255;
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
    fn ocr_accepts_a_single_image_with_an_optional_language() {
        for (tag, lang) in [("ru", Lang::Ru), ("en", Lang::En), ("pl", Lang::Pl)] {
            assert_eq!(ocr_language(&["Фото 1.png".into(), tag.into()], Lang::Auto), Some(lang));
        }
        assert_eq!(ocr_language(&[], Lang::Ru), None);
        assert_eq!(ocr_language(&[String::new()], Lang::En), None);
        assert_eq!(ocr_language(&["a.png".into(), "xx".into()], Lang::En), None);
        assert_eq!(ocr_language(&["a.png".into(), "ru".into(), "en".into()], Lang::En), None);
    }

    #[test]
    fn copy_only_complete_text_without_interpreting_it() {
        assert!(extracted(" \n".into(), "empty").is_err());
        assert!(extracted("A\0B".into(), "empty").is_err());
        for input in ["https://example.invalid/", "Строка 1\nСтрока 2", " abc "] {
            assert!(matches!(extracted(input.into(), "empty"), Ok(Some(Clip::Text(t))) if t == input));
        }
    }
}
