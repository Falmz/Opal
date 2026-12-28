//! Record only after a visible action. This worker owns the encoder, audio
//! clients and stop window, and never redirects the user's sound devices.
mod controls;
mod sound;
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
        Media::MediaFoundation::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

static BUSY: AtomicBool = AtomicBool::new(false);
static EXITING: AtomicBool = AtomicBool::new(false);
static WRITING: Mutex<bool> = Mutex::new(false);
static FINISHED: Condvar = Condvar::new();
const FPS: u32 = 20;
const SECOND: i64 = 10_000_000;
const SAMPLES: u32 = 48_000;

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
    *WRITING.lock().unwrap() = false;
    FINISHED.notify_all();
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

struct Media;
impl Media {
    fn new() -> Result<Self> {
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        }
        Ok(Self)
    }
}
impl Drop for Media {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}

struct Encoder {
    writer: IMFSinkWriter,
    video: u32,
    audio: Option<u32>,
    bytes: usize,
}

fn pair(a: u32, b: u32) -> u64 {
    ((a as u64) << 32) | b as u64
}
impl Encoder {
    fn new(path: &Path, w: u32, h: u32, sound: bool) -> Result<Self> {
        if w < 32 || h < 32 || !w.is_multiple_of(2) || !h.is_multiple_of(2) || w > 8192 || h > 8192 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        unsafe {
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, None)?;
            let video_type = |format: &GUID| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, format)?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, pair(FPS, 1))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
                Ok(t)
            };
            let target = video_type(&MFVideoFormat_H264)?;
            target.SetUINT32(&MF_MT_AVG_BITRATE, (w * h * 3).clamp(900000, 18000000))?;
            let video = writer.AddStream(&target)?;
            let source = video_type(&MFVideoFormat_RGB32)?;
            source.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?;
            writer.SetInputMediaType(video, &source, None)?;
            let audio = if sound {
                let audio_type = |format: &GUID, rate: u32| -> Result<IMFMediaType> {
                    let t = MFCreateMediaType()?;
                    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                    t.SetGUID(&MF_MT_SUBTYPE, format)?;
                    t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                    t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                    t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLES)?;
                    t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate)?;
                    Ok(t)
                };
                let aac = audio_type(&MFAudioFormat_AAC, 16000)?;
                let track = writer.AddStream(&aac)?;
                let pcm = audio_type(&MFAudioFormat_PCM, SAMPLES * 4)?;
                pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
                writer.SetInputMediaType(track, &pcm, None)?;
                Some(track)
            } else {
                None
            };
            writer.BeginWriting()?;
            Ok(Self { writer, video, audio, bytes: (w * h * 4) as usize })
        }
    }
    fn write(&self, id: u32, data: &[u8], at: i64, duration: i64) -> Result<()> {
        unsafe {
            let buffer = MFCreateMemoryBuffer(data.len() as u32)?;
            let mut start = std::ptr::null_mut();
            buffer.Lock(&mut start, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), start, data.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(data.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(at)?;
            sample.SetSampleDuration(duration)?;
            self.writer.WriteSample(id, &sample)
        }
    }
    fn frame(&self, pixels: &[u8], pcm: &[i16], at: i64, duration: i64) -> Result<()> {
        if self.bytes != pixels.len() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        self.write(self.video, pixels, at, duration)?;
        if let Some(id) = self.audio {
            // Win32 PCM is little-endian interleaved stereo.
            let bytes = unsafe { std::slice::from_raw_parts(pcm.as_ptr().cast::<u8>(), std::mem::size_of_val(pcm)) };
            self.write(id, bytes, at, duration)?;
        }
        Ok(())
    }
    fn finish(self) -> Result<()> {
        unsafe { self.writer.Finalize() }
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
    let Some(mode) = controls::choose()? else { return Ok(()) };
    let _media = Media::new()?;
    let mut bar = controls::Stop::new()?;
    let mut audio = if mode > 1 { Some(sound::Sound::start(mode == 3)?) } else { None };
    {
        let mut writing = WRITING.lock().unwrap();
        if EXITING.load(Ordering::Acquire) {
            return Ok(());
        }
        *writing = true;
    }
    let path = destination()?;
    // Reserve the name before creating the sink. Only remove a file we own.
    drop(std::fs::File::create_new(&path)?);
    let encoder = Encoder::new(&path, w as u32, h as u32, audio.is_some()).inspect_err(|_| {
        let _ = std::fs::remove_file(&path);
    })?;
    let start = Instant::now();
    let frame = SECOND / FPS as i64;
    let mut tick = 0;
    let recording = (|| -> Result<()> {
        loop {
            if EXITING.load(Ordering::Acquire) || bar.stop(start.elapsed())? {
                break;
            }
            let elapsed = (start.elapsed().as_nanos() / 100) as i64;
            if elapsed < tick * frame {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let next = (elapsed / frame + 1).max(tick + 1);
            let n = (next - tick) * (SAMPLES / FPS) as i64;
            // Never allocate a backlog after sleep or a desktop switch.
            if n > 2 * SAMPLES as i64 {
                break;
            }
            let pixels = screen::capture(area)?;
            let pcm = match &mut audio {
                Some(a) => a.pull(n as usize)?,
                None => Vec::new(),
            };
            encoder.frame(&pixels.bgra, &pcm, tick * frame, (next - tick) * frame)?;
            tick = next;
        }
        Ok(())
    })();
    drop(audio);
    drop(bar);
    let finish = encoder.finish();
    if tick == 0 {
        let _ = std::fs::remove_file(&path);
    }
    recording?;
    finish?;
    if tick > 0 && !EXITING.load(Ordering::Acquire) {
        util::reveal(&path.to_string_lossy());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::*;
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
                    let enc = Encoder::new(&file, 320, 180, audio)?;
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
