//! Native time fields and sliders. The media worker decodes only the latest
//! requested frames so scrubbing never queues a long chain of seeks.
use super::{duration_ms, invalid, mta, stopped, Frame, Movie};
use smooth_core::i18n::tr;
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread,
    time::Duration,
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{
            LibraryLoader::GetModuleHandleW,
            SystemServices::{SS_BITMAP, SS_CENTERIMAGE},
        },
        UI::{
            Controls::*,
            HiDpi::*,
            Input::KeyboardAndMouse::{EnableWindow, SetFocus},
            WindowsAndMessaging::*,
        },
    },
};

fn timestamp(ms: u64) -> String {
    format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

fn parse(value: &str) -> Option<u64> {
    let value = value.trim();
    let (time, fraction) = match value.split_once(['.', ',']) {
        Some((time, digits)) if (1..=3).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) => (time, digits.parse::<u64>().ok()? * 10_u64.pow(3 - digits.len() as u32)),
        Some(_) => return None,
        None => (value, 0),
    };
    let mut seconds = 0_u64;
    for (i, field) in time.split(':').enumerate() {
        if i >= 3 || !field.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let number = field.parse::<u64>().ok()?;
        if i > 0 && number >= 60 {
            return None;
        }
        seconds = seconds.checked_mul(60)?.checked_add(number)?;
    }
    seconds.checked_mul(1000)?.checked_add(fraction)
}

const CLASS: PCWSTR = w!("Opal.VideoTrim");
// commctrl.h defines TBM_GETPOS as WM_USER, omitted by windows 0.62.
const TBM_GETPOS: u32 = WM_USER;
const CHANGE: u32 = WM_APP + 1;
const SLIDE: u32 = WM_APP + 2;
const SAVE: usize = 1;
const CLOSE: usize = 2;
const FIELD: usize = 10;
const SLIDER: usize = 20;

unsafe extern "system" fn events(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CLOSE => {
                let _ = PostMessageW(Some(h), CHANGE, WPARAM(CLOSE), LPARAM(0));
            }
            WM_COMMAND if w.0 >> 16 == EN_CHANGE as usize || w.0 >> 16 == 0 => {
                let _ = PostMessageW(Some(h), CHANGE, WPARAM(w.0 & 0xffff), LPARAM(0));
            }
            WM_HSCROLL if l.0 != 0 => {
                let id = GetDlgCtrlID(HWND(l.0 as _));
                let _ = PostMessageW(Some(h), SLIDE, WPARAM(id as usize), LPARAM(0));
            }
            WM_ERASEBKGND | WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
                let dc = HDC(w.0 as _);
                let bg = if msg == WM_CTLCOLOREDIT { COLORREF(0x383838) } else { COLORREF(0x1e1e1e) };
                let brush = HBRUSH(GetStockObject(DC_BRUSH).0);
                SetBkColor(dc, bg);
                SetDCBrushColor(dc, bg);
                SetTextColor(dc, COLORREF(0xf4f4f4));
                if msg != WM_ERASEBKGND {
                    return LRESULT(brush.0 as isize);
                }
                let mut rect = RECT::default();
                let _ = GetClientRect(h, &mut rect);
                FillRect(dc, &rect, brush);
                return LRESULT(1);
            }
            _ => return DefWindowProcW(h, msg, w, l),
        }
        LRESULT(0)
    }
}

#[derive(Default)]
struct Dialog {
    h: HWND,
    font: HFONT,
    frames: [HWND; 2],
    edits: [HWND; 2],
    bars: [HWND; 2],
    status: HWND,
    save: HWND,
    size: [i32; 2],
}

fn replace_image(control: HWND, image: HBITMAP) {
    unsafe {
        let old = SendMessageW(control, STM_SETIMAGE, Some(WPARAM(IMAGE_BITMAP.0 as usize)), Some(LPARAM(image.0 as isize)));
        if old.0 != 0 {
            let _ = DeleteObject(HGDIOBJ(old.0 as _));
        }
    }
}

impl Drop for Dialog {
    fn drop(&mut self) {
        for frame in self.frames {
            if !frame.0.is_null() {
                replace_image(frame, HBITMAP::default());
            }
        }
        unsafe {
            let _ = DestroyWindow(self.h);
            let _ = DeleteObject(self.font.into());
        }
    }
}

