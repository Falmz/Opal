//! Timing shared by screen recording and synthetic checks. All positions are
//! absolute, so rounding one timestamp never changes the next one.
use std::time::Duration;

pub const PCM_RATE: u32 = 48_000;
pub const TICKS_PER_SECOND: i64 = 10_000_000;

/// Nominal video rate as reported by a media file. The editor displays
/// milliseconds but moves on an absolute frame grid, including at 29.97 Hz.
#[derive(Clone, Copy, Debug)]
pub struct FrameRate {
    frames: u64,
    millis: u64,
}

impl FrameRate {
    pub fn new(numerator: u32, denominator: u32) -> Self {
        let frames = u64::from(numerator.max(1));
        // The native controls have millisecond resolution. Keep a usable
        // line step for files with missing or out-of-range metadata.
        let millis = (1000 * u64::from(denominator)).clamp(frames, frames * 1000);
        Self { frames, millis }
    }

    pub fn min_ms(self) -> u64 {
        self.millis / self.frames
    }

    /// Round a complete final frame in the same direction as a slider step.
    /// Otherwise 121 frames at 120 Hz end at 1009 ms and the first Left
    /// only moves to 1008 ms, another spelling of the same end position.
    /// For an arbitrary tail keep the fractional last millisecond accessible.
    pub fn end_ms(self, ticks: i64) -> u64 {
        const UNIT: u64 = (TICKS_PER_SECOND / 1000) as u64;
        let length = ticks.max(0) as u64;
        let period = u128::from(self.millis) * u128::from(UNIT);
        let frames = u128::from(self.frames);
        // Compare in native ticks first. A small muxing error can put
        // the frame and the clip end on opposite sides of a half-ms.
        let index = (u128::from(length) * frames + period / 2) / period;
        if index > 0 && (index * period / frames).abs_diff(u128::from(length)) <= u128::from(UNIT / 2) {
            self.timestamp(index)
        } else {
            length.div_ceil(UNIT)
        }
    }

    fn nearest(self, ms: u64) -> u128 {
        (u128::from(ms) * u128::from(self.frames) + u128::from(self.millis / 2)) / u128::from(self.millis)
    }

    fn timestamp(self, index: u128) -> u64 {
        let ms = (index * u128::from(self.millis) + u128::from(self.frames / 2)) / u128::from(self.frames);
        ms.min(u128::from(u64::MAX)) as u64
    }

    pub fn adjacent(self, ms: u64, forward: bool) -> u64 {
        let index = self.nearest(ms);
        let here = self.timestamp(index);
        match forward {
            true if here <= ms => self.timestamp(index + 1),
            false if here >= ms => self.timestamp(index.saturating_sub(1)),
            _ => here,
        }
    }

    /// Round the interval once. Subtracting two rounded fields can add
    /// or lose a millisecond when both boundaries fall on frame times.
    pub fn interval_ms(self, start: u64, end: u64) -> u64 {
        const UNIT: u64 = (TICKS_PER_SECOND / 1000) as u64;
        let length = self.ticks(end).saturating_sub(self.ticks(start)).max(0) as u64;
        (length + UNIT / 2) / UNIT
    }

    /// Two rounded time fields can be a millisecond further apart than
    /// the video boundaries. Compare the actual interval to one frame.
    pub fn contains_frame(self, start: u64, end: u64) -> bool {
        let period = self.millis * (TICKS_PER_SECOND / 1000) as u64 / self.frames;
        self.ticks(end) - self.ticks(start) >= period as i64
    }

    /// Recover a frame boundary rounded for the time fields. Other typed
    /// millisecond values stay exact. In particular 8 and 992 at 120 Hz
    /// should exclude the first and last frame, not keep a slice of each.
    pub fn ticks(self, ms: u64) -> i64 {
        let frame = self.nearest(ms);
        let ticks_per_ms = (TICKS_PER_SECOND / 1000) as u128;
        let ticks = if self.timestamp(frame) == ms { frame * u128::from(self.millis) * ticks_per_ms / u128::from(self.frames) } else { u128::from(ms) * ticks_per_ms };
        ticks.min(i64::MAX as u128) as i64
    }
}

