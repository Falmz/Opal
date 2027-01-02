//! Shared-mode WASAPI capture for the lifetime of one recording.
//! The recording thread owns COM and drops both streams before CoUninitialize.
mod packets;
use super::AudioBlock;
use packets::Mix;
use windows::core::{Error, Result};
use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

const RATE: u32 = super::SAMPLES;
const CHANNELS: usize = 2;
const MAX_PACKETS_PER_PULL: usize = 256;
const MAX_PACKET_FRAMES: u32 = RATE * 3;
const FORMAT: WAVEFORMATEX =
    WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: CHANNELS as u16, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 4, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 };

pub(super) struct Sound {
    inputs: Inputs<Stream>,
    frequency: i64,
    mix: Mix,
}

trait Endpoint {
    fn read_into(&mut self, mix: &mut Mix, source: usize) -> Result<()>;
    fn stop_and_reset(&mut self) -> Result<()>;
}

struct Inputs<T> {
    system: T,
    microphone: Option<T>,
}

pub(super) struct Paused<'a> {
    pub(super) tail: Option<(AudioBlock, &'a [i16])>,
    pub(super) result: Result<()>,
}

impl<T: Endpoint> Inputs<T> {
    fn read_into(&mut self, mix: &mut Mix) -> Result<()> {
        let system = self.system.read_into(mix, 0);
        match &mut self.microphone {
            Some(mic) => system.and(mic.read_into(mix, 1)),
            None => system,
        }
    }

    fn submit(&mut self, mix: &mut Mix, block: AudioBlock, write: impl FnOnce(&[i16]) -> Result<()>) -> Result<()> {
        if block.frames == 0 {
            return Ok(());
        }
        mix.prepare(block.first, block.frames)?;
        let read = self.read_into(mix);
        if read.is_err() {
            // End capture before a potentially slow final write. The video
            // for this block was accepted, so keep the surviving endpoint
            // and any PCM queued before the disconnect. Never restart a mic.
            let _ = self.stop_clients();
        }
        write(mix.output())?;
        read
    }

    /// Attempt to stop both clients even when reading the final packet fails.
    /// Borrow the last block until submitted. Resume resets the mixer before
    /// the first new pull, so queued samples never cross a pause.
    fn pause<'a>(&mut self, mix: &'a mut Mix, block: Option<AudioBlock>) -> Paused<'a> {
        let mut tail = None;
        let mut result = Ok(());
        if let Some(b) = block.filter(|b| b.frames != 0) {
            result = mix.prepare(b.first, b.frames);
            if result.is_ok() {
                // Preserve the other endpoint and any samples already queued
                // even if one device disappears during the final read.
                result = self.read_into(mix);
                tail = Some((b, mix.output()));
            }
        }
        Paused { tail, result: result.and(self.stop_clients()) }
    }

    fn stop_clients(&mut self) -> Result<()> {
        let mut result = Ok(());
        for stream in self.microphone.iter_mut().chain([&mut self.system]) {
            // Still stop the other endpoint if this one was disconnected.
            result = result.and(stream.stop_and_reset());
        }
        result
    }
}

impl Sound {
    pub(super) fn open(mic: bool) -> Result<Self> {
        let mut frequency = 0;
        unsafe { QueryPerformanceFrequency(&mut frequency)? };
        if frequency <= 0 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let devices: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let system = Stream::open(&devices, eRender)?;
        let microphone = if mic { Some(Stream::open(&devices, eCapture)?) } else { None };
        Ok(Self { inputs: Inputs { system, microphone }, frequency, mix: Mix::default() })
    }

