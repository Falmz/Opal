//! Both endpoints mix into the same reusable PCM window. A gap costs no
//! additional storage, and each stream has its own next expected frame.
use super::{CHANNELS, MAX_PACKET_FRAMES, RATE};
use crate::record::SECOND;
use windows::core::{Error, Result};
use windows::Win32::Foundation::{E_INVALIDARG, E_OUTOFMEMORY};
use windows::Win32::Media::Audio::{AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR};

// A slow encoder may have consumed just 50 ms of video when the audio
// endpoint already has packets at 400 ms. Keep anything within the video
// stall limit plus the device buffer. Only grow the vector for actual data.
const TAIL: usize = RATE as usize * 2 + RATE as usize / 4;
const JITTER: i128 = RATE as i128 / 500; // 2 ms

#[derive(Default)]
pub(super) struct Mix {
    anchor: i128,
    base: u64,
    next: [Option<u64>; 2],
    first: u64,
    frames: usize,
    // Sample index of the first unconsumed stereo frame. Keep the output
    // contiguous for the encoder without sliding the tail on every pull.
    head: usize,
    pcm: Vec<i16>,
}

impl Mix {
    pub(super) fn reset(&mut self, base: u64, anchor: i128) {
        self.anchor = anchor;
        self.base = base;
        self.next = [None; 2];
        self.first = 0;
        self.frames = 0;
        self.head = 0;
        self.pcm.clear();
    }

    pub(super) fn prepare(&mut self, first: u64, frames: usize) -> Result<()> {
        // The video clock interrupts after two seconds without a frame.
        // Allow some headroom for the last grab and delayed audio delivery.
        if first < self.first || frames > MAX_PACKET_FRAMES as usize || first.checked_add((frames + TAIL) as u64).is_none() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        // Reserve before borrowing any WASAPI buffers. Keep only the portion
        // of a packet following this pull, never a queue of old packets.
        // A single extra frame should not double the entire look-ahead
        // buffer. Grow in 100 ms steps and reuse that space across pauses.
        if (frames + TAIL) * CHANNELS > self.pcm.capacity() {
            let capacity = (frames.next_multiple_of(RATE as usize / 10) + TAIL) * CHANNELS;
            self.pcm.try_reserve_exact(capacity - self.pcm.len()).map_err(|_| Error::from_hresult(E_OUTOFMEMORY))?;
        }
        let available = (self.pcm.len() - self.head) / CHANNELS;
        let consumed = first - self.first;
        if consumed >= available as u64 {
            self.pcm.clear();
            self.head = 0;
        } else {
            self.head += consumed as usize * CHANNELS;
        }
        self.first = first;
        self.frames = frames;
        self.extend_to(frames * CHANNELS);
        Ok(())
    }

    fn extend_to(&mut self, samples: usize) {
        if self.head + samples <= self.pcm.len() {
            return;
        }
        // Both prepare and packet are bounded by the reservation above.
        // Compact only if the next write would run past the allocation.
        debug_assert!(samples <= self.pcm.capacity());
        if self.head + samples > self.pcm.capacity() {
            self.pcm.drain(..self.head);
            self.head = 0;
        }
        self.pcm.resize(self.head + samples, 0);
    }

    pub(super) fn output(&self) -> &[i16] {
        &self.pcm[self.head..self.head + self.frames * CHANNELS]
    }

