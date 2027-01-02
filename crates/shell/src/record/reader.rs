//! Read encoded samples for the editor and synthetic checks.
use super::{Media, EXITING, SECOND};
use std::{path::Path, sync::atomic::Ordering};
use windows::{
    core::*,
    Win32::{Foundation::*, Media::MediaFoundation::*, System::Com::StructuredStorage::PROPVARIANT},
};

/// Inspect only the last GOP and a short tail. Never decode video or
/// fall back to a full scan if the source cannot seek near the end.
pub(super) fn video_end(path: &Path, duration: i64) -> Result<i64> {
    let _media = Media::new()?;
    let mut end = 0;
    samples(path, MF_SOURCE_READER_FIRST_VIDEO_STREAM, None, Some(duration), |at, sample| {
        let length = unsafe { sample.GetSampleDuration()? };
        if length <= 0 {
            return Err(Error::from_hresult(E_FAIL));
        }
        end = end.max(at.saturating_add(length));
        Ok(())
    })?;
    Ok(end)
}

pub(super) fn samples(path: &Path, stream: MF_SOURCE_READER_CONSTANTS, format: Option<&IMFMediaType>, tail: Option<i64>, mut visit: impl FnMut(i64, &IMFSample) -> Result<()>) -> Result<()> {
    let stream = stream.0 as u32;
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(stream, true)?;
        if let Some(format) = format {
            reader.SetCurrentMediaType(stream, None, format)?;
        }
        let mut budget = usize::MAX;
        if let Some(duration) = tail {
            budget = 1024;
            if duration > SECOND / 2 {
                reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(duration - SECOND / 2))?;
            }
        }
        while budget > 0 {
            if EXITING.load(Ordering::Acquire) {
                return Err(Error::from_hresult(E_ABORT));
            }
            budget -= 1;
            let mut time = 0;
            let mut sample = None;
            let mut flags = 0;
            reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err(Error::from_hresult(E_FAIL));
            }
            if let Some(sample) = sample {
                visit(time, &sample)?;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(());
            }
        }
        Err(Error::from_hresult(E_FAIL))
    }
}
