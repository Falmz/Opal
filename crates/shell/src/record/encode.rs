//! Native MP4 output. Allow the sink writer to throttle the capture
//! thread instead of letting large RGB frames queue up in memory.
use super::{Options, SAMPLES};
use smooth_core::video::AudioBlock;
use std::{
    fs::File,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Media::MediaFoundation::*,
        Storage::FileSystem::{ReOpenFile, DELETE, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE},
        System::Com::*,
        UI::Shell::SHCreateStreamOnFileEx,
    },
};

pub(super) struct Media;
impl Media {
    pub(super) fn new() -> Result<Self> {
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

pub(super) struct Encoder {
    writer: IMFSinkWriter,
    video: u32,
    audio: Option<u32>,
    bytes: usize,
    pub(super) gpu: bool,
    // Drop the writer before removing an output that never got a frame.
    output: Output,
}

// A metadata-only handle can coexist with the exclusive stream. Cleanup
// must never delete a different file that has since taken the same name.
struct Output {
    file: File,
    wrote_video: bool,
}

// A sink can briefly keep its exclusive stream alive after Finalize and
// Release. Never repeat the encoding, finalization or a lookup by name.
fn after_release(mut reopen: impl FnMut() -> Result<()>) -> Result<()> {
    for delay in [2, 4, 8, 16, 32, 64, 128] {
        match reopen() {
            Err(e) if e.code() == ERROR_SHARING_VIOLATION.to_hresult() => std::thread::sleep(std::time::Duration::from_millis(delay)),
            result => return result,
        }
    }
    reopen()
}

impl Output {
    fn reopen(&self, access: u32, flags: FILE_FLAGS_AND_ATTRIBUTES) -> Result<()> {
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        after_release(|| unsafe {
            let handle = ReOpenFile(HANDLE(self.file.as_raw_handle()), access, share, flags)?;
            CloseHandle(handle)
        })
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if !self.wrote_video {
            let _ = self.reopen(DELETE.0, FILE_FLAG_DELETE_ON_CLOSE);
        }
    }
}

// Keep the same exclusive file open across hardware and software attempts.
// Each writer gets a fresh byte stream, since a failed writer can close it.
fn create_output<T>(path: &Path, hardware: bool, mut configure: impl FnMut(&IStream, bool) -> Result<T>) -> Result<(T, Output)> {
    // Declare the guard first so the stream drops before it on setup errors.
    let cleanup;
    let mode = STGM_READWRITE | STGM_SHARE_EXCLUSIVE | STGM_FAILIFTHERE;
    let stream = unsafe { SHCreateStreamOnFileEx(&HSTRING::from(path.as_os_str()), mode.0, 0, true, None)? };
    let file = File::options().access_mode(0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path)?;
    cleanup = Output { file, wrote_video: false };
    let result = match configure(&stream, hardware) {
        Err(_) if hardware => {
            unsafe {
                stream.Seek(0, STREAM_SEEK_SET, None)?;
                stream.SetSize(0)?;
            }
            configure(&stream, false)?
        }
        result => result?,
    };
    Ok((result, cleanup))
}

fn pair(a: u32, b: u32) -> u64 {
    ((a as u64) << 32) | b as u64
}

fn sample_length(bytes: usize, at: i64, duration: i64) -> Result<u32> {
    if bytes == 0 || at < 0 || duration <= 0 || at.checked_add(duration).is_none() {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    u32::try_from(bytes).map_err(|_| Error::from_hresult(E_INVALIDARG))
}

fn fill_buffer(buffer: &IMFMediaBuffer, data: &[u8], length: u32) -> Result<()> {
    let mut start = std::ptr::null_mut();
    let mut capacity = 0;
    unsafe {
        buffer.Lock(&mut start, Some(&mut capacity), None)?;
        // Check the actual locked span as well as the requested allocation.
        // Unlock on every path before handing the sample to the sink.
        if start.is_null() || length > capacity || length as usize != data.len() {
            buffer.Unlock()?;
            return Err(Error::from_hresult(E_UNEXPECTED));
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), start, data.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(length)
    }
}

impl Encoder {
    pub(super) fn new(path: &Path, w: u32, h: u32, options: Options) -> Result<Self> {
        if !matches!(options.fps, 20 | 30 | 60 | 120) || w < 32 || h < 32 || !w.is_multiple_of(2) || !h.is_multiple_of(2) || w > 8192 || h > 8192 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let ((writer, video, audio), output) = create_output(path, options.hardware, |stream, hardware| Self::configure(stream, w, h, Options { hardware, ..options }))?;
        let gpu = Self::hardware_encoder(&writer, video).unwrap_or(false);
        Ok(Self { writer, video, audio, gpu, output, bytes: (w * h * 4) as usize })
    }
    fn configure(stream: &IStream, w: u32, h: u32, options: Options) -> Result<(IMFSinkWriter, u32, Option<u32>)> {
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 2)?;
            let attrs = attrs.ok_or_else(|| Error::from_hresult(E_POINTER))?;
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, u32::from(options.hardware))?;
            attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            let bytes = MFCreateMFByteStreamOnStream(stream)?;
            let writer = MFCreateSinkWriterFromURL(None, &bytes, &attrs)?;
            let video_type = |format: &GUID| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, format)?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, pair(options.fps, 1))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
                Ok(t)
            };
            let target = video_type(&MFVideoFormat_H264)?;
            target.SetUINT32(&MF_MT_AVG_BITRATE, options.bitrate(w, h))?;
            let video = writer.AddStream(&target)?;
            let source = video_type(&MFVideoFormat_RGB32)?;
            source.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?;
            writer.SetInputMediaType(video, &source, None)?;
            let audio = if options.audio > 1 {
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
            Ok((writer, video, audio))
        }
    }
    // Requesting acceleration is not proof of its use. Check only the video
    // encoder, not any converter that may also be present on this stream.
    fn hardware_encoder(writer: &IMFSinkWriter, video: u32) -> Result<bool> {
        let extended: IMFSinkWriterEx = writer.cast()?;
        for index in 0..16 {
            let mut category = GUID::zeroed();
            let mut transform = None;
            unsafe {
                extended.GetTransformForStream(video, index, Some(&mut category), &mut transform)?;
                let Some(mft) = transform else { continue };
                if category == MFT_CATEGORY_VIDEO_ENCODER {
                    return Ok(mft.GetAttributes()?.GetStringLength(&MFT_ENUM_HARDWARE_URL_Attribute)? > 0);
                }
            }
        }
        Ok(false)
    }
    fn write(&self, id: u32, data: &[u8], at: i64, duration: i64) -> Result<()> {
        let length = sample_length(data.len(), at, duration)?;
        unsafe {
            let buffer = MFCreateMemoryBuffer(length)?;
            fill_buffer(&buffer, data, length)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(at)?;
            sample.SetSampleDuration(duration)?;
            self.writer.WriteSample(id, &sample)
        }
    }
    pub(super) fn video(&mut self, pixels: &[u8], at: i64, duration: i64) -> Result<()> {
        if self.bytes != pixels.len() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        self.write(self.video, pixels, at, duration)?;
        // The first video sample can succeed even if its audio sample fails.
        self.output.wrote_video = true;
        Ok(())
    }
    pub(super) fn wrote_video(&self) -> bool {
        self.output.wrote_video
    }
    pub(super) fn audio(&self, block: AudioBlock, pcm: &[i16]) -> Result<()> {
        let id = self.audio.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        if block.frames == 0 || block.frames.checked_mul(2) != Some(pcm.len()) {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        // Win32 PCM is little-endian interleaved stereo.
        let bytes = unsafe { std::slice::from_raw_parts(pcm.as_ptr().cast::<u8>(), std::mem::size_of_val(pcm)) };
        self.write(id, bytes, block.at, block.duration)
    }
    pub(super) fn finish(self) -> Result<()> {
        let result = unsafe { self.writer.Finalize() };
        drop(self.writer);
        if self.output.wrote_video && result.is_ok() {
            // A read probe delays handoff during the short sharing conflict.
            // Its failure must not misreport a finalized file as unfinished.
            let _ = self.output.reopen(GENERIC_READ.0, Default::default());
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::diagnostic::Temp;

    fn test_path(case: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("Opal-output-{}-{case}.mp4", std::process::id()))
    }

    #[test]
    fn only_a_transient_exclusive_lock_retries_the_handoff() {
        let mut calls = 0;
        let result = after_release(|| {
            calls += 1;
            if calls <= 2 {
                Err(Error::from_hresult(ERROR_SHARING_VIOLATION.to_hresult()))
            } else {
                Ok(())
            }
        });
        assert!(result.is_ok());
        assert_eq!(calls, 3);
        let denied = after_release(|| {
            calls += 1;
            Err(Error::from_hresult(E_ACCESSDENIED))
        });
        assert_eq!(denied.unwrap_err().code(), E_ACCESSDENIED);
        assert_eq!(calls, 4);
    }

    #[test]
    fn read_probe_uses_the_original_output_while_the_stream_is_released() -> Result<()> {
        let path = test_path("delayed");
        let file = Temp::create(path)?;
        let lock = File::options().write(true).share_mode(0).open(&file.0)?;
        let metadata = File::options().access_mode(0).open(&file.0)?;
        let output = Output { file: metadata, wrote_video: true };
        assert!(File::open(&file.0).is_err());
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(12));
            drop(lock);
        });
        let probe = output.reopen(GENERIC_READ.0, Default::default());
        release.join().unwrap();
        probe?;
        drop(output);
        assert!(File::open(&file.0).is_ok());
        Ok(())
    }

    #[test]
    fn an_existing_file_is_not_opened_for_encoding_or_cleanup() -> Result<()> {
        let file = Temp::create(test_path("occupied"))?;
        std::fs::write(&file.0, b"preserve")?;
        for hardware in [false, true] {
            let result = create_output::<()>(&file.0, hardware, |_, _| panic!("should not configure"));
            assert!(result.is_err());
            assert_eq!(std::fs::read(&file.0)?, b"preserve");
        }
        Ok(())
    }

    #[test]
    fn fallback_reuses_the_exclusive_file_and_clears_failed_output() -> Result<()> {
        let path = test_path("fallback");
        let mut attempts = Vec::new();
        let result = create_output(&path, true, |stream, hardware| {
            attempts.push(hardware);
            assert!(File::options().write(true).open(&path).is_err());
            if hardware {
                unsafe { stream.Write(b"unfinished".as_ptr().cast(), 10, None).ok()? };
                return Err(Error::from_hresult(E_FAIL));
            }
            let mut size = 1;
            let mut position = 1;
            unsafe {
                stream.Seek(0, STREAM_SEEK_CUR, Some(&mut position))?;
                stream.Seek(0, STREAM_SEEK_END, Some(&mut size))?;
            }
            assert_eq!((position, size), (0, 0));
            Ok(())
        })?;
        assert_eq!(attempts, [true, false]);
        drop(result);
        assert!(!path.try_exists()?);
        Ok(())
    }

    #[test]
    fn a_real_writer_releases_the_output_if_no_frame_was_accepted() -> Result<()> {
        let _apartment = smooth_platform::util::mta()?;
        let _media = Media::new()?;
        let path = test_path("empty");
        for finalize in [false, true] {
            let mut encoder = Encoder::new(&path, 320, 180, Options { hardware: false, ..Default::default() })?;
            assert!(encoder.video(&[0; 4], 0, 500_000).is_err());
            assert!(!encoder.wrote_video());
            if finalize {
                let _ = encoder.finish();
            } else {
                drop(encoder);
            }
            assert!(!path.try_exists()?);
        }
        Ok(())
    }

    #[test]
    fn failed_setup_and_unwind_release_the_empty_output() -> Result<()> {
        let path = test_path("setup");
        let failed = create_output::<()>(&path, true, |_, _| Err(Error::from_hresult(E_INVALIDARG)));
        assert_eq!(failed.err().unwrap().code(), E_INVALIDARG);
        assert!(!path.try_exists()?);
        let panic = std::panic::catch_unwind(|| create_output::<()>(&path, false, |_, _| panic!("aborted setup")));
        assert!(panic.is_err());
        assert!(!path.try_exists()?);
        Ok(())
    }

    #[test]
    fn cleanup_never_follows_a_reused_recording_name() -> Result<()> {
        let path = test_path("reused");
        let (_, cleanup) = create_output(&path, false, |_, _| Ok(()))?;
        let other = test_path("moved");
        assert!(!other.try_exists()?);
        std::fs::rename(&path, &other)?;
        let replacement = Temp::create(path)?;
        std::fs::write(&replacement.0, b"preserve")?;
        drop(cleanup);
        assert_eq!(std::fs::read(&replacement.0)?, b"preserve");
        assert!(!other.try_exists()?);
        Ok(())
    }

    #[test]
    fn rejects_invalid_sample_sizes_and_timestamps_before_allocation() {
        for (len, at, duration) in [(0, 0, 1), (4, -1, 1), (4, 0, 0), (4, 1, -1), (4, i64::MAX, 1)] {
            assert_eq!(sample_length(len, at, duration).unwrap_err().code(), E_INVALIDARG);
        }
        #[cfg(target_pointer_width = "64")]
        assert!(sample_length(u32::MAX as usize + 1, 0, 1).is_err());
        assert_eq!(sample_length(8192 * 8192 * 4, i64::MAX - 1, 1).unwrap(), 8192 * 8192 * 4);
    }

    #[test]
    fn short_media_buffer_is_rejected_and_can_be_locked_again() -> Result<()> {
        let _media = Media::new()?;
        let buffer = unsafe { MFCreateMemoryBuffer(4)? };
        let capacity = unsafe { buffer.GetMaxLength()? };
        let oversized = vec![1; capacity as usize + 1];
        assert_eq!(fill_buffer(&buffer, &oversized, capacity + 1).unwrap_err().code(), E_UNEXPECTED);
        assert_eq!(fill_buffer(&buffer, &oversized, 4).unwrap_err().code(), E_UNEXPECTED);
        assert_eq!(unsafe { buffer.GetCurrentLength()? }, 0);
        fill_buffer(&buffer, &[1, 2, 3, 4], 4)?;
        assert_eq!(unsafe { buffer.GetCurrentLength()? }, 4);
        Ok(())
    }
}