fn show_frame(control: HWND, mut frame: Frame) -> Result<()> {
    // Keep the static control from creating an extra alpha-blended DIB.
    for pixel in frame.pixels.as_chunks_mut::<4>().0 {
        pixel[3] = 0;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: frame.width,
            biHeight: -frame.height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits = std::ptr::null_mut();
        let image = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        std::ptr::copy_nonoverlapping(frame.pixels.as_ptr(), bits.cast(), frame.pixels.len());
        replace_image(control, image);
    }
    Ok(())
}

impl Dialog {
    fn new(duration: u64, step: u64) -> Result<Self> {
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None)?.0);
            let wc = WNDCLASSW {
                lpfnWndProc: Some(events),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(Error::from_thread());
            }
            InitCommonControlsEx(&INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_BAR_CLASSES }).ok()?;
            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            GetMonitorInfoW(MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST), &mut monitor).ok()?;
            let work = monitor.rcWork;
            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
            let title = format!("Opal  ·  {}", tr("Trim video"));
            let h = CreateWindowExW(WS_EX_APPWINDOW, CLASS, &HSTRING::from(title), style, work.left, work.top, 1, 1, None, None, Some(instance), None)?;
            let mut dlg = Dialog { h, ..Default::default() };
            let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &1i32 as *const _ as _, 4);
            let dpi = GetDpiForWindow(h).max(96);
            let scale = (dpi as f64 / 96.).min((work.right - work.left) as f64 / 710.).min((work.bottom - work.top) as f64 / 450.);
            let px = |v: i32| (v as f64 * scale).round() as i32;
            let mut bounds = RECT { right: px(688), bottom: px(382), ..Default::default() };
            AdjustWindowRectExForDpi(&mut bounds, style, false, WS_EX_APPWINDOW, dpi)?;
            let (w, hgt) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
            SetWindowPos(h, None, (work.left + work.right - w) / 2, (work.top + work.bottom - hgt) / 2, w, hgt, SWP_NOZORDER | SWP_NOACTIVATE)?;
            let font = CreateFontW(-px(15), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
            dlg.font = font;
            let child = |class: PCWSTR, label: &str, id: usize, style: u32, [x, y, w, height]: [i32; 4]| -> Result<HWND> {
                let control = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class,
                    &HSTRING::from(label),
                    WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                    px(x),
                    px(y),
                    px(w),
                    px(height),
                    Some(h),
                    Some(HMENU(id as *mut _)),
                    Some(instance),
                    None,
                )?;
                SendMessageW(control, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
                Ok(control)
            };
            dlg.size = [px(316), px(178)];
            let labels = [tr("Start time"), tr("End time")];
            for i in 0..2 {
                let x = 20 + i as i32 * 332;
                child(w!("STATIC"), labels[i], 0, 0, [x, 20, 138, 24])?;
                dlg.edits[i] = child(w!("EDIT"), &timestamp(if i == 0 { 0 } else { duration }), FIELD + i, WS_TABSTOP.0 | WS_BORDER.0 | ES_CENTER as u32, [x + 172, 18, 144, 24])?;
                SendMessageW(dlg.edits[i], EM_SETLIMITTEXT, Some(WPARAM(18)), None);
                dlg.frames[i] = child(w!("STATIC"), "", 0, SS_BITMAP.0 | SS_CENTERIMAGE.0, [x, 54, 316, 178])?;
                let bar = child(TRACKBAR_CLASSW, "", SLIDER + i, WS_TABSTOP.0 | TBS_NOTICKS, [x, 244, 316, 28])?;
                SendMessageW(bar, TBM_SETRANGEMAX, Some(WPARAM(1)), Some(LPARAM(duration as isize)));
                SendMessageW(bar, TBM_SETLINESIZE, None, Some(LPARAM(step as isize)));
                SendMessageW(bar, TBM_SETPAGESIZE, None, Some(LPARAM(1000)));
                dlg.bars[i] = bar;
            }
            dlg.status = child(w!("STATIC"), "", 0, 0, [20, 284, 648, 26])?;
            child(w!("STATIC"), tr("The original will stay unchanged"), 0, 0, [20, 334, 350, 24])?;
            child(w!("BUTTON"), tr("Cancel"), CLOSE, WS_TABSTOP.0, [382, 326, 104, 36])?;
            dlg.save = child(w!("BUTTON"), tr("Save a copy"), SAVE, WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32, [498, 326, 170, 36])?;
            Ok(dlg)
        }
    }

    fn selection(&self, duration: u64, min_ms: u64) -> Option<[u64; 2]> {
        let read = |e| {
            let mut buffer = [0u16; 32];
            let n = unsafe { GetWindowTextW(e, &mut buffer) };
            parse(&String::from_utf16_lossy(&buffer[..n as usize]))
        };
        let start = read(self.edits[0])?;
        let end = read(self.edits[1])?;
        (end <= duration && end.saturating_sub(start) >= min_ms).then_some([start, end])
    }

    fn update(&self, range: Option<[u64; 2]>, duration: u64, failed: bool) -> Result<()> {
        let message = if let Some([start, end]) = range {
            for (bar, ms) in self.bars.iter().zip([start, end]) {
                unsafe {
                    SendMessageW(*bar, TBM_SETPOS, Some(WPARAM(1)), Some(LPARAM(ms as isize)));
                }
            }
            let label = tr("Selected clip");
            let note = if failed { format!("   ·   {}", tr("Preview unavailable")) } else { String::new() };
            format!("{label}   {}   /   {}{note}", timestamp(end - start), timestamp(duration))
        } else {
            tr("Check the start and end times. Use 00:00:00.000").into()
        };
        unsafe {
            let _ = EnableWindow(self.save, range.is_some());
            SetWindowTextW(self.status, &HSTRING::from(message))
        }
    }

    fn interact(&self, duration: u64, step: u64, requests: &Sender<Job>, results: &Receiver<Event>, cancel: &AtomicBool) -> Result<()> {
        let mut range = [0, duration];
        let mut shown = [None; 2];
        let mut failed = [false; 2];
        let mut working = false;
        let mut saving = false;
        let mut valid = true;
        self.update(Some(range), duration, false)?;
        unsafe {
            let _ = ShowWindow(self.h, SW_SHOW);
            let _ = SetForegroundWindow(self.h);
            let _ = SetFocus(Some(self.bars[0]));
        }
        while !stopped(cancel) {
            let mut msg = MSG::default();
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() } {
                let id = msg.wParam.0;
                let action = msg.hwnd == self.h && msg.message == CHANGE;
                if msg.message == WM_QUIT || (action && id == CLOSE) || (msg.message == WM_KEYDOWN && id == 27) {
                    return Ok(());
                }
                if !saving && msg.hwnd == self.h && msg.message == SLIDE && (SLIDER..SLIDER + 2).contains(&id) {
                    let i = id - SLIDER;
                    let pos = unsafe { SendMessageW(self.bars[i], TBM_GETPOS, None, None).0 as u64 };
                    let ms = if i == 0 { pos.min(range[1] - step) } else { pos.max(range[0] + step).min(duration) };
                    unsafe {
                        SendMessageW(self.bars[i], TBM_SETPOS, Some(WPARAM(1)), Some(LPARAM(ms as isize)));
                        SetWindowTextW(self.edits[i], &HSTRING::from(timestamp(ms)))?;
                    }
                } else if !saving && action {
                    let selection = self.selection(duration, step);
                    valid = selection.is_some();
                    if let Some(new) = selection {
                        range = new;
                    }
                    if valid && id == SAVE {
                        saving = true;
                        unsafe {
                            for handle in self.edits.into_iter().chain(self.bars).chain([self.save]) {
                                let _ = EnableWindow(handle, false);
                            }
                            SetWindowTextW(self.status, &HSTRING::from(tr("Saving a copy…")))?;
                        }
                        requests.send(Job::Save(range)).map_err(|_| Error::from_hresult(E_FAIL))?;
                    } else {
                        self.update(selection, duration, failed.contains(&true))?;
                    }
                } else if !unsafe { IsDialogMessageW(self.h, &msg).as_bool() } {
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
            let samples = [range[0], range[1] - step];
            match results.try_recv() {
                Ok(Event::Preview(i, ms, frame)) => {
                    working = false;
                    if !saving && samples[i] == ms {
                        shown[i] = Some(ms);
                        failed[i] = frame.and_then(|f| show_frame(self.frames[i], f)).is_err();
                        if failed[i] {
                            replace_image(self.frames[i], HBITMAP::default());
                        }
                        self.update(valid.then_some(range), duration, failed.contains(&true))?;
                    }
                }
                Ok(Event::Saved(result)) => {
                    let path = result?;
                    if !stopped(cancel) {
                        smooth_platform::util::reveal(&path.to_string_lossy());
                    }
                    return Ok(());
                }
                Err(TryRecvError::Disconnected) => return Err(Error::from_hresult(E_FAIL)),
                Err(TryRecvError::Empty) => {}
            }
            if valid && !saving && !working {
                if let Some(i) = (0..2).find(|&i| shown[i] != Some(samples[i])) {
                    requests.send(Job::Frame(i, samples[i], self.size)).map_err(|_| Error::from_hresult(E_FAIL))?;
                    working = true;
                }
            }
            thread::sleep(Duration::from_millis(16));
        }
        Ok(())
    }
}

