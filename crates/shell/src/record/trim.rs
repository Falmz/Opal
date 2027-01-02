//! Trim an Opal recording locally. The UI and the diagnostic export share
//! the same renderer. No user files are ever passed to a third-party process.
mod copy;
mod window;

use super::EXITING;
use copy::Export;
use smooth_core::video::FrameRate;
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};
use windows::{
    core::*,
    Foundation::TimeSpan,
    Graphics::Imaging::{BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode, ExifOrientationMode},
    Media::{
        Editing::{MediaClip, MediaComposition, MediaTrimmingPreference, VideoFramePrecision},
        MediaProperties::{H264ProfileIds, MediaEncodingProfile},
        Transcoding::TranscodeFailureReason,
    },
    Storage::StorageFile,
    Win32::{
        Foundation::*,
        Media::MediaFoundation::{MF_E_INVALIDMEDIATYPE, MF_E_TOPO_CODEC_NOT_FOUND},
        System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    },
};
use windows_future::{AsyncOperationProgressHandler, AsyncOperationWithProgressCompletedHandler, AsyncStatus};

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
            .spawn_scoped(scope, || mta(|| Movie::load(path)?.save(path, [start_ms, end_ms], &Arc::default())))?
            .join()
            .map_err(|_| Error::from_hresult(E_FAIL))?
    })
}

const TICKS_MS: i64 = 10_000;

fn duration_ms(ticks: i64) -> u64 {
    (ticks.max(0) as u64).div_ceil(TICKS_MS as u64)
}

fn trims(ticks: i64, rate: FrameRate, [start, end]: [u64; 2]) -> Result<(TimeSpan, TimeSpan)> {
    let duration = duration_ms(ticks);
    if start >= end || end > duration {
        return Err(invalid());
    }
    // The rounded right edge means "keep through the last frame".
    let head = rate.ticks(start);
    let end = if end >= rate.end_ms(ticks) { ticks } else { rate.ticks(end).min(ticks) };
    if head >= end {
        return Err(invalid());
    }
    Ok((TimeSpan { Duration: head }, TimeSpan { Duration: ticks - end }))
}

fn render_trims(container: i64, ticks: i64, rate: FrameRate, range: [u64; 2]) -> Result<(TimeSpan, TimeSpan)> {
    if container < ticks {
        return Err(invalid());
    }
    let (head, mut tail) = trims(ticks, rate, range)?;
    // WinRT measures the tail from the end of the entire container.
    tail.Duration += container - ticks;
    // RenderToFile can include a tiny sample at the exclusive end. Stay
    // 0.1 ms inside the interval without erasing a short final fragment.
    if tail.Duration > 0 {
        let selected = container - tail.Duration - head.Duration;
        tail.Duration += (TICKS_MS / 10).min(selected - 1);
    }
    Ok((head, tail))
}

struct Frame {
    width: i32,
    height: i32,
    pixels: Vec<u8>,
}

// Limit the thumbnail only. Even at 500% DPI the controls are 1580 x 890.
// Check both the requested size and the decoder's actual size before asking
// for BGRA pixels. A decoder may round the dimensions.
fn preview_bytes(width: i32, height: i32) -> Result<usize> {
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) || width * height > 4 * 1024 * 1024 {
        return Err(invalid());
    }
    Ok(width as usize * height as usize * 4)
}

impl Frame {
    fn from_bgra(width: i32, height: i32, data: &[u8]) -> Result<Self> {
        if data.len() != preview_bytes(width, height)? {
            return Err(invalid());
        }
        // Clear alpha during the worker's copy. Otherwise the static control
        // creates another alpha-blended DIB on the UI thread.
        let pixels = data.as_chunks::<4>().0.iter().map(|&[b, g, r, _]| [b, g, r, 0]).collect::<Vec<_>>().into_flattened();
        Ok(Self { width, height, pixels })
    }
}

struct Movie {
    file: StorageFile,
    clip: MediaClip,
    preview: MediaComposition,
    ticks: i64,
    rate: FrameRate,
    size: [u32; 2],
    container_ticks: i64,
}

