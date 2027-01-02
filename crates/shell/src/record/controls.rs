//! Recording controls run on the capture worker. Never enter a modal move loop
//! here: even moving the live toolbar must not interrupt the encoder.
mod placement;
mod view;
use super::{clicks::Mouse, grab::Highlights, ActiveWindow, Options, EXITING, RECALL};
use placement::Placement;
use smooth_core::{i18n::tr, rect, Rect};
use std::{
    path::Path,
    sync::{atomic::Ordering, Mutex},
    time::Duration,
};
use view::Canvas;
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Command {
    Stop,
    Pause,
    Resume,
    Continue,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum After {
    Open,
    Trim,
    Done,
}

static LAST: Mutex<Option<Options>> = Mutex::new(None);
const FPS: [u32; 4] = [20, 30, 60, 120];
const CLASS: PCWSTR = w!("Opal.Record.Controls");
const LEAVE: u32 = 0x02a3; // WM_MOUSELEAVE
const REFIT: u32 = WM_APP + 12;
const RATE: Rect = rect(153., 217., 280., 34.);

enum Page {
    Setup(u32, u32),
    Live { gpu: bool, fps: u32, seconds: u64, paused: bool },
    Saved(String),
}
impl Page {
    fn size(&self) -> (f32, f32) {
        match self {
            Self::Setup(..) => (580., 484.),
            Self::Live { .. } => (432., 68.),
            Self::Saved(_) => (448., 168.),
        }
    }
    fn title(&self) -> &'static str {
        match self {
            Self::Setup(..) => tr("Screen recording"),
            Self::Live { paused: true, .. } => tr("Paused"),
            Self::Live { .. } => tr("Recording"),
            Self::Saved(_) => tr("Recording saved"),
        }
    }
    fn live(&self) -> bool {
        matches!(self, Self::Live { .. })
    }
}
fn timer(t: u64) -> String {
    format!("{:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Button {
    Audio(u8),
    Fps(u32),
    Quality(u8),
    Rate,
    Cursor,
    Clicks,
    Hardware,
    Cancel,
    Start,
    Pause,
    End,
    Open,
    Trim,
    Done,
    Close,
}
use Button::*;

struct Panel {
    page: Page,
    opts: Options,
    buttons: Vec<(Button, Rect)>,
    hover: Option<Button>,
    pressed: Option<Button>,
    focus: Option<Button>,
}
fn row(n: u32) -> Rect {
    rect(20., 69. + n as f32 * 48., 540., 42.)
}
fn well(n: u32) -> Rect {
    rect(150., row(n).y + 4., 400., 34.)
}
impl Panel {
    fn new(page: Page, opts: Options) -> Self {
        let mut panel = Self { page, opts, buttons: vec![], hover: None, pressed: None, focus: None };
        panel.layout();
        panel
    }
    fn layout(&mut self) {
        self.buttons.clear();
        let b = &mut self.buttons;
        match self.page {
            Page::Setup(..) => {
                let mut group = |i, values: &[Button]| {
                    b.extend(values.iter().copied().zip(well(i).inset(3., 3.).columns(values.len(), 0.)));
                };
                group(0, &[Audio(1), Audio(2), Audio(3)]);
                group(1, &FPS.map(Fps));
                group(2, &[Quality(0), Quality(1), Quality(2), Quality(3)]);
                if self.opts.quality == 3 {
                    b.push((Rate, RATE));
                }
                b.extend([(Hardware, row(4)), (Cursor, row(5)), (Clicks, row(6)), (Cancel, rect(276., 426., 126., 38.)), (Start, rect(410., 426., 150., 38.)), (Close, rect(526., 14., 34., 34.))]);
            }
            Page::Live { .. } => b.extend([(Pause, rect(178., 14., 126., 40.)), (End, rect(312., 14., 108., 40.))]),
            Page::Saved(_) => b.extend([(Open, rect(20., 108., 168., 40.)), (Trim, rect(196., 108., 112., 40.)), (Done, rect(316., 108., 112., 40.)), (Close, rect(394., 14., 34., 34.))]),
        }
    }
    fn at(&self, x: f32, y: f32) -> Option<Button> {
        self.buttons.iter().find(|(_, r)| r.contains(x, y)).map(|(b, _)| *b)
    }
    fn rate(&mut self, x: f32) {
        let range = RATE.inset(8., 0.);
        self.opts.mbps = 1 + (((x - range.x) / range.w).clamp(0., 1.) * 99.).round() as u32;
    }
    fn activate(&mut self, b: Button) -> Option<Button> {
        match b {
            Audio(i) => self.opts.audio = i,
            Fps(n) => self.opts.fps = n,
            Quality(i) => {
                self.opts.quality = i;
                self.layout()
            }
            Cursor => self.opts.cursor = !self.opts.cursor,
            Clicks => self.opts.clicks = !self.opts.clicks,
            Hardware => self.opts.hardware = !self.opts.hardware,
            Rate => {}
            _ => return Some(b),
        }
        None
    }
    fn key(&mut self, k: VIRTUAL_KEY, reverse: bool) -> Option<Button> {
        if k == VK_ESCAPE {
            return Some(Close);
        }
        if self.focus == Some(Rate) {
            let n = self.opts.mbps as i32;
            let v = match k {
                VK_LEFT | VK_DOWN => Some(n - 1),
                VK_RIGHT | VK_UP => Some(n + 1),
                VK_HOME => Some(1),
                VK_END => Some(100),
                _ => None,
            };
            if let Some(v) = v {
                self.opts.mbps = v.clamp(1, 100) as u32;
                return None;
            }
        }
        match k {
            VK_TAB | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN => {
                let prev = if k == VK_TAB { reverse } else { k == VK_LEFT || k == VK_UP };
                let len = self.buttons.len();
                let cur = self.buttons.iter().position(|(b, _)| Some(*b) == self.focus);
                let i = if prev { (cur.unwrap_or(0) + len - 1) % len } else { (cur.map_or(0, |v| v + 1)) % len };
                self.focus = Some(self.buttons[i].0);
                self.hover = None;
            }
            VK_RETURN | VK_SPACE => {
                if let Some(b) = self.focus {
                    return self.activate(b);
                }
                if self.page.live() {
                    return Some(Pause);
                }
                if matches!(self.page, Page::Saved(..)) {
                    return Some(Done);
                }
                // Enter cannot start capture without first focusing Start.
            }
            _ => {}
        }
        None
    }
}

unsafe extern "system" fn events(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CLOSE => {
                SetWindowLongPtrW(h, GWLP_USERDATA, 1);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
                // A DPI change may be sent inside SetWindowPos. Recompute
                // once the move has completed, without retaining lParam.
                let _ = PostMessageW(Some(h), REFIT, WPARAM(0), LPARAM(0));
            }
            WM_SIZE => {
                let _ = InvalidateRect(Some(h), None, false);
            }
            _ => return DefWindowProcW(h, msg, w, l),
        }
        LRESULT(0)
    }
}
struct Handle(HWND);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

