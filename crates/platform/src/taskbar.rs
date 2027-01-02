//! Hiding the Windows taskbar, and always being able to bring it back.
//!
//! Before anything is hidden the original state is written to a file. As long as that file
//! exists the taskbar is ours to restore: on exit, by the guard process, or on the next start.
use crate::util::data_dir;
use std::io::Read;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Threading::{GetCurrentProcessId, WaitForSingleObject, CREATE_NO_WINDOW};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn note() -> PathBuf {
    data_dir().join("taskbar.txt")
}

fn owner(h: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

fn desktop_pid() -> Option<u32> {
    let pid = owner(unsafe { GetShellWindow() });
    (pid != 0 && pid != unsafe { GetCurrentProcessId() }).then_some(pid)
}

/// Explorer's taskbars. A class name and an executable called explorer.exe
/// alone do not identify the process that owns this desktop.
pub fn explorer_bars() -> Vec<HWND> {
    let mut out = vec![];
    let Some(shell) = desktop_pid() else { return out };
    let Some(path) = crate::util::process_path(shell) else { return out };
    if !path.rsplit('\\').next().is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe")) {
        return out;
    }
    unsafe {
        for class in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
            let mut after = None;
            while let Ok(h) = FindWindowExW(None, after, class, None) {
                if owner(h) == shell {
                    out.push(h);
                }
                after = Some(h);
            }
        }
    }
    out
}

fn data(h: HWND) -> APPBARDATA {
    APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: h, ..Default::default() }
}
fn set_state(state: u32) {
    if let Some(h) = explorer_bars().first() {
        apply_state(*h, state);
    }
}

fn apply_state(h: HWND, state: u32) {
    let mut d = data(h);
    d.lParam = LPARAM(state as isize);
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut d) };
}

fn current_state() -> u32 {
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data(HWND::default())) as u32 }
}

/// Whoever asks Explorer for something waits for its answer, and on some computers that takes very long. So a thread
/// of its own does the asking, one thing after the other, and the interface never stands still for it.
fn ask(what: impl FnOnce() + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send>;
    static ASKER: OnceLock<Sender<Job>> = OnceLock::new();
    let asker = ASKER.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        crate::util::thread("taskbar", move || rx.into_iter().for_each(|job| job()));
        tx
    });
    let _ = asker.send(Box::new(what));
}
/// Wait until all that was asked so far is done, but not for longer than that.
pub fn finish(time: Duration) -> bool {
    let (tx, rx) = channel();
    ask(move || {
        let _ = tx.send(());
    });
    let since = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(5)) {
            Ok(()) => return true,
            Err(RecvTimeoutError::Timeout) if since.elapsed() < time => unsafe {
                // Explorer may be waiting for one of our windows itself. This lets them answer, and nothing else.
                let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
            },
            Err(_) => return false,
        }
    }
}

/// It is being given back, so nobody may hide it again.
static RETURNED: AtomicBool = AtomicBool::new(true);

pub fn hidden() -> bool {
    note().exists()
}
pub fn hide() {
    RETURNED.store(false, SeqCst);
    ask(|| hide_state(false));
}

// At sign-in ABM_GETSTATE can return zero before a taskbar even exists.
// Only save a reading from the same live Explorer window throughout.
fn original_state(mut primary: impl FnMut() -> Option<(u32, HWND)>, read: impl FnOnce() -> u32) -> Option<u32> {
    let before = primary()?;
    let state = read();
    (primary()? == before).then_some(state)
}

fn primary_bar() -> Option<(u32, HWND)> {
    let pid = desktop_pid()?;
    let h = *explorer_bars().first()?;
    (owner(h) == pid).then_some((pid, h))
}

fn hide_state(restarted: bool) {
    if RETURNED.load(SeqCst) {
        return;
    }
    let first = !hidden();
    if first {
        let Some(state) = original_state(primary_bar, current_state) else { return };
        if RETURNED.load(SeqCst) || smooth_core::store::write_atomic(&note(), state.to_string().as_bytes()).is_err() {
            return;
        }
    }
    // Out of sight first: that needs no answer.
    cover();
    if (first || restarted) && !RETURNED.load(SeqCst) {
        set_state(ABS_AUTOHIDE);
        cover();
    }
}
/// Hide what Explorer has shown again.
pub fn cover() {
    if RETURNED.load(SeqCst) || !hidden() {
        return;
    }
    for h in explorer_bars() {
        unsafe {
            if IsWindowVisible(h).as_bool() {
                // Not waiting: if Explorer hangs, the bar must not hang with it.
                let _ = ShowWindowAsync(h, SW_HIDE);
            }
        }
    }
}
/// After Explorer restarted: its new taskbar knows nothing of the old one.
pub fn cover_again() {
    cover();
    ask(|| hide_state(true));
}
/// Put everything back, without waiting for Explorer longer than that. The guard does what is not done by then.
pub fn give_back(time: Duration) {
    // Stop synchronous cover calls even when the worker is blocked in Explorer.
    RETURNED.store(true, SeqCst);
    ask(restore_state);
    if !time.is_zero() {
        finish(time);
    }
}
/// Put everything back. Safe to call at any time, from any process, but it waits for Explorer.
pub fn restore() {
    RETURNED.store(true, SeqCst);
    restore_state();
}

