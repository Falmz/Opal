//! Shared-mode WASAPI capture for the lifetime of one recording.
//! The recording thread owns COM and drops both streams before CoUninitialize.
use std::collections::VecDeque;
use windows::core::{Error, Result};
use windows::Win32::Foundation::{E_INVALIDARG, E_OUTOFMEMORY, E_POINTER};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

const RATE: u32 = super::SAMPLES;
const CHANNELS: usize = 2;
const FORMAT: WAVEFORMATEX =
    WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: CHANNELS as u16, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 4, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 };

pub(super) struct Sound {
    system: Stream,
    microphone: Option<Stream>,
}

impl Sound {
    pub(super) fn start(mic: bool) -> Result<Self> {
        let devices: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let system = Stream::open(&devices, eRender)?;
        let microphone = if mic { Some(Stream::open(&devices, eCapture)?) } else { None };
        Ok(Self { system, microphone })
    }

    /// Stop both clients and discard the device buffers and queued packet
    /// tails. No samples from the break should be audible after resuming.
    pub(super) fn pause(&mut self) -> Result<()> {
        for stream in self.microphone.iter_mut().chain([&mut self.system]) {
            unsafe {
                stream.client.Stop()?;
                stream.client.Reset()?;
            }
            stream.pending.clear();
        }
        Ok(())
    }

    pub(super) fn resume(&mut self) -> Result<()> {
        for stream in self.microphone.iter().chain([&self.system]) {
            unsafe {
                stream.client.Start()?;
            }
        }
        Ok(())
    }

    /// Interleaved 16-bit stereo. The video timeline determines the number of frames.
    pub(super) fn pull(&mut self, frames: usize) -> Result<Vec<i16>> {
        let samples = frames.checked_mul(CHANNELS).ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        let mut output = Vec::new();
        output.try_reserve_exact(samples).map_err(|_| Error::from_hresult(E_OUTOFMEMORY))?;
        output.resize(samples, 0);
        if frames != 0 {
            self.system.read_into(&mut output)?;
            if let Some(mic) = &mut self.microphone {
                mic.read_into(&mut output)?;
            }
        }
        Ok(output)
    }
}

struct Stream {
    // WASAPI requires the capture service to be released before the client.
    capture: IAudioCaptureClient,
    client: IAudioClient,
    pending: VecDeque<i16>,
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
            let pending = VecDeque::with_capacity(client.GetBufferSize()? as usize * CHANNELS);
            client.Start()?;
            Ok(Self { capture, client, pending })
        }
    }

    fn read_into(&mut self, output: &mut [i16]) -> Result<()> {
        // Always drain ready packets, even if the encoder needs fewer frames.
        // Loopback can deliver no packets at all while the desktop is silent.
        unsafe {
            while self.capture.GetNextPacketSize()? != 0 {
                let mut data = std::ptr::null_mut();
                let mut frames = 0;
                let mut flags = 0;
                self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                if frames == 0 {
                    break;
                }
                let count = frames as usize * CHANNELS;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    self.pending.resize(self.pending.len() + count, 0);
                } else if data.is_null() {
                    self.capture.ReleaseBuffer(frames)?;
                    return Err(Error::from_hresult(E_POINTER));
                } else {
                    // GetBuffer lends exactly this many PCM bytes until ReleaseBuffer.
                    let bytes = std::slice::from_raw_parts(data, count * 2);
                    self.pending.extend(bytes.as_chunks::<2>().0.iter().copied().map(i16::from_le_bytes));
                }
                self.capture.ReleaseBuffer(frames)?;
            }
        }
        mix(&mut self.pending, output);
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // Stop the system stream even if opening the requested microphone failed.
        let _ = unsafe { self.client.Stop() };
    }
}

fn mix(pending: &mut VecDeque<i16>, output: &mut [i16]) {
    // Keep packet remainders for the next pull, but bound latency if clocks drift.
    let slack = RATE as usize / 10 * CHANNELS;
    let stale = pending.len().saturating_sub(output.len().saturating_add(slack));
    pending.drain(..stale);
    let available = pending.len().min(output.len());
    for (dest, sample) in output.iter_mut().zip(pending.drain(..available)) {
        *dest = dest.saturating_add(sample);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_can_span_multiple_pulls_with_silent_tail() {
        let mut pcm = VecDeque::from([1, 2, 3, 4, 5, 6]);
        let mut first = [0; 4];
        mix(&mut pcm, &mut first);
        assert_eq!(first, [1, 2, 3, 4]);
        let mut second = [0; 4];
        mix(&mut pcm, &mut second);
        assert_eq!(second, [5, 6, 0, 0]);
        assert!(pcm.is_empty());
    }

    #[test]
    fn microphone_preserves_stereo_and_clips_instead_of_wrapping() {
        let mut out = [32_000, -32_000, 45, -10, 1, 2];
        mix(&mut VecDeque::from([1_000, -1_000, 5, 20]), &mut out);
        assert_eq!(out, [i16::MAX, i16::MIN, 50, 10, 1, 2]);
    }
}
