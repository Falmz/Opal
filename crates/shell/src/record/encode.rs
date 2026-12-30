//! Native MP4 output. Allow the sink writer to throttle the capture
//! thread instead of letting large RGB frames queue up in memory.
use super::{Options, SAMPLES};
use std::path::Path;
use windows::{
    core::*,
    Win32::{Foundation::*, Media::MediaFoundation::*},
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
}

fn pair(a: u32, b: u32) -> u64 {
    ((a as u64) << 32) | b as u64
}
impl Encoder {
    pub(super) fn new(path: &Path, w: u32, h: u32, options: Options) -> Result<Self> {
        if !matches!(options.fps, 20 | 30 | 60 | 120) || w < 32 || h < 32 || !w.is_multiple_of(2) || !h.is_multiple_of(2) || w > 8192 || h > 8192 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        match Self::configure(path, w, h, options) {
            Err(_) if options.hardware => Self::configure(path, w, h, Options { hardware: false, ..options }),
            result => result,
        }
    }
    fn configure(path: &Path, w: u32, h: u32, options: Options) -> Result<Self> {
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.ok_or_else(|| Error::from_hresult(E_POINTER))?;
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, u32::from(options.hardware))?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, &attrs)?;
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
            let gpu = Self::hardware_encoder(&writer, video).unwrap_or(false);
            Ok(Self { writer, video, audio, gpu, bytes: (w * h * 4) as usize })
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
    pub(super) fn frame(&self, pixels: &[u8], pcm: &[i16], at: i64, duration: i64) -> Result<()> {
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
    pub(super) fn finish(self) -> Result<()> {
        unsafe { self.writer.Finalize() }
    }
}
