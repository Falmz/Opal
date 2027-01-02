//! Native time fields and sliders. The media worker decodes only the latest
//! requested frames so scrubbing never queues a long chain of seeks.
mod layout;
use super::{invalid, mta, preview_bytes, stopped, Export, Frame, Movie, MF_E_INVALIDMEDIATYPE, MF_E_TOPO_CODEC_NOT_FOUND};
use layout::STYLE;
use smooth_core::{i18n::tr, video::FrameRate};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
        Arc,
    },
    thread,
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
            Input::KeyboardAndMouse::{EnableWindow, SetFocus, VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP},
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
const REFIT: u32 = WM_APP + 3;
const SAVE: usize = 1;
const CANCEL: usize = 2;
const CLOSE: usize = 3;
const FIELD: usize = 10;
const SLIDER: usize = 20;
const FRAME_STEP: usize = 30;

fn repeated_action(msg: &MSG) -> bool {
    // Saving moves focus to Cancel. A held Enter must not undo the action
    // that just started; a held Escape must not close the editor after cancel.
    msg.message == WM_KEYDOWN && msg.lParam.0 & (1 << 30) != 0 && matches!(VIRTUAL_KEY(msg.wParam.0 as u16), VK_ESCAPE | VK_RETURN | VK_SPACE)
}

fn save_error(code: HRESULT) -> String {
    let message = if [ERROR_DISK_FULL.to_hresult(), ERROR_HANDLE_DISK_FULL.to_hresult(), STG_E_MEDIUMFULL].contains(&code) {
        tr("Not enough disk space. Free some space and try again.")
    } else if [E_ACCESSDENIED, STG_E_ACCESSDENIED, ERROR_WRITE_PROTECT.to_hresult()].contains(&code) {
        tr("Check write access to the video folder.")
    } else if [ERROR_SHARING_VIOLATION.to_hresult(), ERROR_LOCK_VIOLATION.to_hresult(), STG_E_SHAREVIOLATION].contains(&code) {
        tr("The file is in use. Close it in other apps and try again.")
    } else if code == MF_E_TOPO_CODEC_NOT_FOUND {
        tr("A codec needed to save the video is missing.")
    } else if code == MF_E_INVALIDMEDIATYPE {
        tr("Windows cannot export this video format.")
    } else {
        tr("Could not save the copy. You can try again.")
    };
    format!("{message}   (0x{:08X})", code.0)
}