struct Window {
    active: Option<ActiveWindow>,
    // Release the raw mouse registration before destroying its target HWND.
    clicks: Option<Mouse>,
    canvas: Canvas,
    handle: Handle,
    panel: Panel,
    drag: Option<(f32, f32)>,
    dirty: bool,
}
impl Window {
    fn new(page: Page, opts: Options, show: bool) -> Result<Self> {
        let panel = Panel::new(page, opts);
        let live = panel.page.live();
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let wc = WNDCLASSW { lpfnWndProc: Some(events), hInstance: instance.into(), hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: CLASS, ..Default::default() };
            if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(Error::from_thread());
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let ex = WS_EX_TOPMOST | if live { WS_EX_TOOLWINDOW } else { WS_EX_APPWINDOW };
            let title = HSTRING::from(format!("Opal  ·  {}", panel.page.title()));
            let h = CreateWindowExW(ex, CLASS, &title, WS_POPUP, pt.x, pt.y, 1, 1, None, None, Some(instance.into()), None)?;
            let handle = Handle(h);
            Placement::Initial.apply(h, &panel.page)?;
            let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &1i32 as *const _ as _, 4);
            let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUND as *const _ as _, 4);
            if live {
                SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE)?;
            }
            let mut win = Self { active: None, clicks: None, canvas: Canvas::new(h)?, handle, panel, drag: None, dirty: true };
            win.draw()?;
            if show {
                let _ = ShowWindow(h, if live { SW_SHOWNOACTIVATE } else { SW_SHOW });
                win.active = Some(ActiveWindow::new(h));
                if !live {
                    let _ = SetForegroundWindow(h);
                }
            }
            Ok(win)
        }
    }
    fn draw(&mut self) -> Result<()> {
        let h = self.handle.0;
        if let Err(first) = self.canvas.paint(h, &self.panel) {
            // Rebuild the render target after display/device changes.
            self.canvas = Canvas::new(h).map_err(|_| first)?;
            self.canvas.paint(h, &self.panel)?;
        }
        self.dirty = false;
        Ok(())
    }
    fn mouse(&mut self, m: MSG) -> Result<Option<Button>> {
        let h = self.handle.0;
        let pt = POINT { x: m.lParam.0 as i16 as i32, y: (m.lParam.0 >> 16) as i16 as i32 };
        let (x, y) = (pt.x as f32 / self.canvas.scale, pt.y as f32 / self.canvas.scale);
        let hit = self.panel.at(x, y);
        unsafe {
            match m.message {
                WM_LBUTTONDOWN => {
                    self.drag = None;
                    self.panel.focus = None;
                    self.panel.pressed = hit;
                    self.dirty = true;
                    if hit.is_some() || self.panel.page.live() || y < 60. {
                        SetCapture(h);
                        if hit.is_none() {
                            self.drag = Some((x, y));
                        }
                    }
                }
                WM_MOUSEMOVE => {
                    if (self.drag.is_some() || self.panel.pressed.is_some()) && GetCapture() != h {
                        self.drag = None;
                        self.panel.pressed = None;
                        self.dirty = true;
                    }
                    if let Some(anchor) = self.drag {
                        // A transient display change must not stop the encoder.
                        let _ = Placement::Drag(anchor).apply(h, &self.panel.page);
                        return Ok(None);
                    }
                    if self.panel.hover != hit {
                        self.panel.hover = hit;
                        self.dirty = true;
                        if hit.is_some() {
                            let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, ..Default::default() });
                        }
                    }
                }
                _ => {}
            }
            if self.panel.pressed == Some(Rate) {
                self.panel.rate(x);
                self.panel.focus = Some(Rate);
                self.dirty = true;
            }
            if m.message == WM_LBUTTONUP {
                let captured = GetCapture() == h;
                if captured {
                    let _ = ReleaseCapture();
                }
                self.dirty = true;
                self.drag = None;
                if let Some(b) = self.panel.pressed.take().filter(|b| captured && Some(*b) == hit) {
                    return Ok(self.panel.activate(b));
                }
            }
        }
        Ok(None)
    }
    fn poll(&mut self) -> Result<Option<Button>> {
        let h = self.handle.0;
        if EXITING.load(Ordering::Acquire) {
            return Ok(Some(Close));
        }
        unsafe {
            let mut m = MSG::default();
            for _ in 0..super::MESSAGES_PER_POLL {
                if !PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    break;
                }
                if m.message == WM_QUIT {
                    return Ok(Some(Close));
                }
                if m.hwnd == h {
                    match m.message {
                        RECALL => {
                            // Only an explicit second invocation should take
                            // focus. Never start, pause or stop in response.
                            if self.panel.page.live() {
                                self.panel.focus = Some(Pause);
                            }
                            if IsWindowVisible(h).as_bool() {
                                let _ = Placement::Initial.apply(h, &self.panel.page);
                                let _ = SetForegroundWindow(h);
                            }
                            self.dirty = true;
                            continue;
                        }
                        REFIT => {
                            let _ = Placement::Keep.apply(h, &self.panel.page);
                            self.dirty = true;
                            continue;
                        }
                        WM_INPUT => {
                            if let Some(clicks) = &mut self.clicks {
                                clicks.input(&m);
                            }
                            // Dispatch to DefWindowProcW for raw input cleanup.
                        }
                        WM_KEYDOWN => {
                            self.dirty = true;
                            let k = VIRTUAL_KEY(m.wParam.0 as u16);
                            if !matches!(k, VK_RETURN | VK_SPACE | VK_ESCAPE) || m.lParam.0 & (1 << 30) == 0 {
                                if let Some(b) = self.panel.key(k, GetKeyState(VK_SHIFT.0 as i32) < 0) {
                                    return Ok(Some(b));
                                }
                            }
                            continue;
                        }
                        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                            if let Some(b) = self.mouse(m)? {
                                return Ok(Some(b));
                            }
                            continue;
                        }
                        LEAVE => {
                            self.panel.hover = None;
                            self.dirty = true;
                            continue;
                        }
                        WM_PAINT => {
                            let _ = ValidateRect(Some(h), None);
                            self.dirty = true;
                            continue;
                        }
                        _ => {}
                    }
                }
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            if GetWindowLongPtrW(h, GWLP_USERDATA) != 0 || !IsWindow(Some(h)).as_bool() {
                return Ok(Some(Close));
            }
        }
        if self.dirty {
            self.draw()?;
        }
        Ok(None)
    }
    fn wait(&mut self) -> Result<Button> {
        loop {
            if let Some(b) = self.poll()? {
                return Ok(b);
            }
            super::wait_for_input(super::INFINITE);
        }
    }
}