enum Job {
    Frame(usize, u64, [i32; 2]),
    Save([u64; 2]),
}
enum Event {
    Preview(usize, u64, Result<Frame>),
    Saved(Result<PathBuf>),
}

pub(super) fn open(path: &Path) -> Result<()> {
    let cancelled = AtomicBool::new(false);
    let cancel = &cancelled;
    thread::scope(|scope| {
        let (requests, work) = mpsc::channel();
        let (results, events) = mpsc::channel();
        let (metadata, info) = mpsc::channel();
        let worker = thread::Builder::new().name("Opal trim preview".into()).spawn_scoped(scope, move || {
            mta(|| {
                let movie = Movie::load(path)?;
                let duration = duration_ms(movie.ticks);
                if duration > i32::MAX as u64 {
                    return Err(invalid());
                }
                if metadata.send((duration, movie.frame_ms.min(duration))).is_err() {
                    return Ok(());
                }
                while let Ok(job) = work.recv() {
                    if stopped(cancel) {
                        break;
                    }
                    let event = match job {
                        Job::Frame(i, ms, [w, h]) => Event::Preview(i, ms, movie.sample(ms, w, h)),
                        Job::Save(range) => {
                            // Shutdown waits only while we own a file being written.
                            let Some(_writing) = super::super::Writing::start() else {
                                break;
                            };
                            Event::Saved(movie.save(path, range, cancel))
                        }
                    };
                    if stopped(cancel) || results.send(event).is_err() {
                        break;
                    }
                }
                Ok(())
            })
        })?;
        let result = match info.recv() {
            Ok((duration, step)) if !stopped(cancel) => Dialog::new(duration, step).and_then(|dialog| dialog.interact(duration, step, &requests, &events, cancel)),
            _ => Ok(()),
        };
        cancel.store(true, Ordering::Release);
        drop(requests);
        worker.join().map_err(|_| Error::from_hresult(E_FAIL))??;
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_range_updates_both_sliders_and_rejects_empty_clips() -> Result<()> {
        let dialog = Dialog::new(2000, 9)?;
        assert!(!unsafe { IsWindowVisible(dialog.h) }.as_bool());
        assert_eq!(dialog.selection(2000, 9), Some([0, 2000]));
        unsafe {
            SetWindowTextW(dialog.edits[0], w!("0,5"))?;
            SetWindowTextW(dialog.edits[1], w!("00:00:01.500"))?;
        }
        let selection = dialog.selection(2000, 9);
        assert_eq!(selection, Some([500, 1500]));
        dialog.update(selection, 2000, false)?;
        for (h, ms) in dialog.bars.into_iter().zip([500, 1500]) {
            assert_eq!(unsafe { SendMessageW(h, TBM_GETPOS, None, None) }.0, ms);
        }
        unsafe {
            SetWindowTextW(dialog.edits[0], w!("1.5"))?;
        }
        assert_eq!(dialog.selection(2000, 9), None);
        Ok(())
    }

    #[test]
    fn accepts_seconds_and_localized_time_fields_without_rounding() {
        for ms in [0, 1, 59_999, 3_600_000, 362_378_005] {
            assert_eq!(parse(&timestamp(ms)), Some(ms));
        }
        assert_eq!(parse("1:02,5"), Some(62_500));
        assert_eq!(parse("62.05"), Some(62_050));
        for bad in ["", "1:", ":2", "-1", "00:61", "1:60:01", "08.1234", "1:2:3:4", "18446744073709551615"] {
            assert_eq!(parse(bad), None);
        }
    }
}
