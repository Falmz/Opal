//! Write a unique temporary copy next to the original. Cancellation and
//! committing the final name must be mutually exclusive.
use super::{invalid, EXITING};
use std::{
    path::{Path, PathBuf},
    sync::{atomic::Ordering, Condvar, Mutex},
    time::Duration,
};
use windows::{
    core::*,
    Storage::{CreationCollisionOption, NameCollisionOption, StorageDeleteOption, StorageFile, StorageFolder},
    Win32::Foundation::{E_ABORT, E_FAIL},
};

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Rendering,
    Cancelled,
    Committing,
}

// Never reconstruct a path for cleanup. The requested name might already
// belong to another export. Disarm immediately after the final rename.
struct PartialCopy<'a>(Option<&'a StorageFile>);

impl PartialCopy<'_> {
    fn remove(&mut self) -> Result<()> {
        if let Some(file) = self.0.take() {
            file.DeleteAsync(StorageDeleteOption::PermanentDelete)?.join()?;
        }
        Ok(())
    }
}

impl Drop for PartialCopy<'_> {
    fn drop(&mut self) {
        // Also runs on worker unwind, while its WinRT apartment is alive.
        let _ = self.remove();
    }
}

#[derive(Default)]
struct State {
    phase: Phase,
    finished: bool,
    percent: u32,
}

// Each retry gets a new export. Callbacks never own an HWND.
#[derive(Default)]
pub(super) struct Export {
    state: Mutex<State>,
    changed: Condvar,
}

impl Export {
    pub(super) fn progress(&self) -> u32 {
        self.state.lock().unwrap().percent
    }

    pub(super) fn advance(&self, percent: f64) -> bool {
        if !percent.is_finite() {
            return false;
        }
        let percent = percent.clamp(0., 99.) as u32;
        let mut state = self.state.lock().unwrap();
        if state.phase != Phase::Rendering || state.finished || percent <= state.percent {
            return false;
        }
        state.percent = percent;
        true
    }

    pub(super) fn cancel(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.phase != Phase::Rendering {
            return false;
        }
        state.phase = Phase::Cancelled;
        self.changed.notify_one();
        true
    }

    pub(super) fn cancelled(&self) -> bool {
        EXITING.load(Ordering::Acquire) || self.state.lock().unwrap().phase == Phase::Cancelled
    }

    pub(super) fn finish_render(&self) {
        self.state.lock().unwrap().finished = true;
        self.changed.notify_one();
    }

    pub(super) fn wait_for_render(&self, cancel: impl FnOnce()) {
        let mut state = self.state.lock().unwrap();
        while !state.finished {
            if state.phase == Phase::Cancelled || EXITING.load(Ordering::Acquire) {
                // Cancel may invoke the completion handler synchronously.
                // Keep the temporary file until the encoder has stopped.
                drop(state);
                cancel();
                drop(self.changed.wait_while(self.state.lock().unwrap(), |s| !s.finished).unwrap());
                return;
            }
            // Process shutdown can also be requested without a dialog.
            state = self.changed.wait_timeout(state, Duration::from_millis(500)).unwrap().0;
        }
    }

    pub(super) fn check(&self) -> Result<()> {
        if self.cancelled() {
            return Err(Error::from_hresult(E_ABORT));
        }
        Ok(())
    }

