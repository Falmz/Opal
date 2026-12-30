//! Trim an Opal recording locally. The UI and the diagnostic export share
//! the same renderer. No user files are ever passed to a third-party process.
mod window;

use super::EXITING;
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use windows::{
    core::*,
    Foundation::TimeSpan,
    Graphics::Imaging::{BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode, ExifOrientationMode},
    Media::{
        Editing::{MediaClip, MediaComposition, MediaTrimmingPreference, VideoFramePrecision},
        MediaProperties::MediaEncodingProfile,
        Transcoding::TranscodeFailureReason,
    },
    Storage::{CreationCollisionOption, NameCollisionOption, StorageDeleteOption, StorageFile, StorageFolder},
    Win32::{
        Foundation::*,
        System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    },
};

pub(super) fn open(path: &Path) -> Result<()> {
    window::open(path)
}

fn mta<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() };
        }
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let _apartment = Apartment;
    f()
}

fn invalid() -> Error {
    Error::from_hresult(E_INVALIDARG)
}

fn stopped(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Acquire) || EXITING.load(Ordering::Acquire)
}

/// Milliseconds, exclusive right boundary. Never block an STA on WinRT.
pub(super) fn export(path: &Path, start_ms: u64, end_ms: u64) -> Result<PathBuf> {
    thread::scope(|scope| {
        thread::Builder::new()
            .name("Opal trim".into())
            .spawn_scoped(scope, || mta(|| Movie::load(path)?.save(path, [start_ms, end_ms], &AtomicBool::new(false))))?
            .join()
            .map_err(|_| Error::from_hresult(E_FAIL))?
    })
}

const TICKS_MS: i64 = 10_000;

fn duration_ms(ticks: i64) -> u64 {
    (ticks.max(0) as u64).div_ceil(TICKS_MS as u64)
}

fn trims(ticks: i64, [start, end]: [u64; 2]) -> Result<(TimeSpan, TimeSpan)> {
    let duration = duration_ms(ticks);
    if start >= end || end > duration {
        return Err(invalid());
    }
    // The rounded right edge means "keep through the last frame".
    let tail = if end == duration { 0 } else { ticks - end as i64 * TICKS_MS };
    Ok((TimeSpan { Duration: start as i64 * TICKS_MS }, TimeSpan { Duration: tail }))
}

struct Frame {
    width: i32,
    height: i32,
    pixels: Vec<u8>,
}

struct Movie {
    file: StorageFile,
    clip: MediaClip,
    preview: MediaComposition,
    ticks: i64,
    frame_ms: u64,
}

impl Movie {
    fn load(path: &Path) -> Result<Self> {
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
        let clip = MediaClip::CreateFromFileAsync(&file)?.join()?;
        let ticks = clip.OriginalDuration()?.Duration;
        if ticks <= 0 {
            return Err(invalid());
        }
        let rate = clip.GetVideoEncodingProperties()?.FrameRate()?;
        let frame_ms = (rate.Denominator()? as u64 * 1000).div_ceil(rate.Numerator()?.max(1) as u64).clamp(1, 1000);
        let preview = MediaComposition::new()?;
        preview.Clips()?.Append(&clip)?;
        Ok(Self { file, clip, preview, ticks, frame_ms })
    }

    fn sample(&self, ms: u64, width: i32, height: i32) -> Result<Frame> {
        let video = self.clip.GetVideoEncodingProperties()?;
        let (w, h) = (video.Width()?.max(1) as f64, video.Height()?.max(1) as f64);
        let scale = (width as f64 / w).min(height as f64 / h);
        let (w, h) = ((w * scale).round() as i32, (h * scale).round() as i32);
        let at = TimeSpan { Duration: (ms as i64 * TICKS_MS).min(self.ticks - 1) };
        let stream = self.preview.GetThumbnailAsync(at, w.max(1), h.max(1), VideoFramePrecision::NearestFrame)?.join()?;
        let bitmap = BitmapDecoder::CreateAsync(&stream)?.join()?;
        let (width, height) = (bitmap.PixelWidth()? as i32, bitmap.PixelHeight()? as i32);
        let data = bitmap
            .GetPixelDataTransformedAsync(
                BitmapPixelFormat::Bgra8,
                BitmapAlphaMode::Ignore,
                &BitmapTransform::new()?,
                ExifOrientationMode::IgnoreExifOrientation,
                ColorManagementMode::DoNotColorManage,
            )?
            .join()?
            .DetachPixelData()?;
        if width <= 0 || height <= 0 || data.len() != width as usize * height as usize * 4 {
            return Err(invalid());
        }
        Ok(Frame { width, height, pixels: data.to_vec() })
    }