// A final AAC packet can outlast the last video frame. Only adjust
// the editor for a confirmed, short overhang in an AAC recording.
fn video_duration(path: &Path, clip: &MediaClip, duration: i64) -> Result<i64> {
    let tracks = clip.EmbeddedAudioTracks()?;
    if tracks.Size()? != 1 {
        return Ok(duration);
    }
    let audio = tracks.GetAt(0)?.GetAudioEncodingProperties()?;
    if !audio.Subtype()?.to_string().eq_ignore_ascii_case("AAC") || audio.SampleRate()? != super::SAMPLES {
        return Ok(duration);
    }
    let end = super::reader::video_end(path, duration)?;
    let limit = 1024 * super::SECOND / i64::from(super::SAMPLES) + TICKS_MS / 2;
    Ok(if end > 0 && (1..=limit).contains(&(duration - end)) { end } else { duration })
}

impl Movie {
    fn load(path: &Path) -> Result<Self> {
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
        let clip = MediaClip::CreateFromFileAsync(&file)?.join()?;
        let container_ticks = clip.OriginalDuration()?.Duration;
        if container_ticks <= 0 {
            return Err(invalid());
        }
        let ticks = video_duration(path, &clip, container_ticks).unwrap_or(container_ticks);
        let video = clip.GetVideoEncodingProperties()?;
        let size = [video.Width()?, video.Height()?];
        let rate = video.FrameRate()?;
        let rate = FrameRate::new(rate.Numerator()?, rate.Denominator()?);
        let preview = MediaComposition::new()?;
        preview.Clips()?.Append(&clip)?;
        Ok(Self { file, clip, preview, ticks, rate, size, container_ticks })
    }

    fn sample(&self, ms: u64, width: i32, height: i32) -> Result<Frame> {
        if width <= 0 || height <= 0 || self.size.contains(&0) {
            return Err(invalid());
        }
        let [w, h] = self.size.map(f64::from);
        let scale = (width as f64 / w).min(height as f64 / h);
        let (w, h) = (((w * scale).round() as i32).max(1), ((h * scale).round() as i32).max(1));
        preview_bytes(w, h)?;
        let at = TimeSpan { Duration: self.rate.ticks(ms).min(self.ticks - 1) };
        let stream = self.preview.GetThumbnailAsync(at, w, h, VideoFramePrecision::NearestFrame)?.join()?;
        let bitmap = BitmapDecoder::CreateAsync(&stream)?.join()?;
        let (width, height) = (bitmap.PixelWidth()? as i32, bitmap.PixelHeight()? as i32);
        preview_bytes(width, height)?;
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
        Frame::from_bgra(width, height, &data)
    }

    fn save(&self, path: &Path, range: [u64; 2], job: &Arc<Export>) -> Result<PathBuf> {
        job.check()?;
        let (head, tail) = render_trims(self.container_ticks, self.ticks, self.rate, range)?;
        let clip = self.clip.Clone()?;
        clip.SetTrimTimeFromStart(head)?;
        clip.SetTrimTimeFromEnd(tail)?;
        let composition = MediaComposition::new()?;
        composition.Clips()?.Append(&clip)?;
        // Keep the recorder's H.264 size, frame rate and optional AAC track.
        // Default media composition profiles can silently resize a recording.
        let profile = MediaEncodingProfile::CreateFromFileAsync(&self.file)?.join()?;
        // The default H.264 export can introduce a frame of reordering delay.
        // Keep a baseline recording free of B-frames when reopening the copy.
        let video = profile.Video()?;
        if video.Subtype()?.to_string().eq_ignore_ascii_case("H264") {
            let baseline = H264ProfileIds::Baseline()?;
            if self.clip.GetVideoEncodingProperties()?.ProfileId()? == baseline {
                video.SetProfileId(baseline)?;
            }
        }
        job.write_copy(path, |output| {
            let task = composition.RenderToFileWithProfileAsync(output, MediaTrimmingPreference::Precise, &profile)?;
            wait_for_export(&task, job)
        })
    }
}

