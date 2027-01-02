//! A pin belongs to one Opal process and one window lifetime. The window
//! property disappears with the HWND, and lets the guard undo a crashed pin.
use super::*;

const OWNER: PCWSTR = w!("Opal.Topmost.Owner");

fn owner(h: HWND) -> usize {
    unsafe { GetPropW(h, OWNER).0 as usize }
}

// Store only the bits we added. The guard runs in a different process and
// must preserve the target's own layering, opacity and unrelated style changes.
const ADDED: PCWSTR = w!("Opal.Topmost.PassClicks.Added");
const PASS: u32 = WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0;

fn added(h: HWND) -> u32 {
    unsafe { GetPropW(h, ADDED).0 as usize as u32 & PASS }
}

pub(super) fn passing(h: HWND) -> bool {
    owner(h) == std::process::id() as usize && added(h) != 0
}

fn style(h: HWND) -> u32 {
    unsafe { GetWindowLongW(h, GWL_EXSTYLE) as u32 }
}

fn refresh(h: HWND) {
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS;
    unsafe {
        let _ = SetWindowPos(h, None, 0, 0, 0, 0, flags);
    }
}

fn restore_input(h: HWND, who: u32) -> bool {
    let bits = added(h);
    if bits == 0 {
        return true;
    }
    if who == 0 || owner(h) != who as usize {
        return false;
    }
    unsafe {
        SetWindowLongW(h, GWL_EXSTYLE, (style(h) & !bits) as i32);
        if style(h) & bits != 0 || owner(h) != who as usize {
            return false;
        }
        let _ = RemovePropW(h, ADDED);
    }
    refresh(h);
    added(h) == 0
}

pub fn pass_clicks_active(window: isize) -> bool {
    pinned(window) && passing(hwnd(window))
}

pub fn set_pass_clicks(window: isize, on: bool) -> bool {
    let who = std::process::id();
    let h = hwnd(window);
    if owner(h) != who as usize || hung(window) {
        return false;
    }
    if !on {
        return restore_input(h, who);
    }
    if !topmost(h) {
        return false;
    }
    if added(h) != 0 {
        return style(h) & PASS == PASS;
    }
    let original = style(h);
    let bits = PASS & !original;
    if bits == 0 {
        return false;
    }
    unsafe {
        // Mark the window before touching its styles, including for crash recovery.
        if SetPropW(h, ADDED, Some(HANDLE(bits as usize as _))).is_err() {
            return false;
        }
        SetWindowLongW(h, GWL_EXSTYLE, (original | PASS) as i32);
        // Never call this on windows that already own their layered surface.
        if style(h) & PASS != PASS || (bits & WS_EX_LAYERED.0 != 0 && SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA).is_err()) {
            restore_input(h, who);
            return false;
        }
    }
    refresh(h);
    true
}

fn topmost(h: HWND) -> bool {
    style(h) & WS_EX_TOPMOST.0 != 0
}

fn forget(h: HWND, who: u32) {
    if who != 0 && owner(h) == who as usize && restore_input(h, who) {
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
        // A target may recreate its rendering surface and reset its styles.
        // If it did, release the remaining bits instead of showing a stale switch.
        if added(h) != 0 && style(h) & PASS != PASS {
            restore_input(h, who);
        }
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
    if !pin && !restore_input(h, who) {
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
        let initial = style(h);
        assert!(!set_pass_clicks(id(h), true));
        assert!(change(h, who, true) && pinned(id(h)));
        assert!(set_pass_clicks(id(h), true));
        assert!(passing(h) && style(h) & PASS == PASS);
        assert!(!restore_input(h, who + 1));
        assert!(set_pass_clicks(id(h), false));
        assert!(pinned(id(h)) && !passing(h));
        assert!(set_pass_clicks(id(h), true));
        assert!(!change(h, who + 1, false));
        assert!(pinned(id(h)));
        assert!(set_pinned(id(h), false));
        assert!(!topmost(h) && owner(h) == 0);
        assert_eq!(style(h), initial);
        assert!(change(h, who, true));
        assert!(set_pass_clicks(id(h), true));
        unsafe {
            SetWindowLongW(h, GWL_EXSTYLE, (style(h) & !WS_EX_TRANSPARENT.0) as i32);
        }
        assert!(pinned(id(h)) && !passing(h));
        assert_eq!(style(h) & PASS, 0);
        assert!(set_pass_clicks(id(h), true));
        let layered = make(WS_EX_LAYERED)?;
        unsafe {
            SetLayeredWindowAttributes(layered.0, COLORREF(0), 177, LWA_ALPHA)?;
        }
        assert!(change(layered.0, who, true) && set_pass_clicks(id(layered.0), true));
        release_pins(who);
        assert_eq!(style(h), initial);
        assert!(!passing(h) && !passing(layered.0));
        assert_eq!(style(layered.0) & PASS, WS_EX_LAYERED.0);
        let mut alpha = 0;
        unsafe {
            GetLayeredWindowAttributes(layered.0, None, Some(&mut alpha), None)?;
        }
        assert_eq!(alpha, 177);
        assert!(!topmost(h) && owner(h) == 0);
        assert!(topmost(existing.0) && owner(existing.0) == 0);
        let mut after = RECT::default();
        unsafe { GetWindowRect(h, &mut after)? };
        assert_eq!(before, after);
        assert!(!unsafe { IsWindowVisible(h) }.as_bool());
        Ok(())
    }
}
