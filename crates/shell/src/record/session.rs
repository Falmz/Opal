//! Reserve the recording before the launch animation, not in the worker.
//! A second invocation always targets that session, even between windows.
use super::EXITING;
use std::sync::{atomic::Ordering, Mutex};
use windows::Win32::{Foundation::*, UI::WindowsAndMessaging::*};

pub(super) const RECALL: u32 = WM_APP + 13;

struct State {
    busy: bool,
    window: Option<isize>,
    recall: bool,
}

static STATE: Mutex<State> = Mutex::new(State { busy: false, window: None, recall: false });

impl State {
    // The owning thread removes its HWND under the same lock before
    // DestroyWindow. Only post here, never wait on a window procedure.
    fn post(&self, message: u32) -> bool {
        let Some(h) = self.window else { return false };
        unsafe { PostMessageW(Some(HWND(h as _)), message, WPARAM(0), LPARAM(0)).is_ok() }
    }
}

pub(crate) fn busy() -> bool {
    STATE.lock().unwrap().busy
}

pub(crate) struct Session(());

impl Session {
    pub(crate) fn reserve() -> Option<Self> {
        let mut state = STATE.lock().unwrap();
        if EXITING.load(Ordering::Acquire) {
            return None;
        }
        if state.busy {
            state.recall = !state.post(RECALL);
            return None;
        }
        state.busy = true;
        Some(Self(()))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Also runs when spawning the worker fails or area selection is cancelled.
        let mut state = STATE.lock().unwrap();
        state.busy = false;
        state.recall = false;
    }
}

pub(super) struct ActiveWindow(isize);

impl ActiveWindow {
    pub(super) fn new(h: HWND) -> Self {
        let mut state = STATE.lock().unwrap();
        state.window = Some(h.0 as isize);
        if state.recall {
            state.recall = !state.post(RECALL);
        }
        Self(h.0 as isize)
    }

    pub(super) fn wake() {
        STATE.lock().unwrap().post(WM_NULL);
    }
}

impl Drop for ActiveWindow {
    fn drop(&mut self) {
        let mut state = STATE.lock().unwrap();
        if state.window == Some(self.0) {
            state.window = None;
        }
    }
}