pub(super) fn choose(width: u32, height: u32) -> Result<Option<Options>> {
    let opts = LAST.lock().unwrap().unwrap_or_default();
    let mut win = Window::new(Page::Setup(width, height), opts, true)?;
    if win.wait()? != Start {
        return Ok(None);
    }
    let options = win.panel.opts;
    // Audio capture always requires a fresh choice, even within one session.
    *LAST.lock().unwrap() = Some(Options { audio: 1, ..options });
    drop(win);
    let _ = unsafe { DwmFlush() };
    Ok(Some(options))
}
pub(super) struct Stop(Window);
impl Stop {
    pub(super) fn set_clicks(&mut self, area: Option<RECT>) {
        self.0.clicks = area.map(|area| Mouse::new(self.0.handle.0, area));
    }
    pub(super) fn clicks(&mut self) -> Option<&mut Highlights> {
        self.0.clicks.as_mut().map(|mouse| &mut mouse.highlights)
    }
    pub(super) fn new(gpu: bool, fps: u32) -> Result<Self> {
        Ok(Self(Window::new(Page::Live { gpu, fps, seconds: 0, paused: false }, Options::default(), true)?))
    }
    pub(super) fn poll(&mut self, elapsed: Duration, paused: bool) -> Result<Command> {
        let win = &mut self.0;
        if let Page::Live { seconds, paused: old, .. } = &mut win.panel.page {
            if (*seconds, *old) != (elapsed.as_secs(), paused) {
                *seconds = elapsed.as_secs();
                *old = paused;
                win.dirty = true;
                let title = format!("Opal  ·  {}  {}", win.panel.page.title(), timer(elapsed.as_secs()));
                unsafe {
                    SetWindowTextW(win.handle.0, &HSTRING::from(title))?;
                }
            }
        }
        let button = win.poll()?;
        if let Some(clicks) = &mut win.clicks {
            clicks.poll_fallback();
        }
        Ok(match button {
            Some(Pause) if paused => Command::Resume,
            Some(Pause) => Command::Pause,
            None => Command::Continue,
            _ => Command::Stop,
        })
    }
}
pub(super) fn finished(path: &Path) -> Result<After> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut win = Window::new(Page::Saved(name), Options::default(), true)?;
    Ok(match win.wait()? {
        Open => After::Open,
        Trim => After::Trim,
        _ => After::Done,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_and_manual_bitrate() {
        let mut p = Panel::new(Page::Setup(1920, 1080), Options::default());
        assert_eq!(p.opts.audio, 1);
        assert_eq!(p.key(VK_RETURN, false), None);
        for n in FPS {
            p.activate(Fps(n));
            assert_eq!(p.opts.fps, n);
        }
        for mode in 1..=3 {
            p.activate(Audio(mode));
            assert_eq!(p.opts.audio, mode);
        }
        for b in [Hardware, Clicks, Cursor] {
            let before = p.opts;
            p.activate(b);
            assert_ne!(p.opts, before);
            p.activate(b);
            assert_eq!(p.opts, before);
        }
        p.activate(Quality(3));
        assert_eq!(p.at(RATE.cx(), RATE.cy()), Some(Rate));
        p.rate(RATE.x - 99.);
        assert_eq!(p.opts.mbps, 1);
        p.rate(RATE.right() + 99.);
        assert_eq!(p.opts.mbps, 100);
        p.focus = Some(Rate);
        p.key(VK_LEFT, false);
        assert_eq!(p.opts.mbps, 99);
        p.activate(Quality(2));
        assert_eq!(p.at(RATE.cx(), RATE.cy()), None);
        assert_eq!(p.key(VK_ESCAPE, false), Some(Close));
        assert_eq!(timer(4096), "01:08:16");
    }
    #[test]
    fn busy_queue_yields_to_capture_without_dropping_stop() -> Result<()> {
        let page = Page::Live { gpu: false, fps: 120, seconds: 0, paused: false };
        let mut window = Window::new(page, Options::default(), false)?;
        let h = window.handle.0;
        unsafe {
            for _ in 0..super::super::MESSAGES_PER_POLL {
                PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0))?;
            }
            PostMessageW(Some(h), WM_KEYDOWN, WPARAM(VK_ESCAPE.0 as usize), LPARAM(0))?;
        }
        assert_eq!(window.poll()?, None);
        assert_eq!(window.poll()?, Some(Close));
        Ok(())
    }

    #[test]
    fn hidden_recording_controls() -> Result<()> {
        for page in [Page::Setup(3840, 2160), Page::Saved("Opal-123.mp4".to_string()), Page::Live { gpu: true, fps: 120, seconds: 0, paused: false }] {
            let mut window = Window::new(page, Options { quality: 3, ..Options::default() }, false)?;
            let h = window.handle.0;
            assert!(!unsafe { IsWindowVisible(h) }.as_bool());
            for liquid in [false, true] {
                window.canvas = Canvas::themed(h, liquid)?;
                window.canvas.paint(h, &window.panel)?;
            }
            // Holding Esc across the transition from Live to Saved must
            // not also dismiss the file actions.
            unsafe { PostMessageW(Some(h), WM_KEYDOWN, WPARAM(VK_ESCAPE.0 as usize), LPARAM(1 << 30))? };
            assert_eq!(window.poll()?, None);
            let (w, height) = window.panel.page.size();
            for &(b, r) in &window.panel.buttons {
                assert!(r.x >= 0. && r.y >= 0. && r.right() <= w && r.bottom() <= height);
                assert_eq!(window.panel.at(r.cx(), r.cy()), Some(b));
            }
            let post = |k: VIRTUAL_KEY| unsafe { PostMessageW(Some(h), WM_KEYDOWN, WPARAM(k.0 as usize), LPARAM(0)) };
            if window.panel.page.live() {
                let mut affinity = 0;
                unsafe {
                    GetWindowDisplayAffinity(h, &mut affinity)?;
                }
                assert_eq!(affinity, WDA_EXCLUDEFROMCAPTURE.0);
                let mut bar = Stop(window);
                let time = Duration::from_secs(4096);
                use crate::record::{busy, Session};
                let session = Session::reserve().unwrap();
                assert!(busy());
                assert!(Session::reserve().is_none());
                let active = ActiveWindow::new(h);
                assert_eq!(bar.poll(time, false)?, Command::Continue);
                assert_eq!(bar.0.panel.focus, Some(Pause));
                assert!(!unsafe { IsWindowVisible(h) }.as_bool());
                bar.0.panel.focus = None;
                assert!(Session::reserve().is_none());
                assert_eq!(bar.poll(time, false)?, Command::Continue);
                assert_eq!(bar.0.panel.focus, Some(Pause));
                drop(active);
                drop(session);
                assert!(!busy());
                post(VK_SPACE)?;
                assert_eq!(bar.poll(time, false)?, Command::Pause);
                assert_eq!(bar.poll(time, true)?, Command::Continue);
                post(VK_SPACE)?;
                assert_eq!(bar.poll(time, true)?, Command::Resume);
                post(VK_ESCAPE)?;
                assert_eq!(bar.poll(time, false)?, Command::Stop);
            } else {
                post(VK_ESCAPE)?;
                assert_eq!(window.poll()?, Some(Close));
            }
        }
        Ok(())
    }
}
