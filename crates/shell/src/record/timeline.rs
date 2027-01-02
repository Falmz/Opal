//! The video and WASAPI clocks share a single timeline in 100 ns units.
//! Keep whole frame indices, so 30/60/120 Hz never accumulate rounding drift.
use super::{SAMPLES, SECOND};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_EVENT, WAIT_FAILED},
    System::Threading::{CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, SYNCHRONIZATION_SYNCHRONIZE, TIMER_MODIFY_STATE},
    UI::WindowsAndMessaging::{MsgWaitForMultipleObjectsEx, MWMO_INPUTAVAILABLE, QS_KEY, QS_MOUSEBUTTON, QS_POSTMESSAGE, QS_SENDMESSAGE},
};

/// One reusable timer per recording. Stop, pause and shutdown can wake the
/// worker early. Batch raw mouse movement until the next frame as before.
pub(super) struct FrameTimer(Option<HANDLE>);

impl FrameTimer {
    pub(super) fn new() -> Self {
        let access = SYNCHRONIZATION_SYNCHRONIZE | TIMER_MODIFY_STATE;
        Self(unsafe { CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, access.0) }.ok())
    }

    fn wait_event(&self, delay: Duration) -> WAIT_EVENT {
        let Some(timer) = self.0 else { return WAIT_FAILED };
        let ticks = -(delay.as_nanos().div_ceil(100) as i64);
        let timeout = delay.as_millis() as u32 + 1;
        let commands = QS_KEY | QS_MOUSEBUTTON | QS_POSTMESSAGE | QS_SENDMESSAGE;
        unsafe {
            if SetWaitableTimer(timer, &ticks, 0, None, None, false).is_err() {
                return WAIT_FAILED;
            }
            MsgWaitForMultipleObjectsEx(Some(&[timer]), timeout, commands, MWMO_INPUTAVAILABLE)
        }
    }

    pub(super) fn wait(&self, delay: Duration) {
        if self.wait_event(delay) == WAIT_FAILED {
            // Preserve the polling fallback if a timer is unavailable.
            std::thread::sleep(delay.min(Duration::from_millis(15)));
        }
    }
}

impl Drop for FrameTimer {
    fn drop(&mut self) {
        if let Some(timer) = self.0 {
            let _ = unsafe { CloseHandle(timer) };
        }
    }
}