fn saved_state(input: impl Read) -> std::io::Result<u32> {
    let mut bytes = Vec::new();
    input.take(32).read_to_end(&mut bytes)?;
    let state = std::str::from_utf8(&bytes).ok().and_then(|s| s.trim().parse::<u32>().ok());
    Ok(state.filter(|&s| bytes.len() < 32 && s & !(ABS_AUTOHIDE | ABS_ALWAYSONTOP) == 0).unwrap_or(ABS_ALWAYSONTOP))
}

fn restored(expected: u32, actual: u32, same_shell: bool) -> bool {
    same_shell && (expected ^ actual) & ABS_AUTOHIDE == 0
}

fn restore_state() {
    let Ok(state) = std::fs::File::open(note()).and_then(saved_state) else { return };
    let Some(pid) = desktop_pid() else { return };
    let bars = explorer_bars();
    let Some(&primary) = bars.first() else { return };
    let show = || {
        for h in &bars {
            if owner(*h) == pid {
                unsafe {
                    let _ = ShowWindowAsync(*h, SW_SHOWNA);
                }
            }
        }
    };
    show();
    if owner(primary) != pid {
        return;
    }
    apply_state(primary, state);
    // ABM_SETSTATE always returns TRUE. Preserve the guard's recovery note
    // if Explorer restarted mid-call or has not yet applied auto-hide.
    if restored(state, current_state(), desktop_pid() == Some(pid) && owner(primary) == pid) {
        let _ = std::fs::remove_file(note());
    }
    // Another copy that is still running may have hidden it in the meantime.
    show();
}

/// A taskbar that hides itself can come back stuck in view, until the pointer passes over it.
/// Called once things have calmed down after `restore`.
pub fn settle() {
    let stuck = || unsafe {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        explorer_bars().into_iter().any(|h| {
            let mut r = RECT::default();
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let ok = IsWindowVisible(h).as_bool() && GetWindowRect(h, &mut r).is_ok() && GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m).as_bool();
            let s = m.rcMonitor;
            let inside = (r.right.min(s.right) - r.left.max(s.left)).max(0) * (r.bottom.min(s.bottom) - r.top.max(s.top)).max(0);
            // In use, or meant to be there: not stuck.
            ok && inside * 2 > (r.right - r.left) * (r.bottom - r.top) && !PtInRect(&r, p).as_bool()
        })
    };
    let state = current_state();
    if state & ABS_AUTOHIDE != 0 && !hidden() && stuck() {
        set_state(ABS_ALWAYSONTOP);
        set_state(state);
    }
}

/// Reserves a strip along the screen edge, so maximised windows do not go under the bar.
pub struct Strip {
    hwnd: isize,
    pending: Pending,
}

// Coalesce updates while another monitor is waiting for Explorer. A queued
// job must not outlive the strip that requested it, even if HWNDs are reused.
#[derive(Default)]
struct Pending(Arc<Mutex<Option<[i64; 6]>>>);

impl Pending {
    fn submit(&self, strip: [i64; 6]) -> Option<impl FnOnce() -> Option<[i64; 6]> + Send + 'static> {
        if self.0.lock().unwrap().replace(strip).is_some() {
            return None;
        }
        let pending = Arc::downgrade(&self.0);
        Some(move || pending.upgrade()?.lock().unwrap().take())
    }
}