    pub(super) fn pause(&mut self, block: Option<AudioBlock>) -> Paused<'_> {
        self.inputs.pause(&mut self.mix, block)
    }

    pub(super) fn resume(&mut self, start_frame: u64) -> Result<()> {
        // Anchor once both prepared endpoints are running, immediately before
        // the video clock starts. Trim any audio captured during Start.
        let mut ticks = 0;
        let started = (|| unsafe {
            self.inputs.system.client.Start()?;
            if let Some(mic) = &self.inputs.microphone {
                mic.client.Start()?;
            }
            QueryPerformanceCounter(&mut ticks)
        })();
        if let Err(error) = started {
            let _ = self.inputs.stop_clients();
            return Err(error);
        }
        let qpc = i128::from(ticks) * i128::from(super::SECOND) / i128::from(self.frequency);
        self.mix.reset(start_frame, qpc);
        Ok(())
    }

    /// Absolute PCM frames on the video timeline, interleaved 16-bit stereo.
    pub(super) fn submit(&mut self, block: AudioBlock, write: impl FnOnce(&[i16]) -> Result<()>) -> Result<()> {
        self.inputs.submit(&mut self.mix, block, write)
    }
}

struct Stream {
    // WASAPI requires the capture service to be released before the client.
    capture: IAudioCaptureClient,
    client: IAudioClient,
    max_frames: u32,
}