unsafe extern "system" fn events(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CLOSE => {
                let _ = PostMessageW(Some(h), CHANGE, WPARAM(CLOSE), LPARAM(0));
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_EXITSIZEMOVE => {
                let _ = PostMessageW(Some(h), REFIT, WPARAM(0), LPARAM(0));
                return DefWindowProcW(h, msg, w, l);
            }
            WM_SIZE if w.0 == SIZE_RESTORED as usize => {
                let _ = PostMessageW(Some(h), REFIT, WPARAM(0), LPARAM(0));
                return DefWindowProcW(h, msg, w, l);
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

struct Dialog {
    h: HWND,
    duration: u64,
    rate: FrameRate,
    controls: Vec<(HWND, [i32; 4])>,
    font: HFONT,
    frames: [HWND; 2],
    edits: [HWND; 2],
    bars: [HWND; 2],
    steps: [HWND; 4],
    status: HWND,
    cancel: HWND,
    save: HWND,
    size: [i32; 2],
}

#[derive(Default)]
struct Saving {
    job: Arc<Export>,
    displayed: u32,
}

impl Drop for Saving {
    fn drop(&mut self) {
        // Closing the window or any unexpected UI error also stops rendering.
        self.job.cancel();
    }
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

fn show_frame(control: HWND, frame: Frame) -> Result<()> {
    let bytes = preview_bytes(frame.width, frame.height)?;
    if frame.pixels.len() != bytes {
        return Err(invalid());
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
        // A 32-bit DIB has exactly width * 4 bytes per aligned scan line.
        std::ptr::copy_nonoverlapping(frame.pixels.as_ptr(), bits.cast(), bytes);
        replace_image(control, image);
    }
    Ok(())
}

impl Dialog {
    fn new(duration: u64, rate: FrameRate) -> Result<Self> {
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
            let title = format!("Opal  ·  {}", tr("Trim video"));
            let h = CreateWindowExW(WS_EX_APPWINDOW, CLASS, &HSTRING::from(title), STYLE, cursor.x, cursor.y, 1, 1, None, None, Some(instance), None)?;
            let empty = HWND::default();
            let mut dlg = Self {
                h,
                duration,
                rate,
                controls: Vec::with_capacity(16),
                font: HFONT::default(),
                frames: [empty; 2],
                edits: [empty; 2],
                bars: [empty; 2],
                steps: [empty; 4],
                status: empty,
                cancel: empty,
                save: empty,
                size: [0; 2],
            };
            let step = dlg.step();
            let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &1i32 as *const _ as _, 4);
            let mut child = |class: PCWSTR, label: &str, id: usize, style: u32, bounds: [i32; 4]| -> Result<HWND> {
                let control = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class,
                    &HSTRING::from(label),
                    WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                    0,
                    0,
                    1,
                    1,
                    Some(h),
                    Some(HMENU(id as *mut _)),
                    Some(instance),
                    None,
                )?;
                dlg.controls.push((control, bounds));
                Ok(control)
            };
            let labels = [tr("Start time"), tr("End time")];
            for i in 0..2 {
                let x = 20 + i as i32 * 332;
                child(w!("STATIC"), labels[i], 0, 0, [x, 20, 92, 24])?;
                let id = i * 2;
                dlg.steps[id] = child(w!("BUTTON"), "−1", FRAME_STEP + id, WS_TABSTOP.0, [x + 98, 16, 32, 28])?;
                dlg.edits[i] = child(w!("EDIT"), &timestamp(if i == 0 { 0 } else { duration }), FIELD + i, WS_TABSTOP.0 | WS_BORDER.0 | ES_CENTER as u32, [x + 135, 18, 144, 24])?;
                dlg.steps[id + 1] = child(w!("BUTTON"), "+1", FRAME_STEP + id + 1, WS_TABSTOP.0, [x + 284, 16, 32, 28])?;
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
            dlg.cancel = child(w!("BUTTON"), tr("Cancel"), CANCEL, WS_TABSTOP.0, [382, 326, 104, 36])?;
            dlg.save = child(w!("BUTTON"), tr("Save a copy"), SAVE, WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32, [498, 326, 170, 36])?;
            dlg.fit(true)?;
            Ok(dlg)
        }
    }

    fn step(&self) -> u64 {
        self.rate.min_ms().min(self.duration)
    }

    fn field(&self, i: usize) -> Option<u64> {
        let mut buffer = [0u16; 32];
        let n = unsafe { GetWindowTextW(self.edits[i], &mut buffer) };
        parse(&String::from_utf16_lossy(&buffer[..n as usize])).filter(|&ms| ms <= self.duration)
    }

    fn fits(&self, [start, end]: [u64; 2]) -> bool {
        (start == 0 && end == self.duration) || self.rate.contains_frame(start, end)
    }

    fn selection(&self) -> Option<[u64; 2]> {
        let range = [self.field(0)?, self.field(1)?];
        self.fits(range).then_some(range)
    }

    fn set_edge(&self, i: usize, pos: u64, range: [u64; 2]) -> Result<()> {
        // Start at the minimum integer distance and widen only as far
        // as necessary to account for rounding at both boundaries.
        let mut ms = if i == 0 { pos.min(range[1].saturating_sub(self.step())) } else { pos.max(range[0] + self.step()).min(self.duration) };
        if i == 0 {
            while ms > 0 && !self.fits([ms, range[1]]) {
                ms -= 1;
            }
        } else {
            while ms < self.duration && !self.fits([range[0], ms]) {
                ms += 1;
            }
        }
        unsafe {
            SendMessageW(self.bars[i], TBM_SETPOS, Some(WPARAM(1)), Some(LPARAM(ms as isize)));
            SetWindowTextW(self.edits[i], &HSTRING::from(timestamp(ms)))
        }
    }

    fn move_edge(&self, msg: &MSG, range: [u64; 2]) -> Result<bool> {
        let (i, direction) = if msg.hwnd == self.h && msg.message == SLIDE && (SLIDER..SLIDER + 2).contains(&msg.wParam.0) {
            (msg.wParam.0 - SLIDER, None)
        } else if msg.hwnd == self.h && msg.message == CHANGE && (FRAME_STEP..FRAME_STEP + 4).contains(&msg.wParam.0) {
            let id = msg.wParam.0 - FRAME_STEP;
            (id / 2, Some(id % 2 == 1))
        } else if msg.message == WM_KEYDOWN {
            let Some(i) = self.bars.iter().position(|&bar| bar == msg.hwnd) else { return Ok(false) };
            let forward = match VIRTUAL_KEY(msg.wParam.0 as u16) {
                VK_LEFT | VK_UP => false,
                VK_RIGHT | VK_DOWN => true,
                _ => return Ok(false),
            };
            (i, Some(forward))
        } else {
            return Ok(false);
        };
        let mut range = [self.field(0).unwrap_or(range[0]), self.field(1).unwrap_or(range[1])];
        let pos = if let Some(forward) = direction {
            // A typed value can be valid even when the two fields coincide.
            // In that case the slider still shows the previous selection.
            let next = self.rate.adjacent(range[i], forward).min(self.duration);
            range[i] = next;
            if !self.fits(range) {
                return Ok(true);
            }
            next
        } else {
            // WM_HSCROLL's high word wraps on recordings longer than 65 seconds.
            unsafe { SendMessageW(self.bars[i], TBM_GETPOS, None, None).0 as u64 }
        };
        self.set_edge(i, pos, range)?;
        Ok(true)
    }

    fn saving(&self, active: bool) -> Result<()> {
        unsafe {
            let _ = EnableWindow(self.cancel, true);
            for h in self.edits.into_iter().chain(self.bars).chain(self.steps).chain([self.save]) {
                let _ = EnableWindow(h, !active);
            }
            if GetForegroundWindow() == self.h {
                let _ = SetFocus(Some(if active { self.cancel } else { self.save }));
            }
            if active {
                SetWindowTextW(self.status, &HSTRING::from(tr("Saving a copy…")))?;
            }
        }
        Ok(())
    }

    fn cancel_save(&self, saving: &Saving) -> Result<()> {
        if saving.job.cancel() {
            unsafe {
                let _ = EnableWindow(self.cancel, false);
                SetWindowTextW(self.status, &HSTRING::from(tr("Cancelling…")))?;
            }
        }
        Ok(())
    }

    fn progress(&self, saving: &mut Saving) -> Result<()> {
        let percent = saving.job.progress();
        if saving.displayed != percent && !saving.job.cancelled() {
            saving.displayed = percent;
            let text = format!("{}   {percent}%", tr("Saving a copy…"));
            unsafe { SetWindowTextW(self.status, &HSTRING::from(text))? };
        }
        Ok(())
    }

    fn update(&self, range: Option<[u64; 2]>, failed: bool, error: Option<HRESULT>) -> Result<()> {
        let message = if let Some(code) = error {
            save_error(code)
        } else if let Some([start, end]) = range {
            for (bar, ms) in self.bars.iter().zip([start, end]) {
                unsafe {
                    SendMessageW(*bar, TBM_SETPOS, Some(WPARAM(1)), Some(LPARAM(ms as isize)));
                }
            }
            let label = tr("Selected clip");
            let note = if failed { tr("Preview unavailable") } else { tr("Use ← → on a slider to step one frame") };
            format!("{label}   {}   /   {}   ·   {note}", timestamp(self.rate.interval_ms(start, end)), timestamp(self.duration))
        } else {
            tr("Check the start and end times. Use 00:00:00.000").into()
        };
        unsafe {
            let _ = EnableWindow(self.save, range.is_some());
            SetWindowTextW(self.status, &HSTRING::from(message))
        }
    }

    fn interact(&mut self, requests: &Sender<Job>, results: &Receiver<Event>, cancel: &AtomicBool) -> Result<()> {
        let _active = super::super::ActiveWindow::new(self.h);
        let mut range = [0, self.duration];
        let mut shown = [None; 2];
        let mut failed = [false; 2];
        let mut working = false;
        let mut saving: Option<Saving> = None;
        let mut error = None;
        let mut valid = true;
        self.update(Some(range), false, None)?;
        unsafe {
            let _ = ShowWindow(self.h, SW_SHOW);
            let _ = SetForegroundWindow(self.h);
            let _ = SetFocus(Some(self.bars[0]));
        }
        while !stopped(cancel) {
            let mut msg = MSG::default();
            for _ in 0..super::super::MESSAGES_PER_POLL {
                if !unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() } {
                    break;
                }
                let id = msg.wParam.0;
                let action = msg.hwnd == self.h && msg.message == CHANGE;
                let recall = msg.message == super::super::RECALL;
                if msg.hwnd == self.h && (msg.message == REFIT || recall) {
                    if recall && unsafe { IsIconic(self.h) }.as_bool() {
                        let _ = unsafe { ShowWindow(self.h, SW_RESTORE) };
                    }
                    if self.fit(recall).unwrap_or(false) {
                        shown = [None; 2];
                        failed = [false; 2];
                    }
                    if recall {
                        let _ = unsafe { SetForegroundWindow(self.h) };
                    }
                    continue;
                }
                if msg.message == WM_QUIT || (action && id == CLOSE) {
                    return Ok(());
                }
                let escape = msg.message == WM_KEYDOWN && id == VK_ESCAPE.0 as usize;
                if repeated_action(&msg) {
                    continue;
                }
                if (action && id == CANCEL) || escape {
                    if let Some(active) = &saving {
                        self.cancel_save(active)?;
                        continue;
                    }
                    return Ok(());
                }
                if saving.is_none() && self.move_edge(&msg, range)? {
                    // SetWindowTextW posts EN_CHANGE. Also update now in case
                    // several arrow keys are already waiting in the queue.
                    if let Some(new) = self.selection() {
                        range = new;
                    }
                    continue;
                }
                if saving.is_none() && action {
                    error = None;
                    let selection = self.selection();
                    valid = selection.is_some();
                    if let Some(new) = selection {
                        range = new;
                    }
                    if valid && id == SAVE {
                        let active = Saving::default();
                        self.saving(true)?;
                        requests.send(Job::Save(range, Arc::clone(&active.job))).map_err(|_| Error::from_hresult(E_FAIL))?;
                        saving = Some(active);
                    } else {
                        self.update(selection, failed.contains(&true), error)?;
                    }
                } else if !unsafe { IsDialogMessageW(self.h, &msg).as_bool() } {
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
            let samples = [range[0], self.rate.adjacent(range[1], false).max(range[0])];
            match results.try_recv() {
                Ok(Event::Preview(i, ms, size, frame)) => {
                    working = false;
                    // A save can finish behind this preview before we drain
                    // the wake messages. Check its result before waiting.
                    if saving.is_some() {
                        continue;
                    }
                    if samples[i] == ms && size == self.size {
                        shown[i] = Some(ms);
                        failed[i] = frame.and_then(|f| show_frame(self.frames[i], f)).is_err();
                        if failed[i] {
                            replace_image(self.frames[i], HBITMAP::default());
                        }
                        self.update(valid.then_some(range), failed.contains(&true), error)?;
                    }
                }
                Ok(Event::Saved(Ok(path))) => {
                    if !stopped(cancel) {
                        smooth_platform::util::reveal(&path.to_string_lossy());
                    }
                    return Ok(());
                }
                Ok(Event::Saved(Err(e))) => {
                    let active = saving.take().ok_or_else(invalid)?;
                    if !active.job.cancelled() || e.code() != E_ABORT {
                        error = Some(e.code());
                    }
                    self.saving(false)?;
                    self.update(Some(range), failed.contains(&true), error)?;
                }
                Err(TryRecvError::Disconnected) => return Err(Error::from_hresult(E_FAIL)),
                Err(TryRecvError::Empty) => {}
            }
            if valid && saving.is_none() && !working {
                if let Some(i) = (0..2).find(|&i| shown[i] != Some(samples[i])) {
                    requests.send(Job::Frame(i, samples[i], self.size)).map_err(|_| Error::from_hresult(E_FAIL))?;
                    working = true;
                }
            }
            if let Some(active) = &mut saving {
                self.progress(active)?;
            }
            // Results and whole-percent changes post WM_NULL. Keep a fallback
            // for a failed post or an unexpected worker disconnect.
            super::super::wait_for_input(if working || saving.is_some() { 500 } else { super::super::INFINITE });
        }
        Ok(())
    }
}

enum Job {
    Frame(usize, u64, [i32; 2]),
    Save([u64; 2], Arc<Export>),
}
enum Event {
    Preview(usize, u64, [i32; 2], Result<Frame>),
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
                let duration = movie.rate.end_ms(movie.ticks);
                if duration > i32::MAX as u64 {
                    return Err(invalid());
                }
                if metadata.send((duration, movie.rate)).is_err() {
                    return Ok(());
                }
                while let Ok(job) = work.recv() {
                    if stopped(cancel) {
                        break;
                    }
                    let event = match job {
                        Job::Frame(i, ms, [w, h]) => Event::Preview(i, ms, [w, h], movie.sample(ms, w, h)),
                        Job::Save(range, export) => {
                            // Shutdown waits only while we own a file being written.
                            let Some(_writing) = super::super::Writing::start() else {
                                break;
                            };
                            Event::Saved(movie.save(path, range, &export))
                        }
                    };
                    if stopped(cancel) || results.send(event).is_err() {
                        break;
                    }
                    super::super::ActiveWindow::wake();
                }
                Ok(())
            })
        })?;
        let result = match info.recv() {
            Ok((duration, rate)) if !stopped(cancel) => Dialog::new(duration, rate).and_then(|mut dialog| dialog.interact(&requests, &events, cancel)),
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
    use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;

    #[test]
    fn malformed_preview_cannot_replace_the_last_valid_bitmap() -> Result<()> {
        let dialog = Dialog::new(1000, FrameRate::new(60, 1))?;
        let control = dialog.frames[0];
        let current = || unsafe { SendMessageW(control, STM_GETIMAGE, Some(WPARAM(IMAGE_BITMAP.0 as usize)), None) };
        show_frame(control, Frame::from_bgra(2, 1, &[255; 8])?)?;
        let bitmap = current();
        assert_ne!(bitmap.0, 0);
        for len in [4, 12] {
            let frame = Frame { width: 2, height: 1, pixels: vec![0; len] };
            assert_eq!(show_frame(control, frame).unwrap_err().code(), E_INVALIDARG);
            assert_eq!(current(), bitmap);
        }
        Ok(())
    }

    #[test]
    fn export_errors_keep_the_windows_code_and_distinguish_recoverable_causes() {
        let messages = [STG_E_MEDIUMFULL, E_ACCESSDENIED, ERROR_SHARING_VIOLATION.to_hresult(), MF_E_TOPO_CODEC_NOT_FOUND, MF_E_INVALIDMEDIATYPE, E_FAIL].map(|code| {
            let message = save_error(code);
            assert!(message.ends_with(&format!("(0x{:08X})", code.0)));
            message.split("   (").next().unwrap().to_string()
        });
        for (i, message) in messages.iter().enumerate() {
            assert!(!messages[..i].contains(message));
        }
        assert!(save_error(ERROR_DISK_FULL.to_hresult()).starts_with(&messages[0]));
    }

    #[test]
    fn held_action_keys_do_not_activate_the_next_button_but_arrows_still_repeat() {
        for key in [VK_ESCAPE, VK_RETURN, VK_SPACE, VK_LEFT, VK_RIGHT] {
            let mut msg = MSG { message: WM_KEYDOWN, wParam: WPARAM(key.0 as usize), ..Default::default() };
            assert!(!repeated_action(&msg));
            msg.lParam = LPARAM(1 << 30);
            assert_eq!(repeated_action(&msg), !matches!(key, VK_LEFT | VK_RIGHT));
        }
    }

    #[test]
    fn hidden_slider_moves_one_frame_at_a_time_and_keeps_long_positions() -> Result<()> {
        let duration = 128_000;
        let rate = FrameRate::new(120, 1);
        let dialog = Dialog::new(duration, rate)?;
        let mut range = [0, duration];
        dialog.update(Some(range), false, None)?;
        for (i, key) in [(0, VK_RIGHT), (1, VK_LEFT)] {
            let msg = MSG { hwnd: dialog.bars[i], message: WM_KEYDOWN, wParam: WPARAM(key.0 as usize), ..Default::default() };
            for _ in 0..120 {
                assert!(dialog.move_edge(&msg, range)?);
                range = dialog.selection().unwrap();
            }
        }
        assert_eq!(range, [1000, 127_000]);
        let msg = MSG { hwnd: dialog.edits[1], message: WM_KEYDOWN, wParam: WPARAM(VK_LEFT.0 as usize), ..Default::default() };
        assert!(!dialog.move_edge(&msg, range)?);
        Ok(())
    }

    #[test]
    fn cancelling_or_retrying_keeps_the_selection_and_isolates_progress() -> Result<()> {
        let dialog = Dialog::new(2000, FrameRate::new(120, 1))?;
        let range = [508, 1200];
        dialog.set_edge(0, range[0], [0, 2000])?;
        dialog.set_edge(1, range[1], [range[0], 2000])?;
        let mut saving = Saving::default();
        let old = Arc::clone(&saving.job);
        dialog.saving(true)?;
        let enabled = |h| unsafe { IsWindowEnabled(h).as_bool() };
        assert!(enabled(dialog.cancel) && !enabled(dialog.save));
        assert!(old.advance(43.));
        dialog.progress(&mut saving)?;
        assert_eq!(saving.displayed, 43);
        dialog.cancel_save(&saving)?;
        assert!(!enabled(dialog.cancel));
        assert_eq!(old.check().unwrap_err().code(), E_ABORT);
        drop(saving);
        dialog.saving(false)?;
        dialog.update(Some(range), false, Some(E_ACCESSDENIED))?;
        for h in dialog.edits.into_iter().chain(dialog.bars).chain(dialog.steps).chain([dialog.save, dialog.cancel]) {
            assert!(enabled(h));
        }
        assert_eq!(dialog.selection(), Some(range));
        let retry = Saving::default();
        let second = Arc::clone(&retry.job);
        second.check()?;
        assert!(!old.advance(98.));
        assert_eq!(second.progress(), 0);
        drop(retry);
        assert_eq!(second.check().unwrap_err().code(), E_ABORT);
        Ok(())
    }

    #[test]
    fn step_buttons_match_the_slider_and_never_cut_off_part_of_the_last_frame() -> Result<()> {
        let rate = FrameRate::new(30, 1);
        let dlg = Dialog::new(100, rate)?;
        let mut range = [0, 100];
        dlg.update(Some(range), false, None)?;
        for (button, expected) in [(1, [33, 100]), (2, [33, 67]), (1, [33, 67]), (2, [33, 67]), (3, [33, 100]), (0, [0, 100])] {
            unsafe {
                SendMessageW(dlg.steps[button], BM_CLICK, None, None);
            }
            let mut msg = MSG::default();
            let mut moved = false;
            while unsafe { PeekMessageW(&mut msg, Some(dlg.h), CHANGE, CHANGE, PM_REMOVE) }.as_bool() {
                moved |= dlg.move_edge(&msg, range)?;
            }
            assert!(moved);
            range = dlg.selection().unwrap();
            assert_eq!(range, expected);
        }
        Ok(())
    }

    #[test]
    fn dragging_a_slider_cannot_shave_a_millisecond_off_the_last_frame() -> Result<()> {
        let dlg = Dialog::new(1000, FrameRate::new(120, 1))?;
        let range = [8, 17];
        dlg.set_edge(0, 8, [0, 1000])?;
        dlg.set_edge(1, 17, [8, 1000])?;
        for (i, pos) in [(0, 1000), (1, 0)] {
            unsafe { SendMessageW(dlg.bars[i], TBM_SETPOS, Some(WPARAM(1)), Some(LPARAM(pos))) };
            let msg = MSG { hwnd: dlg.h, message: SLIDE, wParam: WPARAM(SLIDER + i), ..Default::default() };
            assert!(dlg.move_edge(&msg, range)?);
            assert_eq!(dlg.selection(), Some(range));
        }
        unsafe { SetWindowTextW(dlg.edits[0], w!("0.009"))? };
        assert_eq!(dlg.selection(), None);
        Ok(())
    }

    #[test]
    fn frame_buttons_recover_from_equal_typed_boundaries_without_jumping() -> Result<()> {
        let dlg = Dialog::new(10_000, FrameRate::new(30, 1))?;
        let range = [0, 10_000];
        dlg.update(Some(range), false, None)?;
        unsafe { SetWindowTextW(dlg.edits[0], w!("10"))? };
        assert_eq!(dlg.selection(), None);
        let msg = MSG { hwnd: dlg.h, message: CHANGE, wParam: WPARAM(FRAME_STEP), ..Default::default() };
        assert!(dlg.move_edge(&msg, range)?);
        assert_eq!(dlg.selection(), Some([9967, 10_000]));
        Ok(())
    }

    #[test]
    fn hidden_range_updates_both_sliders_and_rejects_empty_clips() -> Result<()> {
        let dialog = Dialog::new(2000, FrameRate::new(120, 1))?;
        assert!(!unsafe { IsWindowVisible(dialog.h) }.as_bool());
        assert_eq!(dialog.selection(), Some([0, 2000]));
        unsafe {
            SetWindowTextW(dialog.edits[0], w!("0,5"))?;
            SetWindowTextW(dialog.edits[1], w!("00:00:01.500"))?;
        }
        let selection = dialog.selection();
        assert_eq!(selection, Some([500, 1500]));
        dialog.update(selection, false, None)?;
        for (h, ms) in dialog.bars.into_iter().zip([500, 1500]) {
            assert_eq!(unsafe { SendMessageW(h, TBM_GETPOS, None, None) }.0, ms);
        }
        unsafe {
            SetWindowTextW(dialog.edits[0], w!("1.5"))?;
        }
        assert_eq!(dialog.selection(), None);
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
