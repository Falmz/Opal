//! An opt-in, synthetic end-to-end check. No desktop, device, or profile access.
use super::reader::samples;
use super::*;
use windows::Win32::Media::MediaFoundation::*;

#[cfg(test)]
pub(super) struct Temp(pub(super) PathBuf);

#[cfg(test)]
impl Temp {
    pub(super) fn create(path: PathBuf) -> Result<Self> {
        drop(std::fs::File::create_new(&path)?);
        Ok(Self(path))
    }

    pub(super) fn recording(path: PathBuf, options: Options) -> Result<(Self, Encoder)> {
        let encoder = Encoder::new(&path, 320, 180, options)?;
        Ok((Self(path), encoder))
    }
}

#[cfg(test)]
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Count encoded video samples, including any short extra sample at a trim
/// boundary. Container duration alone can hide a one-frame error at 120 Hz.
pub(super) fn video_frames(path: &Path) -> Result<u32> {
    let mut count = 0;
    samples(path, MF_SOURCE_READER_FIRST_VIDEO_STREAM, None, None, |_, _| {
        count += 1;
        Ok(())
    })?;
    Ok(count)
}

/// Locate the synthetic transients after AAC decoding, using the
/// decoder's presentation times rather than assuming a packet duration.
#[cfg(test)]
pub(super) fn audio_markers(path: &Path) -> Result<[i64; 3]> {
    let mut markers = [i64::MAX; 3];
    unsafe {
        let pcm = MFCreateMediaType()?;
        pcm.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        pcm.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        pcm.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        pcm.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        pcm.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLES)?;
        samples(path, MF_SOURCE_READER_FIRST_AUDIO_STREAM, Some(&pcm), None, |time, sample| {
            let buf = sample.ConvertToContiguousBuffer()?;
            let mut ptr = std::ptr::null_mut();
            let mut size = 0;
            buf.Lock(&mut ptr, None, Some(&mut size))?;
            if !ptr.is_null() && size > 0 {
                let bytes = std::slice::from_raw_parts(ptr, size as usize);
                for (i, &[a, b, _, _]) in bytes.as_chunks::<4>().0.iter().enumerate() {
                    if i16::from_le_bytes([a, b]).unsigned_abs() > 6000 {
                        let at = time + i as i64 * SECOND / i64::from(SAMPLES);
                        let which = usize::from(at >= SECOND / 25) + usize::from(at >= SECOND / 5);
                        markers[which] = markers[which].min(at);
                    }
                }
            }
            buf.Unlock()
        })?;
    }
    Ok(markers)
}

pub(super) fn audio_end(file: &Path) -> Result<Option<i64>> {
    let mut end = 0;
    let read = samples(file, MF_SOURCE_READER_FIRST_AUDIO_STREAM, None, None, |at, sample| {
        end = end.max(at + unsafe { sample.GetSampleDuration()? });
        Ok(())
    });
    match read {
        Err(e) if e.code() == MF_E_INVALIDSTREAMNUMBER => Ok(None),
        Err(e) => Err(e),
        Ok(()) => Ok(Some(end)),
    }
}

fn verify(file: &Path, fps: u32, seconds: u32, audio: bool) -> Result<()> {
    let expected = seconds * fps;
    let actual = video_frames(file)?;
    if actual != expected {
        return Err(Error::new(E_FAIL, format!("{}: {actual} frames, expected {expected}", file.display())));
    }
    let video_end = reader::video_end(file, i64::from(seconds) * SECOND)?;
    if (video_end - i64::from(seconds) * SECOND).abs() > SECOND / 1000 {
        return Err(Error::new(E_FAIL, format!("{}: video end {video_end} ticks, expected {seconds}s", file.display())));
    }
    // AAC packets contain 1024 PCM frames. The final packet may have
    // padding, and re-encoding a trim may introduce another packet.
    let end = audio_end(file)?;
    let tolerance = 2 * 1024 * SECOND / i64::from(SAMPLES);
    if end.is_some() != audio || end.is_some_and(|t| (t - i64::from(seconds) * SECOND).abs() > tolerance) {
        return Err(Error::new(E_FAIL, format!("{}: audio end {end:?}, expected audio={audio}, duration={seconds}s", file.display())));
    }
    let sound = end.map_or_else(|| "no audio".to_owned(), |t| format!("audio {} ms", t / 10_000));
    println!("{actual} frames, {sound} in {}", file.display());
    Ok(())
}