fn wait_for_export(task: &windows_future::IAsyncOperationWithProgress<TranscodeFailureReason, f64>, job: &Arc<Export>) -> Result<()> {
    let progress = Arc::downgrade(job);
    let _ = task.SetProgress(&AsyncOperationProgressHandler::<TranscodeFailureReason, f64>::new(move |_, percent| {
        if progress.upgrade().is_some_and(|job| job.advance(*percent)) {
            super::ActiveWindow::wake();
        }
        Ok(())
    }));
    let finished = Arc::clone(job);
    let completed = AsyncOperationWithProgressCompletedHandler::<TranscodeFailureReason, f64>::new(move |_, _| {
        finished.finish_render();
        Ok(())
    });
    if task.SetCompleted(&completed).is_ok() {
        job.wait_for_render(|| {
            let _ = task.Cancel();
        });
    } else {
        // A failed registration must not leave the renderer writing
        // while write_copy removes the temporary file.
        let mut cancelling = false;
        while task.Status()? == AsyncStatus::Started {
            if !cancelling && job.cancelled() {
                let _ = task.Cancel();
                cancelling = true;
            }
            thread::sleep(Duration::from_millis(40));
        }
    }
    match task.GetResults()? {
        TranscodeFailureReason::None => Ok(()),
        TranscodeFailureReason::CodecNotFound => Err(Error::from_hresult(MF_E_TOPO_CODEC_NOT_FOUND)),
        TranscodeFailureReason::InvalidProfile => Err(Error::from_hresult(MF_E_INVALIDMEDIATYPE)),
        reason => Err(Error::new(E_FAIL, format!("MP4 ({})", reason.0))),
    }
}

#[cfg(test)]
mod tests {
    use super::super::diagnostic::Temp;
    use super::*;

    #[test]
    fn preview_checks_dimensions_and_exact_bgra_length_before_display() -> Result<()> {
        for (w, h) in [(0, 1), (1, -1), (i32::MIN, 1), (i32::MAX, i32::MAX), (4097, 1), (4096, 1025)] {
            assert!(preview_bytes(w, h).is_err());
        }
        assert_eq!(preview_bytes(1580, 890)?, 1580 * 890 * 4);
        for len in [0, 7, 9, 12] {
            assert!(Frame::from_bgra(2, 1, &vec![0; len]).is_err());
        }
        let frame = Frame::from_bgra(2, 1, &[10, 20, 30, 255, 40, 50, 60, 127])?;
        assert_eq!(frame.pixels, [10, 20, 30, 0, 40, 50, 60, 0]);
        Ok(())
    }

    #[test]
    fn end_adjustment_never_erases_a_short_selection_or_overflows() -> Result<()> {
        let rate = FrameRate::new(30, 1);
        assert!(render_trims(1, 2, rate, [0, 1]).is_err());
        assert_eq!(render_trims(1, 1, rate, [0, 1])?.1.Duration, 0);
        assert_eq!(render_trims(i64::MAX, 1, rate, [0, 1])?.1.Duration, i64::MAX - 1);
        let (head, tail) = render_trims(2 * TICKS_MS, TICKS_MS + 2, rate, [1, 2])?;
        assert_eq!(head.Duration + tail.Duration, 2 * TICKS_MS - 1);
        Ok(())
    }