impl Strip {
    pub fn new(hwnd: isize, message: u32) -> Strip {
        let pending = Pending::default();
        let alive = Arc::downgrade(&pending.0);
        ask(move || {
            let mut d = data(crate::util::hwnd(hwnd));
            if alive.upgrade().is_none() || owner(d.hWnd) != unsafe { GetCurrentProcessId() } {
                return;
            }
            d.uCallbackMessage = message;
            unsafe { SHAppBarMessage(ABM_NEW, &mut d) };
        });
        Strip { hwnd, pending }
    }
    pub fn set(&self, m: &crate::util::Monitor, top: bool, height: i32) {
        if m.w <= 0 || !(1..=m.h).contains(&height) {
            return;
        }
        let (Some(right), Some(bottom)) = (m.x.checked_add(m.w), m.y.checked_add(m.h)) else { return };
        let (from, to) = if top { (m.y, m.y + height) } else { (bottom - height, bottom) };
        let edge = if top { ABE_TOP } else { ABE_BOTTOM };
        let strip = [self.hwnd as i64, edge as i64, m.x as i64, from as i64, right as i64, to as i64];
        if let Some(latest) = self.pending.submit(strip) {
            ask(move || {
                if let Some(strip) = latest() {
                    send_out(strip);
                }
            });
        }
    }
}
impl Drop for Strip {
    fn drop(&mut self) {
        let h = self.hwnd;
        ask(move || {
            let h = crate::util::hwnd(h);
            if owner(h) == unsafe { GetCurrentProcessId() } {
                unsafe { SHAppBarMessage(ABM_REMOVE, &mut data(h)) };
            }
        });
    }
}

/// How a second copy of the program is told to place a strip, see `place`.
pub const PLACE: &str = "--strip";

/// Windows gives the rectangle of a strip to the process that owns `Shell_TrayWnd`, in shared memory. But where our tray
/// host is in front that is ourselves, and to its own process it gives a mere address, which means nothing to Explorer when
/// the host passes it on. So another process has to ask.
fn send_out(strip: [i64; 6]) {
    if owner(crate::util::hwnd(strip[0] as isize)) != unsafe { GetCurrentProcessId() } {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let Ok(mut child) = Command::new(exe).arg(PLACE).args(strip.map(|n| n.to_string())).creation_flags(CREATE_NO_WINDOW.0).spawn() else { return };
    // If Explorer hangs, so does whoever asks it, and the next request must not wait for that.
    if unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), 3000) } == WAIT_TIMEOUT {
        let _ = child.kill();
    }
}

fn placement(args: &[String]) -> Option<APPBARDATA> {
    let [h, edge, left, top, right, bottom] = args else { return None };
    let h = h.parse::<isize>().ok()?;
    let edge = edge.parse::<u32>().ok()?;
    let rc = RECT { left: left.parse().ok()?, top: top.parse().ok()?, right: right.parse().ok()?, bottom: bottom.parse().ok()? };
    if h == 0 || !matches!(edge, ABE_TOP | ABE_BOTTOM) || rc.right.checked_sub(rc.left)? <= 0 || rc.bottom.checked_sub(rc.top)? <= 0 {
        return None;
    }
    let mut d = data(crate::util::hwnd(h));
    d.uEdge = edge;
    d.rc = rc;
    Some(d)
}

fn opal_window(h: HWND) -> bool {
    let mut class = [0; 64];
    let pid = owner(h);
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return false;
    }
    let n = unsafe { GetClassNameW(h, &mut class) } as usize;
    if !class[..n].iter().copied().eq("SmoothShell".encode_utf16()) {
        return false;
    }
    let Some(ours) = crate::util::process_path(unsafe { GetCurrentProcessId() }) else { return false };
    crate::util::process_path(pid).is_some_and(|path| path.eq_ignore_ascii_case(&ours)) && owner(h) == pid
}