pub fn check(folder: &Path) -> Result<()> {
    if folder.as_os_str().is_empty() {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    let dir = std::path::absolute(folder)?;
    std::fs::create_dir(&dir)?;
    let _apartment = util::mta()?;
    run(&dir)
}

fn run(dir: &Path) -> Result<()> {
    let _media = Media::new()?;
    for (fps, quality, hardware, audio) in [(20, 0, false, 1), (30, 1, true, 2), (60, 2, true, 2), (120, 3, true, 1)] {
        let options = Options { fps, quality, hardware, audio, mbps: 12, ..Default::default() };
        let file = dir.join(format!("test-{fps}.mp4"));
        let gpu = render(&file, options)?;
        println!("{fps} FPS, {} bit/s, {}, audio={}", options.bitrate(W, H), if gpu { "GPU" } else { "CPU" }, audio > 1);
        verify(&file, fps, 2, audio > 1)?;
        if matches!(fps, 30 | 120) {
            let out = trim::export(&file, 500, 1500)?;
            println!("trim {}", out.display());
            verify(&out, fps, 1, audio > 1)?;
        }
    }
    Ok(())
}

const W: u32 = 1280;
const H: u32 = 720;

fn render(file: &Path, options: Options) -> Result<bool> {
    let mut enc = Encoder::new(file, W, H, options)?;
    let gpu = enc.gpu;
    let mut pixels = vec![0u8; (W * H * 4) as usize];
    let (top, bottom) = pixels.split_at_mut((W * H * 2) as usize);
    for p in top.as_chunks_mut::<4>().0 {
        *p = [30, 40, 210, 255];
    }
    for p in bottom.as_chunks_mut::<4>().0 {
        *p = [190, 40, 30, 255];
    }
    let mut start = Instant::now();
    let mut clock = Timeline::new(start, options.fps);
    let mut audio = AudioTimeline::default();
    let mut clicks = grab::Highlights::default();
    let mut marked = Vec::new();
    let mut pcm = Vec::new();
    let mut tone = |enc: &Encoder, block: AudioBlock| -> Result<()> {
        pcm.clear();
        for index in block.first..block.first + block.frames as u64 {
            let sample = if index % 96 < 48 { 2400 } else { -2400 };
            pcm.extend([sample, sample]);
        }
        enc.audio(block, &pcm)
    };
    for i in 0..options.fps * 2 {
        let offset = Duration::from_nanos(i as u64 * 1_000_000_000 / options.fps as u64);
        if i == options.fps {
            clock.pause(start + offset);
            if let Some(tail) = audio.cut(offset) {
                tone(&enc, tail)?;
            }
            start += Duration::from_secs(3);
            clock.resume(start + offset);
        }
        let Due::Frame(frame) = clock.due(start + offset) else { return Err(Error::from_hresult(E_FAIL)) };
        // Progress bar is a time marker for verifying the two trim boundaries.
        let edge = W * i / (2 * options.fps);
        for row in pixels.as_chunks_mut::<{ W as usize * 4 }>().0.iter_mut().skip((H / 2 - 20) as usize).take(40) {
            row[..(edge * 4) as usize].fill(255);
        }
        // Two synthetic presses between the 500 and 550 ms frames.
        // The unmarked background stays intact as the rings fade.
        if options.fps == 20 && i == 11 {
            let area = RECT { left: 0, top: 0, right: W as i32, bottom: H as i32 };
            for time in [510, 535] {
                clicks.press(POINT { x: area.right / 2, y: area.bottom / 4 }, area, time, false);
            }
        }
        let image = if clicks.count() == 0 {
            &pixels
        } else {
            marked.clone_from(&pixels);
            clicks.render(&mut marked, W as i32, H as i32, offset.as_millis() as u32);
            &marked
        };
        enc.video(image, frame.at, frame.duration)?;
        if options.audio > 1 {
            audio.add_video(frame.samples);
            if let Some(block) = audio.ready(offset) {
                tone(&enc, block)?;
            }
        }
    }
    if let Some(tail) = audio.cut(Duration::from_secs(2)) {
        tone(&enc, tail)?;
    }
    enc.finish()?;
    Ok(gpu)
}