    #[test]
    fn aac_padding_does_not_add_frames_to_the_editor_or_the_copy() -> Result<()> {
        use super::super::{diagnostic, AudioTimeline, Media, Options, SAMPLES, SECOND};
        mta(|| {
            let _media = Media::new()?;
            let path = std::env::temp_dir().join(format!("Opal-trim-audio-{}.mp4", std::process::id()));
            let (file, mut encoder) = Temp::recording(path, Options { fps: 120, audio: 2, hardware: false, ..Default::default() })?;
            let mut audio = AudioTimeline::default();
            let mut pixels = vec![0; 320 * 180 * 4];
            for i in 0..60 {
                pixels.fill(if i == 59 { 240 } else { 40 });
                let at = i * SECOND / 120;
                encoder.video(&pixels, at, (i + 1) * SECOND / 120 - at)?;
                audio.add_video((SAMPLES / 120) as usize);
                let block = audio.cut(Duration::from_secs(1)).unwrap();
                encoder.audio(block, &vec![0; block.frames * 2])?;
            }
            encoder.finish()?;
            let movie = Movie::load(&file.0)?;
            let duration = movie.rate.end_ms(movie.ticks);
            let last = movie.rate.adjacent(duration, false);
            assert_eq!(duration, 500);
            assert_eq!(last, 492);
            assert!(movie.sample(last, 160, 90)?.pixels[0] > 190);
            let copy = Temp(movie.save(&file.0, [0, last], &Arc::default())?);
            assert_eq!(diagnostic::video_frames(&copy.0)?, 59);
            assert!(diagnostic::audio_end(&copy.0)?.is_some());
            let result = Movie::load(&copy.0)?;
            assert_eq!(result.rate.end_ms(result.ticks), last);
            assert!(result.sample(result.rate.adjacent(last, false), 160, 90)?.pixels[0] < 90);
            let full = Temp(movie.save(&file.0, [0, duration], &Arc::default())?);
            assert_eq!(diagnostic::video_frames(&full.0)?, 60);
            assert!(diagnostic::audio_end(&full.0)?.is_some());
            assert!(Movie::load(&full.0)?.sample(last, 160, 90)?.pixels[0] > 190);
            let single = Temp(movie.save(&file.0, [last, duration], &Arc::default())?);
            assert_eq!(diagnostic::video_frames(&single.0)?, 1);
            assert!(Movie::load(&single.0)?.sample(0, 160, 90)?.pixels[0] > 190);
            Ok(())
        })
    }

    #[test]
    fn a_cancelled_export_can_retry_at_120_fps_without_touching_existing_files() -> Result<()> {
        use super::super::{Media, Options, SECOND};
        mta(|| {
            let _media = Media::new()?;
            let base = format!("Opal-trim-retry-{}", std::process::id());
            let path = |suffix: &str| std::env::temp_dir().join(format!("{base}{suffix}.mp4"));
            let partial = Temp::create(path("-partial"))?;
            let previous = Temp::create(path("-trim"))?;
            for file in [&partial, &previous] {
                std::fs::write(&file.0, b"preserve")?;
            }
            let (source, mut encoder) = Temp::recording(path(""), Options { fps: 120, hardware: false, ..Default::default() })?;
            let mut pixels = vec![0; 320 * 180 * 4];
            for i in 0..120 {
                // Black on the unwanted edges, bright on the two expected
                // boundaries and grey elsewhere. A shifted 118-frame result
                // would pass a count-only check.
                pixels.fill(match i {
                    0 | 119 => 0,
                    1 | 118 => 240,
                    _ => 86,
                });
                let at = i * SECOND / 120;
                encoder.video(&pixels, at, (i + 1) * SECOND / 120 - at)?;
            }
            encoder.finish()?;
            let original = std::fs::read(&source.0)?;
            let movie = Movie::load(&source.0)?;
            let rate = movie.rate;
            let range = [rate.adjacent(0, true), rate.adjacent(1000, false)];
            assert_eq!(range, [8, 992]);
            let check_edges = |movie: &Movie, start, end| -> Result<()> {
                let first = movie.sample(start, 160, 90)?.pixels[0];
                let last = movie.sample(movie.rate.adjacent(end, false), 160, 90)?.pixels[0];
                assert!(first > 190 && last > 190, "expected bright edges at {start}..{end}, got {first} and {last}");
                Ok(())
            };
            check_edges(&movie, range[0], range[1])?;
            let cancelled = Arc::<Export>::default();
            assert!(cancelled.cancel());
            assert_eq!(movie.save(&source.0, range, &cancelled).unwrap_err().code(), E_ABORT);
            // Cancel after WinRT has accepted the destination. Even if the
            // renderer finishes first, the cancelled job must not commit.
            let running = Arc::<Export>::default();
            let profile = MediaEncodingProfile::CreateFromFileAsync(&movie.file)?.join()?;
            let mut in_flight = None;
            let result = running.write_copy(&source.0, |output| {
                in_flight = Some(PathBuf::from(output.Path()?.to_os_string()));
                let task = movie.preview.RenderToFileWithProfileAsync(output, MediaTrimmingPreference::Precise, &profile)?;
                assert!(running.cancel());
                let rendered = wait_for_export(&task, &running);
                assert_ne!(task.Status()?, AsyncStatus::Started);
                rendered
            });
            assert_eq!(result.unwrap_err().code(), E_ABORT);
            assert!(!in_flight.unwrap().try_exists()?);
            let retry = Arc::<Export>::default();
            let copy = Temp(movie.save(&source.0, range, &retry)?);
            assert!(!retry.cancel());
            assert_ne!(copy.0, previous.0);
            assert_eq!(std::fs::read(&source.0)?, original);
            for file in [&partial, &previous] {
                assert_eq!(std::fs::read(&file.0)?, b"preserve");
            }
            let result = Movie::load(&copy.0)?;
            assert_eq!(super::super::diagnostic::video_frames(&copy.0)?, 118);
            assert!((result.ticks - 118 * SECOND / 120).abs() <= TICKS_MS);
            check_edges(&result, 0, result.rate.end_ms(result.ticks))?;
            Ok(())
        })
    }

