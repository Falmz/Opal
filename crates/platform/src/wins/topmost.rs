//! A pin belongs to one Opal process and one window lifetime. The window
//! property disappears with the HWND, and lets the guard undo a crashed pin.
use super::*;

const OWNER: PCWSTR = w!("Opal.Topmost.Owner");

fn owner(h: HWND) -> usize {
    unsafe { GetPropW(h, OWNER).0 as usize }
}

fn topmost(h: HWND) -> bool {
    unsafe { WINDOW_EX_STYLE(GetWindowLongW(h, GWL_EXSTYLE) as u32).contains(WS_EX_TOPMOST) }
}

fn forget(h: HWND, who: u32) {
    if who != 0 && owner(h) == who as usize {
        unsafe {
            let _ = RemovePropW(h, OWNER);
        }
    }
}

pub fn pinned(h: isize) -> bool {
    let who = std::process::id();
    let h = hwnd(h);
    if owner(h) != who as usize {
        return false;
    }
    if topmost(h) {
        return true;
    }
    // The application itself turned off always-on-top.
    forget(h, who);
    false
}

pub fn can_pin(h: isize) -> bool {
    let w = hwnd(h);
    let process = pid(w);
    let ex = WINDOW_EX_STYLE(unsafe { GetWindowLongW(w, GWL_EXSTYLE) } as u32);
    if process == 0 || process == std::process::id() || root_owner(h) != h || !on_taskbar(w, ex) || hung(h) {
        return false;
    }
    if ex.contains(WS_EX_NOACTIVATE) || ex.contains(WS_EX_TOOLWINDOW) || unsafe { GetShellWindow() == w || GetDesktopWindow() == w } {
        return false;
    }
    pinned(h) || owner(w) == 0 && !ex.contains(WS_EX_TOPMOST)
}

fn change(h: HWND, who: u32, pin: bool) -> bool {
    if who == 0 || !exists(id(h)) {
        return false;
    }
    let mark = owner(h);
    if mark != 0 && mark != who as usize {
        return false;
    }
    if pin {
        if topmost(h) {
            return mark == who as usize;
        }
        // SetProp also checks UIPI. If we cannot mark the window, don't
        // change its position even if SetWindowPos might otherwise succeed.
        if unsafe { SetPropW(h, OWNER, Some(HANDLE(who as usize as _))) }.is_err() {
            return false;
        }
    } else if mark == 0 {
        return !topmost(h);
    }
    if owner(h) != who as usize {
        return false;
    }
    if topmost(h) != pin {
        let after = if pin { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSENDCHANGING;
        // Shutdown and crash recovery must not wait on a hung application.
        // A successful post lets Windows demote it when its thread wakes up.
        let defer = !pin && hung(id(h));
        let flags = if defer { flags | SWP_ASYNCWINDOWPOS } else { flags };
        if unsafe { SetWindowPos(h, Some(after), 0, 0, 0, 0, flags) }.is_ok() && defer {
            forget(h, who);
            return true;
        }
    }
    if owner(h) != who as usize {
        return false;
    }
    let actual = topmost(h);
    if !actual {
        forget(h, who);
    }
    actual == pin
}

/// Never take over a window that was already topmost. A window may have
/// become hidden after it was pinned, so allow removal by its owner anyway.
pub fn set_pinned(h: isize, pin: bool) -> bool {
    if (pin && !can_pin(h)) || (!pin && hung(h)) {
        return false;
    }
    change(hwnd(h), std::process::id(), pin)
}

pub fn release_pins(owner_pid: u32) {
    unsafe extern "system" fn release(h: HWND, l: LPARAM) -> BOOL {
        let who = l.0 as u32;
        if owner(h) == who as usize {
            change(h, who, false);
        }
        true.into()
    }
    if owner_pid != 0 {
        unsafe {
            let _ = EnumWindows(Some(release), LPARAM(owner_pid as isize));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_pins_can_be_removed_and_hidden_windows_stay_hidden() -> Result<()> {
        struct Probe(HWND);
        impl Drop for Probe {
            fn drop(&mut self) {
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
            }
        }
        let make = |ex| unsafe { CreateWindowExW(ex, w!("STATIC"), None, WS_POPUP, 7, 11, 42, 18, None, None, None, None).map(Probe) };
        let plain = make(WINDOW_EX_STYLE::default())?;
        let existing = make(WS_EX_TOPMOST)?;
        let who = std::process::id();
        let h = plain.0;
        assert!(!can_pin(id(h)) && !set_pinned(id(h), true));
        assert!(topmost(existing.0));
        assert!(!change(existing.0, who, true));
        assert!(!set_pinned(id(existing.0), false));
        let mut before = RECT::default();
        unsafe { GetWindowRect(h, &mut before)? };
        assert!(change(h, who, true) && pinned(id(h)));
        assert!(!change(h, who + 1, false));
        assert!(pinned(id(h)));
        assert!(set_pinned(id(h), false));
        assert!(!topmost(h) && owner(h) == 0);
        assert!(change(h, who, true));
        release_pins(who);
        assert!(!topmost(h) && owner(h) == 0);
        assert!(topmost(existing.0) && owner(existing.0) == 0);
        let mut after = RECT::default();
        unsafe { GetWindowRect(h, &mut after)? };
        assert_eq!(before, after);
        assert!(!unsafe { IsWindowVisible(h) }.as_bool());
        Ok(())
    }
}
