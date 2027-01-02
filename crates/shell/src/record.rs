//! Record only after a visible action. This worker owns the encoder, audio
//! clients and stop window, and never redirects the user's sound devices.
mod clicks;
mod controls;
mod diagnostic;
mod encode;
mod grab;
mod reader;
mod session;
mod sound;
mod timeline;
mod trim;
pub use diagnostic::check;
use encode::{Encoder, Media};
pub(crate) use session::{busy, Session};
use session::{ActiveWindow, RECALL};
use timeline::{Due, Timeline};

use smooth_core::i18n::tr;
use smooth_core::video::{pcm_frame, AudioBlock, AudioTimeline, PCM_RATE as SAMPLES, TICKS_PER_SECOND as SECOND};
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
        System::Threading::INFINITE,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

static EXITING: AtomicBool = AtomicBool::new(false);
static WRITING: Mutex<bool> = Mutex::new(false);
static FINISHED: Condvar = Condvar::new();

pub fn open_trim(path: &Path) -> Result<()> {
    if !path.is_file() {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    trim::open(&std::path::absolute(path)?)
}

fn warn(message: &str) {
    unsafe {
        let _ = MessageBoxW(None, &HSTRING::from(message), w!("Opal"), MB_ICONWARNING | MB_OK | MB_TOPMOST);
    }
}

/// Use the pointer's display for a drag or an explicit recall, otherwise
/// the closest display to the current window, including after unplugging.
fn work_area(h: HWND, at: Option<POINT>) -> Result<(RECT, u32)> {
    use windows::Win32::{Graphics::Gdi::*, UI::HiDpi::*};
    unsafe {
        let monitor = match at {
            Some(pt) => MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST),
            None => MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST),
        };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetMonitorInfoW(monitor, &mut info).ok()?;
        let (mut dpi, mut dy) = (96, 96);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy).is_err() {
            dpi = GetDpiForWindow(h);
        }
        Ok((info.rcWork, dpi.max(96)))
    }
}

// A continuous stream of raw input or slider messages must not starve
// frame capture, worker results or shutdown. Leave excess messages queued.
const MESSAGES_PER_POLL: usize = 512;