    #[test]
    fn previews_the_first_and_last_frames_of_a_recording() -> Result<()> {
        use super::super::{grab::Highlights, Media, Options};
        mta(|| {
            let _media = Media::new()?;
            let path = std::env::temp_dir().join(format!("Opal-trim-preview-{}.mp4", std::process::id()));
            let (file, mut encoder) = Temp::recording(path, Options { fps: 20, hardware: false, ..Default::default() })?;
            let area = RECT { left: 0, top: 0, right: 320, bottom: 180 };
            let mut highlights = Highlights::default();
            for i in 0..10 {
                let mut frame = vec![if i < 5 { 0 } else { 255 }; 320 * 180 * 4];
                if i == 1 {
                    for time in [10, 35] {
                        highlights.press(POINT { x: 160, y: 90 }, area, time, false);
                    }
                }
                highlights.render(&mut frame, 320, 180, i as u32 * 50);
                encoder.video(&frame, i * 500_000, 500_000)?;
            }
            encoder.finish()?;
            let movie = Movie::load(&file.0)?;
            let start = movie.sample(0, 160, 90)?;
            let end = movie.sample(movie.rate.adjacent(movie.rate.end_ms(movie.ticks), false), 160, 90)?;
            assert!(start.pixels[0] < 50 && end.pixels[0] > 200);
            // Verify the two rings survive H.264 and preview decoding.
            let second = movie.sample(50, 320, 180)?;
            assert_eq!((second.width, second.height), (320, 180));
            let row = &second.pixels[(90 * 320 + 160) * 4..91 * 320 * 4];
            let rings = row.as_chunks::<4>().0.windows(2).filter(|w| w[0][1] < 80 && w[1][1] >= 80).count();
            assert_eq!(rings, 2);
            Ok(())
        })
    }

    #[test]
    fn keeps_the_fractional_last_frame_and_trims_both_ends() -> Result<()> {
        let ticks = 1_234 * TICKS_MS + 3;
        assert_eq!(duration_ms(ticks), 1235);
        let rate = FrameRate::new(20, 1);
        let (a, b) = trims(ticks, rate, [123, 777])?;
        assert_eq!(a.Duration, 123 * TICKS_MS);
        assert_eq!(b.Duration, 457 * TICKS_MS + 3);
        assert_eq!(trims(ticks, rate, [0, 1235])?.1.Duration, 0);
        let rate = FrameRate::new(120, 1);
        let ticks = 10_083_334;
        let edge = rate.end_ms(ticks);
        assert_eq!(trims(ticks, rate, [0, edge])?.1.Duration, 0);
        assert_eq!(trims(ticks, rate, [0, rate.adjacent(edge, false)])?.1.Duration, 83_334);
        Ok(())
    }

    #[test]
    fn refuses_empty_reversed_and_out_of_bounds_ranges() {
        for range in [[1, 1], [2, 1], [0, 101], [0, u64::MAX]] {
            assert!(trims(100 * TICKS_MS, FrameRate::new(20, 1), range).is_err());
        }
    }
}
