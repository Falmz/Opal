//! An opt-in, synthetic end-to-end check. No desktop, device, or profile access.
use super::*;
use windows::Win32::System::Com::*;

pub fn check(folder: &Path) -> Result<()> {
    if folder.as_os_str().is_empty() {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    let dir = std::path::absolute(folder)?;
    std::fs::create_dir(&dir)?;
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    }
    let result = run(&dir);
    unsafe {
        CoUninitialize();
    }
    result
}

fn run(dir: &Path) -> Result<()> {
    let _media = Media::new()?;
    for (fps, quality, hardware, audio) in [(20, 0, false, 1), (30, 1, true, 2), (60, 2, true, 2), (120, 3, true, 1)] {
        let options = Options { fps, quality, hardware, audio, mbps: 12, ..Default::default() };
        let file = dir.join(format!("test-{fps}.mp4"));
        let gpu = render(&file, options)?;
        println!("{fps} FPS, {} bit/s, {}, audio={}", options.bitrate(W, H), if gpu { "GPU" } else { "CPU" }, audio > 1);
        if matches!(fps, 30 | 120) {
            let out = trim::export(&file, 500, 1500)?;
            println!("trim {}", out.display());
        }
    }
    Ok(())
}

const W: u32 = 1280;
const H: u32 = 720;

fn render(file: &Path, options: Options) -> Result<bool> {
    drop(std::fs::File::create_new(file)?);
    let enc = Encoder::new(file, W, H, options)?;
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
    let mut index = 0;
    for i in 0..options.fps * 2 {
        let offset = Duration::from_nanos(i as u64 * 1_000_000_000 / options.fps as u64);
        if i == options.fps {
            clock.pause(start + offset);
            start += Duration::from_secs(3);
            clock.resume(start + offset);
        }
        let Due::Frame(frame) = clock.due(start + offset) else { return Err(Error::from_hresult(E_FAIL)) };
        // Progress bar is a time marker for verifying the two trim boundaries.
        let edge = W * i / (2 * options.fps);
        for row in pixels.as_chunks_mut::<{ W as usize * 4 }>().0.iter_mut().skip((H / 2 - 20) as usize).take(40) {
            row[..(edge * 4) as usize].fill(255);
        }
        let mut pcm = Vec::with_capacity(frame.samples * 2);
        if options.audio > 1 {
            for _ in 0..frame.samples {
                let sample = if index % 96 < 48 { 2400 } else { -2400 };
                pcm.extend([sample, sample]);
                index += 1;
            }
        }
        enc.frame(&pixels, &pcm, frame.at, frame.duration)?;
    }
    enc.finish()?;
    Ok(gpu)
}