pub(super) struct Timeline {
    started: Instant,
    paused: Option<Instant>,
    fps: i64,
    tick: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Frame {
    pub at: i64,
    pub duration: i64,
    pub samples: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Due {
    Paused,
    Wait(Duration),
    Frame(Frame),
    Interrupted,
}

impl Timeline {
    pub fn new(started: Instant, fps: u32) -> Self {
        Self { started, fps: i64::from(fps), paused: None, tick: 0 }
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        self.paused.unwrap_or(now).saturating_duration_since(self.started)
    }

    pub fn paused(&self) -> bool {
        self.paused.is_some()
    }

    pub fn pause(&mut self, now: Instant) {
        self.paused.get_or_insert(now);
    }

    pub fn resume(&mut self, now: Instant) {
        if let Some(at) = self.paused.take() {
            self.started += now.saturating_duration_since(at);
        }
    }

    /// Compare with the first frame we still owe, excluding deliberate pauses.
    /// This must also be checked before Stop or Pause can hide a capture gap.
    pub fn interrupted(&self, now: Instant) -> bool {
        let at = self.tick * SECOND / self.fps;
        !self.paused() && self.elapsed(now).as_nanos() / 100 >= (at + 2 * SECOND) as u128
    }

    pub fn due(&mut self, now: Instant) -> Due {
        if self.paused() {
            return Due::Paused;
        }
        let elapsed = (self.elapsed(now).as_nanos() / 100) as i64;
        let at = self.tick * SECOND / self.fps;
        if elapsed < at {
            return Due::Wait(Duration::from_nanos((at - elapsed) as u64 * 100));
        }
        // Don't queue a burst of duplicate frames or unbounded audio after a
        // slow capture, laptop sleep or an unavailable desktop.
        if self.interrupted(now) {
            return Due::Interrupted;
        }
        let next = ((elapsed + 1) * self.fps - 1) / SECOND + 1;
        Due::Frame(self.advance(next))
    }

    /// Pause and Stop can arrive after a slow write but before the next
    /// capture. Hold the already captured picture through that interval.
    /// At an exact frame boundary the exclusive end owes no extra frame.
    pub fn hold_until(&mut self, now: Instant) -> Option<Frame> {
        if self.tick == 0 || self.paused() || self.interrupted(now) {
            return None;
        }
        let elapsed = (self.elapsed(now).as_nanos() / 100) as i64;
        if elapsed <= self.tick * SECOND / self.fps {
            return None;
        }
        let next = (elapsed * self.fps + SECOND - 1) / SECOND;
        Some(self.advance(next))
    }

    fn advance(&mut self, next: i64) -> Frame {
        let at = self.tick * SECOND / self.fps;
        let duration = next * SECOND / self.fps - at;
        let samples = ((next - self.tick) * i64::from(SAMPLES) / self.fps) as usize;
        self.tick = next;
        Frame { at, duration, samples }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queued_command_interrupts_the_timer_without_consuming_the_message() -> windows::core::Result<()> {
        use windows::Win32::{
            Foundation::{LPARAM, WAIT_OBJECT_0, WPARAM},
            System::Threading::GetCurrentThreadId,
            UI::WindowsAndMessaging::{PeekMessageW, PostThreadMessageW, MSG, PM_REMOVE, WM_APP},
        };
        let timer = FrameTimer::new();
        let mut msg = MSG::default();
        let command = WM_APP + 37;
        unsafe {
            let _ = PeekMessageW(&mut msg, None, command, command, PM_REMOVE);
            PostThreadMessageW(GetCurrentThreadId(), command, WPARAM(0), LPARAM(0))?;
            let wake = timer.wait_event(Duration::from_secs(2));
            assert!(PeekMessageW(&mut msg, None, command, command, PM_REMOVE).as_bool());
            assert_eq!(wake.0, WAIT_OBJECT_0.0 + 1);
            assert_eq!(FrameTimer(None).wait_event(Duration::ZERO), WAIT_FAILED);
        }
        Ok(())
    }

    #[test]
    fn idle_wait_goes_directly_to_the_next_frame_at_each_rate() {
        let start = Instant::now();
        for fps in [20, 30, 60, 120] {
            let mut clock = Timeline::new(start, fps);
            let Due::Frame(frame) = clock.due(start) else { panic!("missing first frame") };
            let interval = Duration::from_nanos(frame.duration as u64 * 100);
            assert_eq!(clock.due(start), Due::Wait(interval));
            let early = Duration::from_millis(3);
            assert_eq!(clock.due(start + early), Due::Wait(interval - early));
            assert!(matches!(clock.due(start + interval), Due::Frame(_)));
        }
    }

    #[test]
    fn repeated_pauses_never_add_samples_or_rounding_error() {
        for fps in [20, 30, 60, 120] {
            let mut origin = Instant::now();
            let mut clock = Timeline::new(origin, fps);
            let (mut total, mut pcm) = (0, 0);
            for i in 0..fps * 10 {
                let at = origin + Duration::from_nanos(i as u64 * 1_000_000_000 / fps as u64);
                if i % 17 == 0 {
                    let delay = Duration::from_millis(12_345);
                    clock.pause(at);
                    assert_eq!(clock.elapsed(at + delay), clock.elapsed(at));
                    assert_eq!(clock.due(at + delay), Due::Paused);
                    clock.resume(at + delay);
                    origin += delay;
                }
                let now = origin + Duration::from_nanos(i as u64 * 1_000_000_000 / fps as u64);
                let Due::Frame(frame) = clock.due(now) else { panic!("missing frame {i}") };
                assert_eq!(frame.at, total);
                total += frame.duration;
                pcm += frame.samples;
                assert!(matches!(clock.due(now), Due::Wait(_)));
            }
            assert_eq!((total, pcm), (10 * SECOND, 480_000));
        }
    }

    #[test]
    fn closing_a_slow_frame_never_uses_a_post_pause_picture_for_the_gap() {
        let start = Instant::now();
        let mut clock = Timeline::new(start, 20);
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(clock.hold_until(at(20)), None);
        assert!(matches!(clock.due(start), Due::Frame(_)));
        assert_eq!(clock.hold_until(at(50)), None);
        assert_eq!(clock.hold_until(at(150)), Some(Frame { at: 500_000, duration: 1_000_000, samples: 4800 }));
        assert_eq!(clock.hold_until(at(150)), None);
        clock.pause(at(150));
        assert_eq!(clock.hold_until(at(3150)), None);
        clock.resume(at(3150));
        assert_eq!(clock.due(at(3150)), Due::Frame(Frame { at: 1_500_000, duration: 500_000, samples: 2400 }));
        assert_eq!(clock.hold_until(at(3210)), Some(Frame { at: 2_000_000, duration: 500_000, samples: 2400 }));
        assert_eq!(clock.hold_until(at(7200)), None);
    }

    #[test]
    fn slow_frames_keep_real_time_and_sleep_ends_the_stream() {
        let now = Instant::now();
        let mut clock = Timeline::new(now, 60);
        assert_eq!(clock.due(now + Duration::from_millis(90)), Due::Frame(Frame { at: 0, duration: 1_000_000, samples: 4800 }));
        assert_eq!(clock.due(now + Duration::from_secs(4)), Due::Interrupted);
    }
}