// A producer may refill the endpoint while we are reading. Drain at most
// one buffer's worth (finishing the last packet) before letting the other
// endpoint, the video clock and the stop button run. Also bound tiny packets.
fn drain_packets(capacity: u32, mut read: impl FnMut() -> Result<u32>) -> Result<()> {
    let mut remaining = capacity.min(MAX_PACKET_FRAMES);
    if remaining == 0 {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    for _ in 0..MAX_PACKETS_PER_PULL {
        let frames = read()?;
        if frames == 0 || frames >= remaining {
            break;
        }
        remaining -= frames;
    }
    Ok(())
}

fn packet_bytes(frames: u32, capacity: u32) -> Result<usize> {
    if frames > capacity.min(MAX_PACKET_FRAMES) {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    Ok(frames as usize * CHANNELS * size_of::<i16>())
}

impl Stream {
    fn open(devices: &IMMDeviceEnumerator, flow: EDataFlow) -> Result<Self> {
        // Request the encoder's format from Windows, including channel mapping
        // for mono microphones and sample rate conversion for 44.1 kHz devices.
        let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if flow == eRender {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        unsafe {
            let device = devices.GetDefaultAudioEndpoint(flow, eMultimedia)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            // A quarter second of device buffering allows for occasional slow video frames.
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_500_000, 0, &FORMAT, None)?;
            let capture: IAudioCaptureClient = client.GetService()?;
            let max_frames = client.GetBufferSize()?;
            if max_frames == 0 {
                return Err(Error::from_hresult(E_INVALIDARG));
            }
            Ok(Self { capture, client, max_frames })
        }
    }
}

impl Endpoint for Stream {
    fn stop_and_reset(&mut self) -> Result<()> {
        unsafe { self.client.Stop().and_then(|_| self.client.Reset()) }
    }

    fn read_into(&mut self, mix: &mut Mix, source: usize) -> Result<()> {
        drain_packets(self.max_frames, || unsafe {
            // Loopback can deliver no packets while the desktop is silent.
            if self.capture.GetNextPacketSize()? == 0 {
                return Ok(0);
            }
            let mut data = std::ptr::null_mut();
            let mut frames = 0;
            let mut flags = 0;
            let mut qpc = 0;
            self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))?;
            if frames == 0 {
                return Ok(0);
            }
            let result = packet_bytes(frames, self.max_frames).and_then(|length| {
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let bytes = if silent {
                    &[][..]
                } else if data.is_null() {
                    return Err(Error::from_hresult(E_POINTER));
                } else {
                    // The client lends one complete stereo PCM packet until ReleaseBuffer.
                    std::slice::from_raw_parts(data, length)
                };
                mix.packet(source, qpc, flags, frames, bytes);
                Ok(frames)
            });
            self.capture.ReleaseBuffer(frames)?;
            result
        })
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// Feed timestamped stereo packets through the same mixer as both WASAPI
/// endpoints, without opening a device or depending on real-time scheduling.
#[cfg(test)]
#[derive(Default)]
pub(super) struct Synthetic(Mix);

#[cfg(test)]
impl Synthetic {
    pub(super) fn resume(&mut self, frame: u64, wall_ms: u64) {
        self.0.reset(frame, i128::from(wall_ms) * 10_000);
    }

    pub(super) fn pull(&mut self, block: super::AudioBlock, packets: &[(usize, u64)]) -> Result<&[i16]> {
        self.0.prepare(block.first, block.frames)?;
        for &(source, wall_ms) in packets {
            let mut burst = Vec::with_capacity(384 * 4);
            for i in 0..384 {
                let sample = if i % 48 < 24 { 16_000i16 } else { -16_000i16 };
                for _ in 0..CHANNELS {
                    burst.extend(sample.to_le_bytes());
                }
            }
            self.0.packet(source, wall_ms * 10_000, 0, 384, &burst);
        }
        Ok(self.0.output())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Device {
        fail_read: bool,
        fail_stop: bool,
        stops: usize,
    }

    impl Endpoint for Device {
        fn read_into(&mut self, mix: &mut Mix, source: usize) -> Result<()> {
            if self.fail_read {
                return Err(Error::from_hresult(E_POINTER));
            }
            let sample = source as u8 + 1;
            mix.packet(source, 0, 0, 2, &[sample, 0, 0, 0, 90, 0, 90, 0]);
            Ok(())
        }

        fn stop_and_reset(&mut self) -> Result<()> {
            self.stops += 1;
            if self.fail_stop {
                return Err(Error::from_hresult(E_INVALIDARG));
            }
            Ok(())
        }
    }

    const LAST: AudioBlock = AudioBlock { first: 0, frames: 1, at: 0, duration: 208 };

    #[test]
    fn disconnect_during_recording_writes_queued_and_surviving_pcm_once_then_reports_the_error() {
        for system_lost in [false, true] {
            let mut inputs = Inputs { system: Device::default(), microphone: Some(Device::default()) };
            let mut mix = Mix::default();
            inputs
                .submit(&mut mix, LAST, |pcm| {
                    assert_eq!(pcm, [3, 0]);
                    Ok(())
                })
                .unwrap();
            assert_eq!(inputs.system.stops, 0);
            assert_eq!(inputs.microphone.as_ref().unwrap().stops, 0);
            inputs.system.fail_read = system_lost;
            inputs.microphone.as_mut().unwrap().fail_read = !system_lost;
            let mut emitted = Vec::new();
            let result = inputs.submit(&mut mix, AudioBlock { first: 1, frames: 2, ..LAST }, |pcm| {
                emitted.extend_from_slice(pcm);
                Ok(())
            });
            assert_eq!(result.unwrap_err().code(), E_POINTER);
            assert_eq!(emitted, [180, 180, if system_lost { 2 } else { 1 }, 0]);
            assert_eq!(inputs.system.stops, 1);
            assert_eq!(inputs.microphone.unwrap().stops, 1);
        }
    }

    #[test]
    fn invalid_or_empty_blocks_do_not_submit_stale_samples() -> Result<()> {
        let mut inputs = Inputs { system: Device::default(), microphone: None };
        let mut mix = Mix::default();
        inputs.submit(&mut mix, LAST, |_| Ok(()))?;
        inputs.submit(&mut mix, AudioBlock { frames: 0, ..LAST }, |_| panic!("empty block"))?;
        let result = inputs.submit(&mut mix, AudioBlock { first: u64::MAX, ..LAST }, |_| panic!("invalid range"));
        assert_eq!(result.unwrap_err().code(), E_INVALIDARG);
        Ok(())
    }

    #[test]
    fn pause_stops_both_devices_on_read_failure_or_without_a_tail() -> Result<()> {
        let mut inputs = Inputs { system: Device::default(), microphone: Some(Device { fail_read: true, ..Default::default() }) };
        let mut mix = Mix::default();
        let paused = inputs.pause(&mut mix, Some(LAST));
        assert_eq!(paused.result.unwrap_err().code(), E_POINTER);
        assert_eq!(paused.tail.unwrap().1, [1, 0]);
        assert_eq!(inputs.system.stops, 1);
        assert_eq!(inputs.microphone.as_ref().unwrap().stops, 1);
        let paused = inputs.pause(&mut mix, None);
        paused.result?;
        assert!(paused.tail.is_none());
        assert_eq!(inputs.system.stops, 2);
        assert_eq!(inputs.microphone.unwrap().stops, 2);
        Ok(())
    }

    #[test]
    fn system_failure_keeps_the_microphone_and_invalid_ranges_never_replay_pcm() {
        let mut inputs = Inputs { system: Device { fail_read: true, ..Default::default() }, microphone: Some(Device::default()) };
        let mut mix = Mix::default();
        let paused = inputs.pause(&mut mix, Some(LAST));
        assert_eq!(paused.result.unwrap_err().code(), E_POINTER);
        assert_eq!(paused.tail.unwrap().1, [2, 0]);
        let invalid = AudioBlock { first: u64::MAX, ..LAST };
        let paused = inputs.pause(&mut mix, Some(invalid));
        assert_eq!(paused.result.unwrap_err().code(), E_INVALIDARG);
        assert!(paused.tail.is_none());
        assert_eq!(inputs.system.stops, 2);
        assert_eq!(inputs.microphone.unwrap().stops, 2);
    }

    #[test]
    fn stop_failure_preserves_borrowed_final_pcm_but_resume_discards_future_samples() -> Result<()> {
        let mut inputs = Inputs { system: Device::default(), microphone: Some(Device { fail_stop: true, ..Default::default() }) };
        let mut mix = Mix::default();
        let paused = inputs.pause(&mut mix, Some(LAST));
        assert_eq!(paused.result.unwrap_err().code(), E_INVALIDARG);
        assert_eq!(inputs.system.stops, 1);
        assert_eq!(inputs.microphone.unwrap().stops, 1);
        let (block, pcm) = paused.tail.unwrap();
        assert_eq!(block, LAST);
        assert_eq!(pcm, [3, 0]);
        let address = pcm.as_ptr();
        assert_eq!(address, mix.output().as_ptr());
        mix.reset(1, 123_456);
        mix.prepare(1, 1)?;
        assert_eq!(mix.output(), [0, 0]);
        Ok(())
    }

    #[test]
    fn continuously_refilled_endpoints_yield_after_a_bounded_batch() -> Result<()> {
        for (capacity, packet, expected) in [(12_000, 480, 25), (12_000, 700, 18), (12_000, 1, MAX_PACKETS_PER_PULL), (u32::MAX, 48_000, 3)] {
            let mut reads = 0;
            drain_packets(capacity, || {
                reads += 1;
                assert!(reads <= expected);
                Ok(packet)
            })?;
            assert_eq!(reads, expected);
        }
        Ok(())
    }

    #[test]
    fn draining_stops_on_empty_or_failed_device_and_preserves_unread_packets() -> Result<()> {
        let mut packets = [Ok(480), Ok(0), Ok(120), Err(Error::from_hresult(E_POINTER)), Ok(240)].into_iter();
        drain_packets(12_000, || packets.next().unwrap())?;
        assert_eq!(packets.len(), 3);
        assert_eq!(drain_packets(12_000, || packets.next().unwrap()).unwrap_err().code(), E_POINTER);
        assert_eq!(packets.next().unwrap()?, 240);
        assert!(drain_packets(0, || panic!("invalid endpoint")).is_err());
        Ok(())
    }

    #[test]
    fn rejects_impossible_packet_lengths_before_borrowing_pcm() -> Result<()> {
        assert_eq!(packet_bytes(480, 12_000)?, 1920);
        assert_eq!(packet_bytes(12_000, 12_000)?, 48_000);
        for (frames, capacity) in [(481, 480), (1, 0), (u32::MAX, u32::MAX), (MAX_PACKET_FRAMES + 1, u32::MAX)] {
            assert_eq!(packet_bytes(frames, capacity).unwrap_err().code(), E_INVALIDARG);
        }
        Ok(())
    }
}