    pub(super) fn packet(&mut self, source: usize, qpc: u64, flags: u32, frames: u32, bytes: &[u8]) {
        let expected = self.next[source].map(i128::from);
        let floor = i128::from(self.first.max(self.base));
        let limit = i128::from(self.first) + (self.frames + TAIL) as i128;
        // GetBuffer stamps the first frame in 100 ns units. Signed arithmetic
        // lets a packet straddle Start without playing its pre-start prefix.
        let at = if qpc == 0 || flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 {
            expected.unwrap_or(floor).max(floor)
        } else {
            let delta = (i128::from(qpc) - self.anchor) * i128::from(RATE);
            let round = if delta < 0 { 0 } else { i128::from(SECOND / 2) };
            let observed = i128::from(self.base) + (delta + round).div_euclid(i128::from(SECOND));
            let continuous = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 == 0 && qpc as i128 >= self.anchor;
            expected.filter(|next| continuous && (observed - next).abs() <= JITTER).unwrap_or(observed)
        };
        // Trim already mixed frames on a backwards jump. A forward jump
        // simply leaves the missing interval silent, including after stalls.
        let start = at.max(floor).max(expected.unwrap_or(floor));
        let end = (at + i128::from(frames)).min(limit);
        if end <= start {
            return;
        }
        self.next[source] = Some(end as u64);
        if bytes.is_empty() {
            return; // A silent packet advances its own clock without muting the other input.
        }
        let from = (start - i128::from(self.first)) as usize * CHANNELS;
        let to = (end - i128::from(self.first)) as usize * CHANNELS;
        self.extend_to(to);
        let skip = (start - at) as usize * CHANNELS * size_of::<i16>();
        let samples = bytes[skip..].as_chunks::<2>().0.iter().copied().map(i16::from_le_bytes);
        for (dest, sample) in self.pcm[self.head + from..self.head + to].iter_mut().zip(samples) {
            *dest = dest.saturating_add(sample);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 10_000_000;

    fn setup(frames: usize) -> Mix {
        let mut mix = Mix::default();
        mix.reset(0, NOW.into());
        mix.prepare(0, frames).unwrap();
        mix
    }

    fn pcm(samples: &[i16]) -> Vec<u8> {
        samples.iter().copied().flat_map(i16::to_le_bytes).collect()
    }

    #[test]
    fn packets_can_span_multiple_pulls_with_silent_tail() {
        let mut mix = setup(2);
        let capacity = mix.pcm.capacity();
        mix.packet(0, NOW, 0, 3, &pcm(&[1, 2, 3, 4, 5, 6]));
        assert_eq!(mix.output(), [1, 2, 3, 4]);
        mix.prepare(2, 2).unwrap();
        assert_eq!(mix.output(), [5, 6, 0, 0]);
        mix.prepare(4, 1).unwrap();
        assert_eq!(mix.output(), [0, 0]);
        assert_eq!(mix.pcm.capacity(), capacity);
    }

    #[test]
    fn jitter_and_pauses_reuse_one_allocation_across_a_long_recording() {
        let mut mix = setup(480);
        let capacity = mix.pcm.capacity();
        let mut first = 0;
        // Simulate 30 minutes at 50 pulls/s, alternating the block length.
        // An early packet for the following block must survive compaction
        // but never leak across the next pause.
        let marker = pcm(&[321, -321]);
        for i in 0..90_000 {
            let frames = if i % 2 == 0 { 959 } else { 961 };
            let resume = i % 3_000 == 0;
            if resume {
                mix.reset(first, NOW.into());
            }
            mix.prepare(first, frames).unwrap();
            let expected = if resume { [0, 0] } else { [321, -321] };
            assert_eq!(mix.output()[..2], expected);
            assert_eq!(mix.output().len(), frames * CHANNELS);
            assert_eq!(mix.pcm.capacity(), capacity);
            first += frames as u64;
            let at = NOW + (first - mix.base) * SECOND as u64 / u64::from(RATE);
            mix.packet(0, at, 0, 1, &marker);
        }
        assert_eq!(first, u64::from(RATE) * 30 * 60);
    }

    #[test]
    fn larger_pulls_grow_only_to_the_next_reservation_step() {
        let mut mix = setup(480);
        let step = RATE as usize / 10;
        for frames in [step, step + 1, step * 2, RATE as usize * 2, MAX_PACKET_FRAMES as usize] {
            mix.prepare(0, frames).unwrap();
            assert!(mix.pcm.capacity() >= (frames + TAIL) * CHANNELS);
            assert!(mix.pcm.capacity() <= (frames + TAIL + step) * CHANNELS);
        }
        assert!(mix.prepare(0, MAX_PACKET_FRAMES as usize + 1).is_err());
    }

    #[test]
    fn rolling_stereo_window_keeps_future_samples_across_compaction_and_pause() {
        const BLOCK: usize = 480;
        let mut mix = setup(BLOCK);
        let capacity = mix.pcm.capacity();
        let mut compactions = 0;
        let mut previous = 0;
        // One endpoint runs two blocks ahead. The other arrives just in time.
        // Mark both ends of each block so copying stale samples into gaps fails.
        for i in 0..600 {
            mix.prepare(i * BLOCK as u64, BLOCK).unwrap();
            let at = NOW + i * 100_000;
            let marker = i as i16 + 1;
            mix.packet(0, at + 200_000, 0, 1, &pcm(&[marker, -marker]));
            mix.packet(1, at + 99_792, 0, 1, &pcm(&[-marker, marker]));
            let out = mix.output();
            let delayed = (marker - 2).max(0);
            assert_eq!(out[..2], [delayed, -delayed]);
            assert_eq!(out[out.len() - 2..], [-marker, marker]);
            assert!(out[2..out.len() - 2].iter().all(|&s| s == 0));
            assert_eq!(capacity, mix.pcm.capacity());
            if mix.head < previous {
                compactions += 1;
            }
            previous = mix.head;
        }
        assert!(compactions > 0 && compactions < 10);
        mix.reset(600 * BLOCK as u64, NOW.into());
        mix.prepare(600 * BLOCK as u64, BLOCK).unwrap();
        assert!(mix.output().iter().all(|&s| s == 0));
    }

    #[test]
    fn skipped_blocks_clear_consumed_audio_even_after_a_partial_pull() {
        let mut mix = setup(2);
        mix.packet(0, NOW, 0, 4, &pcm(&[1, 2, 3, 4, 5, 6, 7, 8]));
        mix.prepare(1, 2).unwrap();
        assert_eq!(mix.output(), [3, 4, 5, 6]);
        mix.prepare(10, 4).unwrap();
        assert_eq!(mix.output(), [0; 8]);
        mix.packet(1, 0, 0, 1, &pcm(&[9, 10]));
        assert_eq!(mix.output(), [9, 10, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn microphone_preserves_stereo_and_clips_instead_of_wrapping() {
        let mut mix = setup(3);
        mix.packet(0, NOW, 0, 3, &pcm(&[32_000, -32_000, 45, -10, 1, 2]));
        mix.packet(1, NOW, 0, 2, &pcm(&[1_000, -1_000, 5, 20]));
        mix.packet(1, 0, 0, 1, &[]);
        assert_eq!(mix.output(), [i16::MAX, i16::MIN, 50, 10, 1, 2]);
    }

    #[test]
    fn delayed_packets_keep_their_time_and_gaps_stay_silent() {
        let mut mix = setup(2400);
        mix.packet(0, NOW + 50_000, 0, 1, &pcm(&[1, 2]));
        mix.packet(0, NOW + 400_000, 0, 1, &pcm(&[3, 4]));
        assert_eq!(&mix.output()[480..482], &[1, 2]);
        assert_eq!(&mix.output()[3840..3842], &[3, 4]);
        assert_eq!(mix.output().iter().filter(|s| **s != 0).count(), 4);
    }

    #[test]
    fn a_slow_first_frame_does_not_discard_later_audio_already_in_the_device_queue() {
        let mut mix = setup(2400);
        mix.packet(0, NOW + 3_500_000, 0, 1, &pcm(&[7, 8]));
        assert!(mix.output().iter().all(|&s| s == 0));
        mix.prepare(2400, 16_800).unwrap();
        assert_eq!(&mix.output()[28_800..28_802], &[7, 8]);
        assert_eq!(mix.output().iter().filter(|s| **s != 0).count(), 2);
    }

    #[test]
    fn small_jitter_is_contiguous_and_invalid_times_are_bounded() {
        let mut mix = setup(5);
        mix.packet(0, NOW, 0, 1, &pcm(&[1, 2]));
        mix.packet(0, NOW + 500, 0, 1, &pcm(&[3, 4]));
        mix.packet(0, u64::MAX, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32, 1, &pcm(&[5, 6]));
        mix.packet(0, u64::MAX, 0, 1, &pcm(&[7, 8]));
        mix.packet(0, 0, 0, 1, &[]);
        mix.packet(0, 0, 0, 1, &pcm(&[9, 10]));
        assert_eq!(mix.output(), [1, 2, 3, 4, 5, 6, 0, 0, 9, 10]);
        assert!(mix.prepare(u64::MAX, 1).is_err());
        assert!(mix.prepare(5, usize::MAX).is_err());
    }

    #[test]
    fn discontinuity_keeps_a_real_gap_and_overlaps_do_not_double_mix() {
        let mut mix = setup(6);
        let gap = AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32;
        mix.packet(0, NOW, 0, 1, &pcm(&[1, 2]));
        mix.packet(0, NOW + 625, gap, 2, &pcm(&[3, 4, 5, 6]));
        mix.packet(0, NOW + 833, gap, 2, &pcm(&[7, 8, 9, 10]));
        assert_eq!(mix.output(), [1, 2, 0, 0, 0, 0, 3, 4, 5, 6, 9, 10]);
    }

    #[test]
    fn resume_discards_previous_tail_and_trims_packets_crossing_start() {
        let mut mix = setup(1);
        mix.packet(0, NOW, 0, 3, &pcm(&[1, 2, 3, 4, 5, 6]));
        mix.reset(4800, i128::from(NOW * 2));
        mix.prepare(4799, 3).unwrap();
        mix.packet(0, NOW, 0, 1, &pcm(&[7, 8]));
        mix.packet(0, NOW * 2 - 200, 0, 2, &pcm(&[9, 10, 11, 12]));
        assert_eq!(mix.output(), [0, 0, 11, 12, 0, 0]);
    }
}
