//! The video and WASAPI clocks share a single timeline in 100 ns units.
//! Keep whole frame indices, so 30/60/120 Hz never accumulate rounding drift.
use super::{SAMPLES, SECOND};
use std::time::{Duration, Instant};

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

    pub fn due(&mut self, now: Instant) -> Due {
        let poll = Duration::from_millis(15);
        if self.paused() {
            return Due::Wait(poll);
        }
        let elapsed = (self.elapsed(now).as_nanos() / 100) as i64;
        let at = self.tick * SECOND / self.fps;
        if elapsed < at {
            return Due::Wait(poll.min(Duration::from_nanos((at - elapsed) as u64 * 100)));
        }
        // Don't queue a burst of duplicate frames or unbounded audio after a
        // slow capture, laptop sleep or an unavailable desktop.
        let next = ((elapsed + 1) * self.fps - 1) / SECOND + 1;
        if next - self.tick > self.fps * 2 {
            return Due::Interrupted;
        }
        let duration = next * SECOND / self.fps - at;
        let samples = ((next - self.tick) * i64::from(SAMPLES) / self.fps) as usize;
        self.tick = next;
        Due::Frame(Frame { at, duration, samples })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                    assert!(matches!(clock.due(at + delay), Due::Wait(_)));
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
    fn slow_frames_keep_real_time_and_sleep_ends_the_stream() {
        let now = Instant::now();
        let mut clock = Timeline::new(now, 60);
        assert_eq!(clock.due(now + Duration::from_millis(90)), Due::Frame(Frame { at: 0, duration: 1_000_000, samples: 4800 }));
        assert_eq!(clock.due(now + Duration::from_secs(4)), Due::Interrupted);
    }
}