/// A PCM frame contains one sample for each channel.
pub fn pcm_frame(elapsed: Duration) -> u64 {
    elapsed.as_secs() * u64::from(PCM_RATE) + u64::from(elapsed.subsec_nanos()) * u64::from(PCM_RATE) / 1_000_000_000
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioBlock {
    pub first: u64,
    pub frames: usize,
    pub at: i64,
    pub duration: i64,
}

#[derive(Default)]
pub struct AudioTimeline {
    video_end: u64,
    written: u64,
}

impl AudioTimeline {
    /// Account for a video interval before submitting its matching PCM.
    pub fn add_video(&mut self, frames: usize) {
        self.video_end += frames as u64;
    }

    /// A frame grabbed at t=0 describes *future* video. Leave two or three
    /// audio packet periods for the matching samples to arrive, without
    /// shifting their timestamps or holding a second video frame in memory.
    pub fn ready(&mut self, elapsed: Duration) -> Option<AudioBlock> {
        let available = pcm_frame(elapsed.saturating_sub(Duration::from_millis(25)));
        if available.saturating_sub(self.written) < u64::from(PCM_RATE) / 100 {
            return None;
        }
        self.take(available)
    }

    /// Flush available samples up to a pause or stop. On resume the next
    /// block starts exactly here, even if the pause was in the middle of a frame.
    pub fn cut(&mut self, elapsed: Duration) -> Option<AudioBlock> {
        self.take(pcm_frame(elapsed))
    }

    /// Only the fraction of the final video frame after Stop needs silence.
    pub fn padding(&mut self) -> Option<AudioBlock> {
        self.take(self.video_end)
    }

    fn take(&mut self, until: u64) -> Option<AudioBlock> {
        let first = self.written;
        let end = until.min(self.video_end);
        if end <= first {
            return None;
        }
        let ticks = |frame: u64| (u128::from(frame) * TICKS_PER_SECOND as u128 / u128::from(PCM_RATE)) as i64;
        self.written = end;
        Some(AudioBlock { first, frames: (end - first) as usize, at: ticks(first), duration: ticks(end) - ticks(first) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stepping_one_second_never_accumulates_millisecond_rounding() {
        for fps in [20, 30, 60, 120] {
            let rate = FrameRate::new(fps, 1);
            let mut cursor = 0;
            for _ in 0..fps {
                let next = rate.adjacent(cursor, true);
                assert!(next - cursor >= rate.min_ms());
                assert_eq!(rate.adjacent(next, false), cursor);
                cursor = next;
            }
            assert_eq!(cursor, 1000);
        }
    }

    #[test]
    fn the_first_left_step_always_removes_a_full_final_frame() {
        for fps in [20, 30, 60, 120] {
            let rate = FrameRate::new(fps, 1);
            for frames in 1..=fps * 2 {
                let at = |i| i64::from(i) * TICKS_PER_SECOND / i64::from(fps);
                let end = rate.end_ms(at(frames));
                let prev = rate.adjacent(end, false);
                assert_eq!(rate.ticks(prev), at(frames - 1));
                assert_eq!(rate.adjacent(prev, true), end);
            }
        }
        let rate = FrameRate::new(120, 1);
        assert_eq!(rate.end_ms(10_083_333), 1008);
        assert_eq!(rate.end_ms(10_083_333 + 2), 1008);
        assert_eq!(rate.end_ms(1), 1);
        assert_eq!(rate.end_ms(0), 0);
    }

    #[test]
    fn fractional_rates_tolerate_container_rounding_across_a_half_millisecond() {
        for fps in [30_000, 60_000] {
            let rate = FrameRate::new(fps, 1001);
            assert_eq!(rate.end_ms(1_335_100), 133);
            assert_eq!(rate.end_ms(1_340_000), 134);
        }
    }

    #[test]
    fn a_one_frame_selection_uses_the_unrounded_boundaries() {
        for fps in [20, 30, 60, 120, 30_000, 60_000] {
            let rate = FrameRate::new(fps, if fps >= 1000 { 1001 } else { 1 });
            let mut start = 0;
            for _ in 0..240 {
                let end = rate.adjacent(start, true);
                assert!(rate.contains_frame(start, end));
                assert!(!rate.contains_frame(start + 1, end));
                assert!(!rate.contains_frame(start, end - 1));
                start = end;
            }
        }
    }

    #[test]
    fn frame_steps_handle_fractional_rates_and_manually_typed_times() {
        let rate = FrameRate::new(30_000, 1001);
        assert_eq!((0..30_000).fold(0, |t, _| rate.adjacent(t, true)), 1_001_000);
        let rate = FrameRate::new(120, 1);
        assert_eq!(rate.ticks(8), TICKS_PER_SECOND / 120);
        assert_eq!(rate.ticks(992), 119 * TICKS_PER_SECOND / 120);
        assert_eq!(rate.interval_ms(8, 992), 983);
        assert_eq!(rate.interval_ms(502, 709), 207);
        assert_eq!(rate.ticks(502), 5_020_000);
        assert_eq!(rate.adjacent(502, false), 500);
        assert_eq!(rate.adjacent(502, true), 508);
        assert_eq!(rate.adjacent(0, false), 0);
        assert_eq!(rate.adjacent(u64::MAX, true), u64::MAX);
        assert_eq!(FrameRate::new(0, 0).min_ms(), 1);
    }

    #[test]
    fn a_pulse_at_five_ms_stays_at_five_ms_on_a_twenty_fps_timeline() {
        let mut line = AudioTimeline::default();
        let mut out = Vec::new();
        for ms in [0, 50, 100] {
            line.add_video(2400);
            if let Some(block) = line.ready(Duration::from_millis(ms)) {
                assert!(ms >= 50);
                assert_eq!(block.first as usize, out.len());
                out.extend((0..block.frames).map(|i| u8::from(block.first + i as u64 == 240)));
            }
        }
        assert_eq!(out.iter().position(|&n| n == 1), Some(240));
        assert_eq!(out.len(), 3600);
    }

    #[test]
    fn pausing_inside_a_frame_keeps_both_halves_and_only_stop_pads() {
        let mut line = AudioTimeline::default();
        line.add_video(2400);
        let before = line.cut(Duration::from_millis(17)).unwrap();
        assert_eq!((before.first, before.frames), (0, 816));
        assert!(line.cut(Duration::from_millis(17)).is_none());
        let after = line.cut(Duration::from_millis(42)).unwrap();
        assert_eq!((after.first, after.frames), (816, 1200));
        assert_eq!(after.at, before.duration);
        let pad = line.padding().unwrap();
        assert_eq!((pad.first, pad.frames), (2016, 384));
        assert_eq!(pad.at + pad.duration, TICKS_PER_SECOND / 20);
        assert!(line.padding().is_none());
    }

    #[test]
    fn audio_does_not_run_past_the_video_or_accumulate_rounding_errors() {
        for fps in [20, 30, 60, 120] {
            let mut line = AudioTimeline::default();
            let (mut pts, mut samples) = (0, 0);
            for frame in 0..fps * 5 {
                line.add_video((PCM_RATE / fps) as usize);
                let elapsed = Duration::from_nanos(u64::from(frame) * 1_000_000_000 / u64::from(fps));
                if let Some(block) = line.ready(elapsed) {
                    assert_eq!((block.at, block.first), (pts, samples));
                    pts += block.duration;
                    samples += block.frames as u64;
                }
            }
            let end = line.cut(Duration::from_secs(8)).unwrap();
            assert_eq!((end.at, end.first), (pts, samples));
            assert_eq!(pts + end.duration, TICKS_PER_SECOND * 5);
            assert_eq!(samples + end.frames as u64, u64::from(PCM_RATE) * 5);
            assert!(line.padding().is_none());
        }
    }
}
