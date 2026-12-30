//! Record only after a visible action. This worker owns the encoder, audio
//! clients and stop window, and never redirects the user's sound devices.
mod controls;
mod diagnostic;
mod encode;
mod grab;
mod sound;
mod timeline;
mod trim;
pub use diagnostic::check;
use encode::{Encoder, Media};
use timeline::{Due, Timeline};

use smooth_core::i18n::russian;
use smooth_platform::{screen, util};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Condvar, Mutex,
    },
    time::{Duration, Instant, SystemTime},
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

static BUSY: AtomicBool = AtomicBool::new(false);
static EXITING: AtomicBool = AtomicBool::new(false);
static WRITING: Mutex<bool> = Mutex::new(false);
static FINISHED: Condvar = Condvar::new();
const SECOND: i64 = 10_000_000;
const SAMPLES: u32 = 48_000;

pub fn open_trim(path: &Path) -> Result<()> {
    if !path.is_file() {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    trim::open(&std::path::absolute(path)?)
}

fn caption(ru: &'static str, en: &'static str) -> &'static str {
    if russian() {
        ru
    } else {
        en
    }
}

pub fn busy() -> bool {
    BUSY.load(Ordering::Acquire)
}

/// Stop an active writer, but never wait on the area or sound chooser.
/// Leave time for taskbar restoration within the updater's 20-second handover.
pub fn shutdown() {
    EXITING.store(true, Ordering::Release);
    let writing = WRITING.lock().unwrap();
    drop(FINISHED.wait_timeout_while(writing, Duration::from_secs(12), |writing| *writing));
}

pub fn start() {
    if EXITING.load(Ordering::Acquire) || BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    let result = record();
    BUSY.store(false, Ordering::Release);
    if EXITING.load(Ordering::Acquire) {
        return;
    }
    if let Err(e) = result {
        let text = format!("{}\n{}", caption("Не удалось записать экран. Проверьте устройства звука и доступ к папке «Видео».", "Recording failed. Check your audio devices and access to Videos."), e);
        unsafe {
            let _ = MessageBoxW(None, &HSTRING::from(text), w!("Opal"), MB_ICONWARNING | MB_OK | MB_TOPMOST);
        }
    }
}