    fn save(&self, path: &Path, range: [u64; 2], cancel: &AtomicBool) -> Result<PathBuf> {
        let (head, mut tail) = trims(self.ticks, range)?;
        // RenderToFile can include the frame at the exclusive end (e.g. a
        // 1/120000 s extra sample at 120 Hz). Stay just inside the interval,
        // below the 1 ms precision of the controls. Preserve an uncut end.
        if tail.Duration > 0 {
            tail.Duration += TICKS_MS / 10;
        }
        let clip = self.clip.Clone()?;
        clip.SetTrimTimeFromStart(head)?;
        clip.SetTrimTimeFromEnd(tail)?;
        let composition = MediaComposition::new()?;
        composition.Clips()?.Append(&clip)?;
        // Keep the recorder's H.264 size, frame rate and optional AAC track.
        // Default media composition profiles can silently resize a recording.
        let profile = MediaEncodingProfile::CreateFromFileAsync(&self.file)?.join()?;
        let folder = StorageFolder::GetFolderFromPathAsync(&HSTRING::from(path.parent().ok_or_else(invalid)?.as_os_str()))?.join()?;
        let stem = path.file_stem().ok_or_else(invalid)?.to_string_lossy();
        let output = folder.CreateFileAsync(&HSTRING::from(format!("{stem}-partial.mp4")), CreationCollisionOption::GenerateUniqueName)?.join()?;
        let render = || -> Result<()> {
            let task = composition.RenderToFileWithProfileAsync(&output, MediaTrimmingPreference::Precise, &profile)?;
            // AsyncStatus::Started. Cancel on shutdown or explicit user request.
            while task.Status()?.0 == 0 {
                if stopped(cancel) {
                    let _ = task.Cancel();
                    break;
                }
                thread::sleep(Duration::from_millis(40));
            }
            let reason = task.join()?;
            if reason != TranscodeFailureReason::None || stopped(cancel) {
                return Err(Error::new(E_FAIL, format!("MP4 ({})", reason.0)));
            }
            output.RenameAsync(&HSTRING::from(format!("{stem}-trim.mp4")), NameCollisionOption::GenerateUniqueName)?.join()
        };
        if let Err(error) = render() {
            let _ = output.DeleteAsync(StorageDeleteOption::PermanentDelete).and_then(|task| task.join());
            return Err(error);
        }
        Ok(PathBuf::from(output.Path()?.to_os_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_the_first_and_last_frames_of_a_recording() -> Result<()> {
        use super::super::{Encoder, Media, Options};
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        mta(|| {
            let _media = Media::new()?;
            let path = std::env::temp_dir().join(format!("Opal-trim-preview-{}.mp4", std::process::id()));
            drop(std::fs::File::create_new(&path)?);
            let file = Temp(path);
            let encoder = Encoder::new(&file.0, 320, 180, Options { fps: 20, hardware: false, ..Default::default() })?;
            for i in 0..10 {
                let frame = vec![if i < 5 { 0 } else { 255 }; 320 * 180 * 4];
                encoder.frame(&frame, &[], i * 500_000, 500_000)?;
            }
            encoder.finish()?;
            let movie = Movie::load(&file.0)?;
            let start = movie.sample(0, 160, 90)?;
            let end = movie.sample(duration_ms(movie.ticks) - movie.frame_ms, 160, 90)?;
            assert!(start.pixels[0] < 50 && end.pixels[0] > 200);
            Ok(())
        })
    }

    #[test]
    fn keeps_the_fractional_last_frame_and_trims_both_ends() -> Result<()> {
        let ticks = 1_234 * TICKS_MS + 3;
        assert_eq!(duration_ms(ticks), 1235);
        let (a, b) = trims(ticks, [123, 777])?;
        assert_eq!(a.Duration, 123 * TICKS_MS);
        assert_eq!(b.Duration, 457 * TICKS_MS + 3);
        assert_eq!(trims(ticks, [0, 1235])?.1.Duration, 0);
        Ok(())
    }

    #[test]
    fn refuses_empty_reversed_and_out_of_bounds_ranges() {
        for range in [[1, 1], [2, 1], [0, 101], [0, u64::MAX]] {
            assert!(trims(100 * TICKS_MS, range).is_err());
        }
    }
}