/// Idle windows wait for messages. A preview or export still in flight
/// needs a bounded wait for its result. Active recording has its own clock.
fn wait_for_input(timeout_ms: u32) {
    if EXITING.load(Ordering::Acquire) {
        return;
    }
    if unsafe { MsgWaitForMultipleObjectsEx(None, timeout_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE) } == WAIT_FAILED {
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Stop an active writer, but never wait on the area or sound chooser.
/// Leave time for taskbar restoration within the updater's 20-second handover.
pub fn shutdown() {
    EXITING.store(true, Ordering::Release);
    ActiveWindow::wake();
    let writing = WRITING.lock().unwrap();
    drop(FINISHED.wait_timeout_while(writing, Duration::from_secs(12), |writing| *writing));
}

impl Session {
    pub(crate) fn run(self) {
        if EXITING.load(Ordering::Acquire) {
            return;
        }
        let result = record();
        drop(self);
        if EXITING.load(Ordering::Acquire) {
            return;
        }
        if let Err(e) = result {
            warn(&format!("{}\n{e}", tr("Recording failed. Check your audio devices and access to Videos.")));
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
/// dialog. The regular updater also respects the session while trimming.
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
            let _ = MessageBoxW(None, &HSTRING::from(tr("Choose an area at least 32 × 32 pixels.")), w!("Opal"), MB_OK | MB_TOPMOST);
        }
        return Ok(());
    }
    area.right = area.left + w;
    area.bottom = area.top + h;
    let Some(options) = controls::choose(w as u32, h as u32)? else { return Ok(()) };
    let Some(_writing) = Writing::start() else { return Ok(()) };
    let path = destination()?;
    let outcome = capture(&path, area, options)?;
    drop(_writing);
    if EXITING.load(Ordering::Acquire) || matches!(outcome, Outcome::Empty) {
        return Ok(());
    }
    let size = std::fs::metadata(&path).map(|file| file.len());
    if let Some(message) = outcome.warning(&size) {
        warn(&format!("{message}\n\n{}", path.display()));
        if matches!(size, Ok(1..)) && !EXITING.load(Ordering::Acquire) {
            util::reveal(&path.to_string_lossy());
        }
        return Ok(());
    }
    // A problem drawing the saved-file dialog must not look like lost footage.
    match controls::finished(&path).unwrap_or(controls::After::Open) {
        controls::After::Open => util::reveal(&path.to_string_lossy()),
        controls::After::Trim => {
            if let Err(error) = trim::open(&path) {
                warn(&format!("{}\n{error}", tr("Could not trim the video. Your original recording is safe.")));
                util::reveal(&path.to_string_lossy());
            }
        }
        controls::After::Done => {}
    }
    Ok(())
}

enum Outcome {
    Empty,
    Saved,
    Partial(Error),
    Unfinished { recording: Option<Error>, finish: Error },
}

impl Outcome {
    fn resolve(wrote: bool, recording: Result<()>, finish: Result<()>) -> Result<Self> {
        if !wrote {
            return recording.map(|()| Self::Empty);
        }
        Ok(match (recording, finish) {
            (Ok(()), Ok(())) => Self::Saved,
            (Err(error), Ok(())) => Self::Partial(error),
            (recording, Err(finish)) => Self::Unfinished { recording: recording.err(), finish },
        })
    }

    fn warning(&self, size: &std::io::Result<u64>) -> Option<String> {
        // Never claim a fragment was saved if we could not verify the file.
        // Keep the actual capture and finalization errors in every case.
        let mut message = match size {
            Err(error) => format!("{}\n{error}", tr("Opal could not check the recording file.")),
            Ok(0) => tr("No video data was found in the output file.").to_owned(),
            Ok(_) => match self {
                Self::Empty | Self::Saved => return None,
                Self::Partial(_) => tr("Recording stopped early. The recorded part was saved.").to_owned(),
                Self::Unfinished { .. } => tr("Opal could not finish writing the MP4. The file may not play.").to_owned(),
            },
        };
        if let Self::Unfinished { finish, .. } = self {
            message.push_str(&format!("\n{finish}"));
        }
        if let Self::Partial(error) | Self::Unfinished { recording: Some(error), .. } = self {
            message.push_str(&format!("\n{error}"));
        }
        Some(message)
    }
}

fn frame_timeout() -> Error {
    Error::new(E_FAIL, tr("No new frames arrived for more than two seconds."))
}

fn checked_command(command: controls::Command, clock: &Timeline, now: Instant) -> Result<controls::Command> {
    use controls::Command;
    if matches!(command, Command::Stop | Command::Pause) && clock.interrupted(now) {
        return Err(frame_timeout());
    }
    Ok(command)
}

/// If the last write was slow, freeze the previous picture until the
/// actual pause/stop. Stop both audio clients before another blocking write.
fn end_period(clock: &mut Timeline, now: Instant, grab: &mut grab::Grab, encoder: &mut Encoder, sound: Option<&mut sound::Sound>, audio_time: &mut AudioTimeline) -> Result<()> {
    let hold = clock.hold_until(now);
    let mut audio_result = Ok(());
    let mut tail = None;
    if let Some(sound) = sound {
        // Stage the tail for this frame, but only submit it if video succeeds.
        if let Some(frame) = &hold {
            audio_time.add_video(frame.samples);
        }
        let paused = sound.pause(audio_time.cut(clock.elapsed(now)));
        tail = paused.tail;
        audio_result = paused.result;
    }
    if let Some(frame) = hold {
        encoder.video(grab.last_frame()?, frame.at, frame.duration)?;
    }
    if let Some((block, pcm)) = tail {
        // A device can disappear during Stop. Preserve PCM already received.
        encoder.audio(block, pcm)?;
    }
    audio_result
}

fn capture(path: &Path, area: RECT, options: Options) -> Result<Outcome> {
    use controls::Command;
    let _media = Media::new()?;
    let w = (area.right - area.left) as u32;
    let h = (area.bottom - area.top) as u32;
    let mut grab = grab::Grab::new(area, options.cursor)?;
    let click_area = options.clicks.then_some(area);
    let mut encoder = Encoder::new(path, w, h, options)?;
    let mut bar = controls::Stop::new(encoder.gpu, options.fps)?;
    let mut audio = if options.audio > 1 { Some(sound::Sound::open(options.audio == 3)?) } else { None };
    let mut audio_time = AudioTimeline::default();
    let timer = timeline::FrameTimer::new();
    bar.set_clicks(click_area);
    if let Some(sound) = &mut audio {
        sound.resume(0)?;
    }
    let mut clock = Timeline::new(Instant::now(), options.fps);
    let recording = (|| -> Result<()> {
        let end = loop {
            if EXITING.load(Ordering::Acquire) {
                break Instant::now();
            }
            let command = bar.poll(clock.elapsed(Instant::now()), clock.paused())?;
            let now = Instant::now();
            match checked_command(command, &clock, now)? {
                Command::Stop => break now,
                Command::Pause if !clock.paused() => {
                    bar.set_clicks(None);
                    end_period(&mut clock, now, &mut grab, &mut encoder, audio.as_mut(), &mut audio_time)?;
                    clock.pause(now);
                    continue;
                }
                Command::Resume if clock.paused() => {
                    bar.set_clicks(click_area);
                    if let Some(sound) = &mut audio {
                        sound.resume(pcm_frame(clock.elapsed(now)))?;
                    }
                    clock.resume(Instant::now());
                }
                _ => {}
            }
            match clock.due(Instant::now()) {
                Due::Interrupted => return Err(frame_timeout()),
                Due::Paused => wait_for_input(INFINITE),
                Due::Wait(delay) => timer.wait(delay),
                Due::Frame(frame) => {
                    let pixels = grab.frame(bar.clicks())?;
                    encoder.video(pixels, frame.at, frame.duration)?;
                    if let Some(sound) = &mut audio {
                        audio_time.add_video(frame.samples);
                        if let Some(block) = audio_time.ready(clock.elapsed(Instant::now())) {
                            sound.submit(block, |pcm| encoder.audio(block, pcm))?;
                        }
                    }
                }
            }
        };
        bar.set_clicks(None);
        if !clock.paused() {
            end_period(&mut clock, end, &mut grab, &mut encoder, audio.as_mut(), &mut audio_time)?;
        }
        if audio.is_some() {
            if let Some(pad) = audio_time.padding() {
                encoder.audio(pad, &vec![0; pad.frames * 2])?;
            }
        }
        Ok(())
    })();
    drop(audio);
    drop(timer);
    drop(bar);
    drop(grab);
    Outcome::resolve(encoder.wrote_video(), recording, encoder.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queued_stop_or_pause_cannot_hide_a_stall_but_a_real_pause_is_safe() -> Result<()> {
        use controls::Command;
        let start = Instant::now();
        let later = start + Duration::from_secs(4);
        for fps in [20, 30, 60, 120] {
            let mut clock = Timeline::new(start, fps);
            assert!(matches!(clock.due(start), Due::Frame(_)));
            for command in [Command::Stop, Command::Pause] {
                let result = checked_command(command, &clock, later).map(|_| ());
                assert!(matches!(Outcome::resolve(true, result, Ok(()))?, Outcome::Partial(_)));
            }
            let at = start + Duration::from_millis(5);
            assert_eq!(checked_command(Command::Pause, &clock, at)?, Command::Pause);
            clock.pause(at);
            assert_eq!(checked_command(Command::Stop, &clock, later)?, Command::Stop);
            clock.resume(later);
            assert_eq!(checked_command(Command::Stop, &clock, later)?, Command::Stop);
            assert!(matches!(clock.due(later), Due::Wait(_)));
        }
        Ok(())
    }

    #[test]
    fn distinguishes_partial_recordings_from_unfinished_files() -> Result<()> {
        let failed = || Err(Error::from_hresult(E_FAIL));
        assert!(matches!(Outcome::resolve(false, Ok(()), failed())?, Outcome::Empty));
        assert!(Outcome::resolve(false, failed(), failed()).is_err());
        assert!(matches!(Outcome::resolve(true, Ok(()), Ok(()))?, Outcome::Saved));
        let partial = Outcome::resolve(true, failed(), Ok(()))?;
        assert!(matches!(partial, Outcome::Partial(_)));
        assert!(partial.warning(&Ok(128)).is_some());
        assert!(matches!(Outcome::resolve(true, Ok(()), failed())?, Outcome::Unfinished { recording: None, .. }));
        let both = Outcome::resolve(true, failed(), Err(Error::from_hresult(E_ABORT)))?;
        let Outcome::Unfinished { recording: Some(recording), finish } = both else { panic!("expected both errors") };
        assert_eq!(recording.code(), E_FAIL);
        assert_eq!(finish.code(), E_ABORT);
        Ok(())
    }

    #[test]
    fn output_check_distinguishes_an_empty_file_from_an_unreadable_one() {
        let outcome = Outcome::Unfinished { recording: Some(Error::from_hresult(E_ABORT)), finish: Error::from_hresult(E_FAIL) };
        let denied = Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        let empty = outcome.warning(&Ok(0)).unwrap();
        let unreadable = outcome.warning(&denied).unwrap();
        assert!(empty.starts_with(tr("No video data was found in the output file.")));
        assert!(unreadable.starts_with(tr("Opal could not check the recording file.")));
        for warning in [empty, unreadable] {
            for code in [E_ABORT, E_FAIL] {
                assert!(warning.contains(&Error::from_hresult(code).to_string()));
            }
        }
        assert!(Outcome::Saved.warning(&Ok(128)).is_none());
        assert!(Outcome::Saved.warning(&denied).is_some());
    }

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
        let _apartment = util::mta()?;
        let _media = Media::new()?;
        for audio in [false, true] {
            let file = std::env::temp_dir().join(format!("Opal-recording-test-{}-{audio}.mp4", std::process::id()));
            {
                let options = Options { audio: if audio { 2 } else { 1 }, fps: 20, hardware: false, ..Default::default() };
                let (_temp, mut enc) = diagnostic::Temp::recording(file.clone(), options)?;
                let mut line = AudioTimeline::default();
                let mut inputs = sound::Synthetic::default();
                inputs.resume(0, 1000);
                assert!(!enc.wrote_video());
                assert!(!enc.gpu);
                for n in 0..10 {
                    let mut pixels = vec![0; 320 * 180 * 4];
                    for p in pixels[..320 * 90 * 4].as_chunks_mut::<4>().0 {
                        *p = [10, n * 15, 240, 255];
                    }
                    enc.video(&pixels, n as i64 * 500000, 500000)?;
                    if audio {
                        line.add_video(2400);
                        if let Some(block) = line.ready(Duration::from_millis(n as u64 * 50)) {
                            // Each entry is (endpoint, wall clock in ms).
                            // A late packet from inside the three-second
                            // pause must never replace the 255 ms marker.
                            let packets: &[(usize, u64)] = match n {
                                1 => &[(0, 1005)],
                                2 => &[(1, 1055)],
                                5 => &[(0, 2500)],
                                6 => &[(1, 4255)],
                                _ => &[],
                            };
                            let pcm = inputs.pull(block, packets)?;
                            if n == 5 {
                                assert!(pcm.iter().all(|&sample| sample == 0));
                            }
                            enc.audio(block, pcm)?;
                        }
                        if n == 4 {
                            let pause = Duration::from_millis(217);
                            let tail = line.cut(pause).unwrap();
                            enc.audio(tail, inputs.pull(tail, &[])?)?;
                            inputs.resume(pcm_frame(pause), 4217);
                        }
                    }
                }
                if let Some(block) = line.cut(Duration::from_millis(500)) {
                    enc.audio(block, inputs.pull(block, &[])?)?;
                }
                assert!(enc.wrote_video());
                enc.finish()?;
                let data = std::fs::read(&file)?;
                assert!(data.windows(4).any(|w| w == b"moov"));
                assert!(data.windows(4).any(|w| w == b"avc1"));
                assert_eq!(data.windows(4).any(|w| w == b"mp4a"), audio);
                let end = diagnostic::audio_end(&file)?;
                assert_eq!(end.is_some(), audio);
                if let Some(t) = end {
                    assert!(t.abs_diff(SECOND / 2) <= 220_000);
                }
                if audio {
                    let markers = diagnostic::audio_markers(&file)?;
                    // The native AAC decoder can attenuate the start of the first
                    // packet. Detect it inside its original burst, then check
                    // sample timing on both sides of the cut after startup.
                    assert!((40_000..130_000).contains(&markers[0]), "{markers:?}");
                    for (actual, ms) in markers[1..].iter().zip([55, 255]) {
                        assert!(actual.abs_diff(ms * 10_000) <= 20_000, "{markers:?}");
                    }
                }
            }
        }
        Ok(())
    }
}