fn destination() -> Result<PathBuf> {
    let folder = unsafe { util::take(SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None)?) };
    let dir = PathBuf::from(folder).join("Opal");
    std::fs::create_dir_all(&dir)?;
    let time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis();
    Ok(dir.join(format!("Opal-{time}.mp4")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Options {
    audio: u8,
    fps: u32,
    quality: u8,
    mbps: u32,
    cursor: bool,
    clicks: bool,
    hardware: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { audio: 1, fps: 30, quality: 1, mbps: 10, cursor: true, clicks: false, hardware: true }
    }
}

impl Options {
    fn bitrate(self, width: u32, height: u32) -> u32 {
        // Bits per pixel per second at 30 fps. Motion needs additional
        // bandwidth at high frame rates, but adjacent frames are more alike.
        let density = match self.quality {
            0 => 2,
            2 => 8,
            3 => return self.mbps.clamp(1, 100) * 1_000_000,
            _ => 4,
        };
        let scale = match self.fps {
            20 => 8,
            60 => 15,
            120 => 25,
            _ => 10,
        };
        (width as u64 * height as u64 * density * scale / 10).clamp(density * 250_000, 100_000_000) as u32
    }
}

/// True only while we own a sink. Don't hold up shutdown for the saved-file
/// dialog. The regular updater also respects BUSY while the trimmer is open.
struct Writing;
impl Writing {
    fn start() -> Option<Self> {
        let mut writing = WRITING.lock().unwrap();
        if EXITING.load(Ordering::Acquire) {
            return None;
        }
        *writing = true;
        Some(Self)
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        *WRITING.lock().unwrap() = false;
        FINISHED.notify_all();
    }
}

fn record() -> Result<()> {
    let Some(mut area) = screen::select_rect()? else { return Ok(()) };
    let w = (area.right - area.left) & !1;
    let h = (area.bottom - area.top) & !1;
    if w < 32 || h < 32 {
        unsafe {
            let _ = MessageBoxW(None, &HSTRING::from(caption("Выделите область не меньше 32 × 32 пикселей.", "Choose an area at least 32 × 32 pixels.")), w!("Opal"), MB_OK | MB_TOPMOST);
        }
        return Ok(());
    }
    area.right = area.left + w;
    area.bottom = area.top + h;
    let Some(options) = controls::choose(w as u32, h as u32)? else { return Ok(()) };
    let Some(_writing) = Writing::start() else { return Ok(()) };
    let path = destination()?;
    let saved = capture(&path, area, options)?;
    drop(_writing);
    if saved && !EXITING.load(Ordering::Acquire) {
        match controls::finished(&path)? {
            controls::After::Open => util::reveal(&path.to_string_lossy()),
            controls::After::Trim => {
                if let Err(error) = trim::open(&path) {
                    let text = format!("{}\n{}", caption("Не удалось обрезать видео. Исходная запись сохранена.", "Could not trim the video. Your original recording is safe."), error);
                    unsafe {
                        let _ = MessageBoxW(None, &HSTRING::from(text), w!("Opal"), MB_ICONWARNING | MB_OK | MB_TOPMOST);
                    }
                    util::reveal(&path.to_string_lossy());
                }
            }
            controls::After::Done => {}
        }
    }
    Ok(())
}

fn capture(path: &Path, area: RECT, options: Options) -> Result<bool> {
    use controls::Command;
    let _media = Media::new()?;
    let w = (area.right - area.left) as u32;
    let h = (area.bottom - area.top) as u32;
    let mut grab = grab::Grab::new(area, options.cursor, options.clicks)?;
    drop(std::fs::File::create_new(path)?);
    let mut wrote = false;
    let result = (|| -> Result<()> {
        let encoder = Encoder::new(path, w, h, options)?;
        let mut bar = controls::Stop::new(encoder.gpu, options.fps)?;
        let mut audio = if options.audio > 1 { Some(sound::Sound::start(options.audio == 3)?) } else { None };
        let mut clock = Timeline::new(Instant::now(), options.fps);
        let recording = (|| -> Result<()> {
            while !EXITING.load(Ordering::Acquire) {
                match bar.poll(clock.elapsed(Instant::now()), clock.paused())? {
                    Command::Stop => break,
                    Command::Pause if !clock.paused() => {
                        clock.pause(Instant::now());
                        if let Some(audio) = &mut audio {
                            audio.pause()?;
                        }
                    }
                    Command::Resume if clock.paused() => {
                        if let Some(audio) = &mut audio {
                            audio.resume()?;
                        }
                        grab.reset_clicks();
                        clock.resume(Instant::now());
                    }
                    _ => {}
                }
                match clock.due(Instant::now()) {
                    Due::Interrupted => break,
                    Due::Wait(delay) => std::thread::sleep(delay),
                    Due::Frame(frame) => {
                        let pixels = grab.frame()?;
                        let pcm = match &mut audio {
                            Some(a) => a.pull(frame.samples)?,
                            None => Vec::new(),
                        };
                        encoder.frame(pixels, &pcm, frame.at, frame.duration)?;
                        wrote = true;
                    }
                }
            }
            Ok(())
        })();
        drop(audio);
        drop(bar);
        let finish = encoder.finish();
        recording?;
        if wrote {
            finish?;
        }
        Ok(())
    })();
    // Retain recoverable footage on a device error, discard empty outputs
    // including files created before the microphone or controls failed.
    if !wrote {
        let _ = std::fs::remove_file(path);
    }
    result.map(|()| wrote)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::*;
    #[test]
    fn quality_presets_scale_and_manual_bitrate_is_exact() {
        let opts = Options::default();
        let rate = |quality, fps| Options { quality, fps, ..opts }.bitrate(1920, 1080);
        assert_eq!(opts.audio, 1);
        assert!(rate(0, 30) < rate(1, 30) && rate(1, 30) < rate(2, 30));
        assert!(rate(1, 20) < rate(1, 60) && rate(1, 60) < rate(1, 120));
        assert_eq!(rate(3, 120), 10_000_000);
        assert_eq!(Options { quality: 3, mbps: 101, ..opts }.bitrate(1280, 720), 100_000_000);
        assert_eq!(Options { quality: 2, fps: 120, ..opts }.bitrate(8192, 8192), 100_000_000);
    }

    #[test]
    fn encodes_synthetic_frames_with_and_without_audio() -> Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        }
        let result = (|| -> Result<()> {
            let _media = Media::new()?;
            for audio in [false, true] {
                let file = std::env::temp_dir().join(format!("Opal-recording-test-{}-{audio}.mp4", std::process::id()));
                // Match the reserved output file used by the recording session.
                drop(std::fs::File::create_new(&file)?);
                let run = (|| -> Result<()> {
                    let options = Options { audio: if audio { 2 } else { 1 }, fps: 20, hardware: false, ..Default::default() };
                    let enc = Encoder::new(&file, 320, 180, options)?;
                    assert!(!enc.gpu);
                    for n in 0..10 {
                        let mut pixels = vec![0; 320 * 180 * 4];
                        for p in pixels[..320 * 90 * 4].as_chunks_mut::<4>().0 {
                            *p = [10, n * 15, 240, 255];
                        }
                        enc.frame(&pixels, &vec![0; 4800], n as i64 * 500000, 500000)?;
                    }
                    enc.finish()?;
                    let data = std::fs::read(&file)?;
                    assert!(data.windows(4).any(|w| w == b"moov"));
                    assert!(data.windows(4).any(|w| w == b"avc1"));
                    assert_eq!(data.windows(4).any(|w| w == b"mp4a"), audio);
                    Ok(())
                })();
                let _ = std::fs::remove_file(file);
                run?;
            }
            Ok(())
        })();
        unsafe {
            CoUninitialize();
        }
        result
    }
}
