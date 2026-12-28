//! Small visible controls on the recording thread. No global keyboard hooks.
use super::caption;
use std::time::Duration;
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::GetDpiForSystem, WindowsAndMessaging::*},
    },
};
const CLASS: PCWSTR = w!("Opal.Record.Controls");
unsafe extern "system" fn events(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COMMAND if w.0 >> 16 == 0 => {
                SetWindowLongPtrW(h, GWLP_USERDATA, (w.0 & 0xffff) as isize);
                LRESULT(0)
            }
            WM_CLOSE => {
                SetWindowLongPtrW(h, GWLP_USERDATA, -1);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, w, l),
        }
    }
}
struct Window(HWND);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}
impl Window {
    fn new(title: &str, labels: &[&str]) -> Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let wc = WNDCLASSW {
                lpfnWndProc: Some(events),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
                lpszClassName: CLASS,
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(Error::from_thread());
            }
            let dpi = GetDpiForSystem().max(96) as i32;
            let scale = |v: i32| v * dpi / 96;
            let width = if labels.len() > 1 { 364 } else { 235 };
            let style = WS_CAPTION | WS_SYSMENU | WS_POPUP;
            let mut size = RECT { right: scale(width), bottom: scale(10 + labels.len() as i32 * 44), ..Default::default() };
            AdjustWindowRect(&mut size, style, false)?;
            let dx = size.right - size.left;
            let dy = size.bottom - size.top;
            let mut work = RECT::default();
            SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&mut work as *mut RECT).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))?;
            let (x, y) = if labels.len() > 1 { ((work.right + work.left - dx) / 2, (work.bottom + work.top - dy) / 2) } else { (work.right - dx - 12, work.top + 12) };
            let h = CreateWindowExW(WS_EX_TOPMOST, CLASS, &HSTRING::from(title), style, x, y, dx, dy, None, None, Some(instance.into()), None)?;
            let win = Self(h);
            for (i, label) in labels.iter().enumerate() {
                let btn = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("BUTTON"),
                    &HSTRING::from(*label),
                    WS_CHILD | WS_TABSTOP | WS_VISIBLE,
                    scale(10),
                    scale(10 + 44 * i as i32),
                    scale(width - 20),
                    scale(35),
                    Some(h),
                    Some(HMENU((i + 1) as *mut _)),
                    Some(instance.into()),
                    None,
                )?;
                SendMessageW(btn, WM_SETFONT, Some(WPARAM(GetStockObject(DEFAULT_GUI_FONT).0 as usize)), Some(LPARAM(1)));
            }
            if labels.len() == 1 {
                SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE)?;
            }
            let _ = ShowWindow(h, SW_SHOW);
            let _ = SetForegroundWindow(h);
            Ok(win)
        }
    }
    fn poll(&self) -> isize {
        unsafe {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                if m.message == WM_QUIT || (m.message == WM_KEYDOWN && m.wParam.0 == 27) {
                    return -1;
                }
                if !IsDialogMessageW(self.0, &m).as_bool() {
                    let _ = TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
            }
            GetWindowLongPtrW(self.0, GWLP_USERDATA)
        }
    }
}
pub(super) fn choose() -> Result<Option<isize>> {
    let w = Window::new(
        caption("Opal · Начать запись", "Opal · Start recording"),
        &[
            caption("Записать без звука", "Record without sound"),
            caption("Записать со звуком компьютера", "Record computer audio"),
            caption("Звук компьютера и микрофон", "Computer audio and microphone"),
            caption("Отмена", "Cancel"),
        ],
    )?;
    loop {
        match w.poll() {
            0 => std::thread::sleep(Duration::from_millis(15)),
            v @ 1..=3 => return Ok(Some(v)),
            _ => return Ok(None),
        }
    }
}
pub(super) struct Stop(Window, u64);
impl Stop {
    pub(super) fn new() -> Result<Self> {
        Ok(Self(Window::new(caption("Opal · Запись", "Opal · Recording"), &[caption("■  Остановить", "■  Stop recording")])?, u64::MAX))
    }
    pub(super) fn stop(&mut self, elapsed: Duration) -> Result<bool> {
        let t = elapsed.as_secs();
        if self.1 != t {
            self.1 = t;
            let time = format!("● {}  {}:{:02}:{:02}", caption("Запись", "Recording"), t / 3600, t / 60 % 60, t % 60);
            unsafe {
                SetWindowTextW(self.0 .0, &HSTRING::from(time))?;
            }
        }
        Ok(self.0.poll() != 0)
    }
}