    fn begin_commit(&self) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.phase != Phase::Rendering || EXITING.load(Ordering::Acquire) {
            return Err(Error::from_hresult(E_ABORT));
        }
        state.phase = Phase::Committing;
        Ok(())
    }

    pub(super) fn write_copy(&self, path: &Path, write: impl FnOnce(&StorageFile) -> Result<()>) -> Result<PathBuf> {
        self.check()?;
        let folder = StorageFolder::GetFolderFromPathAsync(&HSTRING::from(path.parent().ok_or_else(invalid)?.as_os_str()))?.join()?;
        let stem = path.file_stem().ok_or_else(invalid)?.to_string_lossy();
        self.check()?;
        let output = folder.CreateFileAsync(&HSTRING::from(format!("{stem}-partial.mp4")), CreationCollisionOption::GenerateUniqueName)?.join()?;
        let mut partial = PartialCopy(Some(&output));
        let render = || -> Result<()> {
            self.check()?;
            write(&output)?;
            self.check()?;
            if output.GetBasicPropertiesAsync()?.join()?.Size()? == 0 {
                return Err(Error::from_hresult(E_FAIL));
            }
            self.begin_commit()?;
            output.RenameAsync(&HSTRING::from(format!("{stem}-trim.mp4")), NameCollisionOption::GenerateUniqueName)?.join()
        };
        if let Err(error) = render() {
            partial.remove()?;
            self.check()?;
            return Err(error);
        }
        partial.0 = None;
        Ok(PathBuf::from(output.Path()?.to_os_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::diagnostic::Temp;

    #[test]
    fn progress_only_wakes_for_new_whole_percentages_before_completion() {
        let job = Export::default();
        assert!(job.advance(14.1));
        for value in [14.9, 0., -1., f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(!job.advance(value));
        }
        assert_eq!(job.progress(), 14);
        job.finish_render();
        assert!(!job.advance(90.));
        job.wait_for_render(|| panic!("already finished"));
        let retry = Export::default();
        assert!(retry.advance(100.));
        assert_eq!(retry.progress(), 99);
    }

    #[test]
    fn cancellation_allows_inline_completion_and_still_blocks_commit() {
        let job = Export::default();
        assert!(job.cancel());
        let mut called = false;
        job.wait_for_render(|| {
            called = true;
            job.finish_render();
        });
        assert!(called);
        assert_eq!(job.begin_commit().unwrap_err().code(), E_ABORT);
    }

    #[test]
    fn worker_unwind_removes_only_its_own_partial_copy() -> Result<()> {
        super::super::mta(|| {
            let base = format!("Opal-trim-unwind-{}", std::process::id());
            let source = Temp::create(std::env::temp_dir().join(format!("{base}.mp4")))?;
            let existing = Temp::create(std::env::temp_dir().join(format!("{base}-partial.mp4")))?;
            std::fs::write(&source.0, b"source")?;
            std::fs::write(&existing.0, b"existing")?;
            let mut created = None;
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                Export::default().write_copy(&source.0, |file| {
                    let path = PathBuf::from(file.Path()?.to_os_string());
                    std::fs::write(&path, b"incomplete")?;
                    created = Some(path);
                    panic!("simulated worker failure");
                })
            }));
            assert!(result.is_err());
            assert!(!created.unwrap().try_exists()?);
            assert_eq!(std::fs::read(&source.0)?, b"source");
            assert_eq!(std::fs::read(&existing.0)?, b"existing");
            Ok(())
        })
    }

    #[test]
    fn cancellation_and_commit_are_mutually_exclusive() {
        let cancelled = Export::default();
        assert!(cancelled.cancel());
        assert_eq!(cancelled.begin_commit().unwrap_err().code(), E_ABORT);
        let committed = Export::default();
        committed.begin_commit().unwrap();
        assert!(!committed.cancel());
        assert!(!committed.cancelled());
    }

    #[test]
    fn cancel_during_write_and_empty_output_leave_no_partial_file() -> Result<()> {
        super::super::mta(|| {
            let path = std::env::temp_dir().join(format!("Opal-trim-cancel-{}.mp4", std::process::id()));
            let source = Temp::create(path)?;
            for cancel in [true, false] {
                let job = Export::default();
                let mut created = None;
                let result = job.write_copy(&source.0, |file| {
                    let name = PathBuf::from(file.Path()?.to_os_string());
                    if cancel {
                        std::fs::write(&name, b"partial")?;
                        assert!(job.cancel());
                    }
                    created = Some(name);
                    Ok(())
                });
                assert_eq!(result.unwrap_err().code(), if cancel { E_ABORT } else { E_FAIL });
                assert!(!created.unwrap().try_exists()?);
                assert!(source.0.is_file());
            }
            Ok(())
        })
    }
}