/// The other process: window, edge, left, top, right, bottom. The window must have its `Strip` already.
pub fn place(args: &[String]) {
    let Some(mut d) = placement(args) else { return };
    if !opal_window(d.hWnd) {
        return;
    }
    // No ABM_QUERYPOS: the bar's place is fixed, only the reservation matters.
    unsafe { SHAppBarMessage(ABM_SETPOS, &mut d) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_positions_only_keep_the_latest_for_each_live_strip() {
        let first = Pending::default();
        let other = Pending::default();
        let work = first.submit([1; 6]).unwrap();
        let cancelled = other.submit([2; 6]).unwrap();
        for i in 3..=1_000 {
            assert!(first.submit([i; 6]).is_none());
        }
        drop(other);
        assert_eq!(cancelled(), None);
        assert_eq!(work(), Some([1_000; 6]));
        assert_eq!(first.submit([3; 6]).unwrap()(), Some([3; 6]));
    }

    #[test]
    fn strip_arguments_are_exact_and_allow_negative_monitor_origins() {
        let parse = |s: &str| placement(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>());
        let d = parse("123 1 -1920 -1080 0 -1032").unwrap();
        let rc = d.rc;
        assert_eq!((rc.left, rc.top, rc.right, rc.bottom), (-1920, -1080, 0, -1032));
        assert!(parse("123 3 0 1032 1920 1080").is_some());
        for bad in [
            "123 1 0 0 50",
            "123 1 0 invalid 0 50 60",
            "0 1 0 0 50 60",
            "123 2 0 0 50 60",
            "123 4294967297 0 0 50 60",
            "123 1 0 0 2147483648 60",
            "123 1 -2147483648 0 5 60",
            "123 1 5 0 5 60",
            "123 1 0 60 50 40",
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        assert!(!opal_window(HWND::default()));
    }

    #[test]
    fn placement_checks_the_class_and_image_of_a_hidden_sibling_window() {
        unsafe extern "system" fn window_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            unsafe { DefWindowProcW(h, msg, w, l) }
        }
        const PROBE: &str = "OPAL_TEST_STRIP_WINDOW";
        if let Ok(value) = std::env::var(PROBE) {
            let h = crate::util::hwnd(value.parse().unwrap());
            assert!(opal_window(h));
            assert!(!opal_window(unsafe { GetDesktopWindow() }));
            return;
        }
        // Only check ownership. Neither process registers or places an appbar.
        let name = w!("SmoothShell");
        let instance = HINSTANCE(unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(None) }.unwrap().0);
        let class = WNDCLASSW { hInstance: instance, lpszClassName: name, lpfnWndProc: Some(window_proc), ..Default::default() };
        assert_ne!(unsafe { RegisterClassW(&class) }, 0);
        let h = unsafe { CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, name, None, WS_POPUP, 0, 0, 1, 1, None, None, Some(instance), None) }.unwrap();
        assert!(!unsafe { IsWindowVisible(h) }.as_bool());
        assert!(!opal_window(h));
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "taskbar::tests::placement_checks_the_class_and_image_of_a_hidden_sibling_window"])
            .env(PROBE, crate::util::id(h).to_string())
            .creation_flags(CREATE_NO_WINDOW.0)
            .output();
        unsafe {
            DestroyWindow(h).unwrap();
            UnregisterClassW(name, Some(instance)).unwrap();
        }
        let output = output.unwrap();
        assert!(output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"), "{output:?}");
    }

    #[test]
    fn startup_waits_for_a_stable_taskbar_before_saving_zero() {
        let bar = (7, crate::util::hwnd(1));
        assert_eq!(original_state(|| None, || panic!("Explorer is not ready")), None);
        for after in [None, Some((8, bar.1)), Some((7, crate::util::hwnd(2)))] {
            let mut snapshots = [Some(bar), after].into_iter();
            assert_eq!(original_state(|| snapshots.next().unwrap(), || 0), None);
        }
        assert_eq!(original_state(|| Some(bar), || 0), Some(0));
    }

    #[test]
    fn recovery_accepts_only_known_taskbar_flags_and_bounds_the_read() {
        for value in 0..=3 {
            assert_eq!(saved_state(format!(" {value}\r\n").as_bytes()).unwrap(), value);
        }
        for invalid in ["4", "4294967295", "invalid", ""] {
            assert_eq!(saved_state(invalid.as_bytes()).unwrap(), ABS_ALWAYSONTOP);
        }
        let data = [b'0'; 128];
        let mut input = data.as_slice();
        assert_eq!(saved_state(&mut input).unwrap(), ABS_ALWAYSONTOP);
        assert_eq!(input.len(), 96);
    }

    #[test]
    fn recovery_requires_the_same_shell_and_matching_auto_hide() {
        for state in 0..=3 {
            assert!(restored(state, state, true));
            assert!(restored(state, state ^ ABS_ALWAYSONTOP, true));
            assert!(!restored(state, state ^ ABS_AUTOHIDE, true));
            assert!(!restored(state, state, false));
        }
    }

    #[test]
    fn nobody_waits_for_an_explorer_that_does_not_answer() {
        let (tx, rx) = channel::<()>();
        let (done, order) = channel();
        let first = done.clone();
        ask(move || {
            let _ = rx.recv();
            let _ = first.send(1);
        });
        ask(move || {
            let _ = done.send(2);
        });
        assert!(!finish(Duration::from_millis(30)), "it is still busy, and we go on");
        drop(tx);
        assert!(finish(Duration::from_secs(5)));
        assert_eq!(order.iter().collect::<Vec<_>>(), [1, 2]);
    }
}
