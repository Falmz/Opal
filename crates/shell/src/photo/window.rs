//! A resizable window with an Opal title bar, a composition surface and a
//! native text field. Dispatch interactions in the STA message loop so
//! modal file dialogs never re-enter a mutable Rust callback.
use super::{files, reading, view::Layout, Action, Drag, Editor, Point, Source, Tool, TOOLS, XY};
use smooth_compose::{Gfx, Layer};
use smooth_core::{color::Palette, i18n::tr};
use smooth_platform::clipboard::{self, Clip};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{
            LibraryLoader::GetModuleHandleW,
            WinRT::{Composition::ICompositorDesktopInterop, *},
        },
        UI::{
            Controls::{EM_GETSEL, EM_SETLIMITTEXT, EM_SETSEL},
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
};
const CLASS: PCWSTR = w!("Opal.ImageEditor");
const CLOSE: u32 = WM_APP + 1;
const RESIZE: u32 = WM_APP + 2;
const LOST: u32 = WM_APP + 3;
const EDIT_CHANGED: u32 = WM_APP + 5;
fn title() -> HSTRING {
    HSTRING::from(format!("Opal  ·  {}", tr("Image editor")))
}
fn scale(h: HWND) -> f32 {
    (unsafe { GetDpiForWindow(h) } as f32 / 96.).max(1.)
}
fn held(k: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(k.0 as i32) < 0 }
}

// Preserve native resize, snap and restore even though the entire window
// belongs to the compositor. Do all hit testing in the same DIPs as Layout.
fn hit_test(w: f32, h: f32, x: f32, y: f32, maximized: bool) -> u32 {
    const EDGE: f32 = 5.;
    if !maximized {
        match (x < EDGE, x >= w - EDGE, y < EDGE, y >= h - EDGE) {
            (true, _, true, _) => return HTTOPLEFT,
            (_, true, true, _) => return HTTOPRIGHT,
            (true, _, _, true) => return HTBOTTOMLEFT,
            (_, true, _, true) => return HTBOTTOMRIGHT,
            (true, _, _, _) => return HTLEFT,
            (_, true, _, _) => return HTRIGHT,
            (_, _, true, _) => return HTTOP,
            (_, _, _, true) => return HTBOTTOM,
            _ => {}
        }
    }
    if Layout::draggable(w, h, x, y) {
        HTCAPTION
    } else {
        HTCLIENT
    }
}
fn monitor_info(monitor: HMONITOR) -> Option<MONITORINFO> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(monitor, &mut info).as_bool().then_some(info) }
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_NCCALCSIZE | WM_NCPAINT => return LRESULT(0),
            WM_NCACTIVATE => return DefWindowProcW(h, m, w, LPARAM(-1)),
            WM_NCHITTEST => {
                // Screen coordinates are signed on secondary monitors.
                let mut pt = POINT { x: l.0 as i16 as i32, y: (l.0 >> 16) as i16 as i32 };
                if ScreenToClient(h, &mut pt).as_bool() {
                    if let Ok((width, height, s)) = client(h) {
                        return LRESULT(hit_test(width, height, pt.x as f32 / s, pt.y as f32 / s, IsZoomed(h).as_bool()) as isize);
                    }
                }
                return LRESULT(HTCLIENT as isize);
            }
            WM_NCLBUTTONDBLCLK if w.0 == HTCAPTION as usize => {
                let command = if IsZoomed(h).as_bool() { SC_RESTORE } else { SC_MAXIMIZE };
                return DefWindowProcW(h, WM_SYSCOMMAND, WPARAM(command as usize), LPARAM(0));
            }
            WM_CLOSE | WM_SIZE | WM_CAPTURECHANGED | WM_CANCELMODE => {
                let event = match m {
                    WM_CLOSE => CLOSE,
                    WM_SIZE => RESIZE,
                    _ => LOST,
                };
                let _ = PostMessageW(Some(h), event, WPARAM(0), LPARAM(0));
            }
            WM_COMMAND if (w.0 >> 16) == 0x0300 => {
                // EN_CHANGE
                let _ = PostMessageW(Some(h), EDIT_CHANGED, WPARAM(0), l);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_DPICHANGED => {
                let r = &*(l.0 as *const RECT);
                let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                let _ = PostMessageW(Some(h), RESIZE, WPARAM(0), LPARAM(0));
            }
            WM_GETMINMAXINFO => {
                let min = &mut *(l.0 as *mut MINMAXINFO);
                let s = scale(h);
                min.ptMinTrackSize = POINT { x: (660. * s).ceil() as i32, y: (450. * s).ceil() as i32 };
                if let Some(info) = monitor_info(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST)) {
                    let a = info.rcWork;
                    // The maximized origin is relative to the current monitor.
                    // A taskbar at the top or on the left shifts the origin.
                    min.ptMaxPosition = POINT { x: a.left - info.rcMonitor.left, y: a.top - info.rcMonitor.top };
                    min.ptMaxSize = POINT { x: a.right - a.left, y: a.bottom - a.top };
                    min.ptMinTrackSize.x = min.ptMinTrackSize.x.min(min.ptMaxSize.x);
                    min.ptMinTrackSize.y = min.ptMinTrackSize.y.min(min.ptMaxSize.y);
                }
            }
            _ => return DefWindowProcW(h, m, w, l),
        }
        LRESULT(0)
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
    fn new(dark: bool) -> Result<Self> {
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None)?.0);
            let class = WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: CLASS,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(Error::from_thread());
            }
            let style = WS_POPUP | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_CLIPCHILDREN;
            let win = Self(CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP | WS_EX_APPWINDOW, CLASS, &title(), style, 0, 0, 980, 710, None, None, Some(instance), None)?);
            let h = win.0;
            let on = dark as i32;
            let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
            let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUND as *const _ as _, 4);
            let _ = DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR, &DWMWA_COLOR_NONE as *const _ as _, 4);
            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            if let Some(info) = monitor_info(MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST)) {
                let a = info.rcWork;
                let _ = SetWindowPos(h, None, a.left, a.top, 0, 0, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE);
                let (w, hgt) = (((1120. * scale(h)) as i32).min(a.right - a.left), ((790. * scale(h)) as i32).min(a.bottom - a.top));
                SetWindowPos(h, None, a.left + (a.right - a.left - w) / 2, a.top + (a.bottom - a.top - hgt) / 2, w, hgt, SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED)?;
            }
            Ok(win)
        }
    }
}
struct Input {
    field: Window,
    anchor: Point,
    selecting: Option<usize>,
}
impl Input {
    fn bounds(click: XY, canvas: smooth_core::Rect, s: f32) -> (i32, i32, i32, i32) {
        let x = click.0.min(canvas.right() - 280.).max(canvas.x);
        let y = click.1.min(canvas.bottom() - 36.).max(canvas.y);
        ((x * s) as i32, (y * s) as i32, (276. * s) as i32, (32. * s) as i32)
    }
    fn reposition(&self, editor: &Editor, layout: &Layout, s: f32) -> Result<()> {
        if editor.edit.is_some() {
            return Ok(());
        }
        let canvas = layout.canvas;
        let r = editor.frame(canvas);
        let src = editor.doc.pixels();
        let xy = (r.x + r.w * self.anchor.0 as f32 / src.w as f32, r.y + r.h * self.anchor.1 as f32 / src.h as f32);
        let (x, y, w, h) = Self::bounds(xy, canvas, s);
        unsafe { SetWindowPos(self.field.0, None, x, y, w, h, SWP_NOACTIVATE | SWP_NOZORDER) }
    }
    fn new(h: HWND, pt: Point, click: XY, layout: &Layout, s: f32) -> Result<Self> {
        let (x, y, w, height) = Self::bounds(click, layout.canvas, s);
        unsafe {
            let field = Window(CreateWindowExW(
                WS_EX_CLIENTEDGE,
                w!("EDIT"),
                None,
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                x,
                y,
                w,
                height,
                Some(h),
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )?);
            SendMessageW(field.0, WM_SETFONT, Some(WPARAM(GetStockObject(DEFAULT_GUI_FONT).0 as usize)), Some(LPARAM(1)));
            // Let the user correct a long paste rather than dropping the
            // tail at an invisible 512-character boundary.
            SendMessageW(field.0, EM_SETLIMITTEXT, Some(WPARAM(0)), None);
            let _ = SetFocus(Some(field.0));
            Ok(Self { field, anchor: pt, selecting: None })
        }
    }
    fn replace(h: HWND, editor: &Editor) -> Result<Self> {
        let edit = editor.edit.as_ref().unwrap();
        // Windows handles typing, keyboard selection, undo and paste. Keep
        // its input buffer outside the clipped client area: the image layer
        // alone paints the draft, selection and caret at the matched scale.
        unsafe {
            let flags = if edit.multiline() { ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL | ES_AUTOHSCROLL } else { ES_AUTOHSCROLL };
            let field = Window(CreateWindowExW(
                WS_EX_NOPARENTNOTIFY,
                w!("EDIT"),
                None,
                WS_CHILD | WS_TABSTOP | WINDOW_STYLE(flags as u32),
                -324,
                0,
                320,
                96,
                Some(h),
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )?);
            let input = Self { field, anchor: (0, 0), selecting: None };
            let child = input.field.0;
            SendMessageW(child, WM_SETFONT, Some(WPARAM(GetStockObject(DEFAULT_GUI_FONT).0 as usize)), Some(LPARAM(1)));
            SendMessageW(child, EM_SETLIMITTEXT, Some(WPARAM(32_768)), None);
            SetWindowTextW(child, &HSTRING::from(&edit.original))?;
            let _ = ShowWindow(child, SW_SHOW);
            let _ = SetFocus(Some(child));
            SendMessageW(child, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            Ok(input)
        }
    }
    fn preview(&self, editor: &mut Editor) {
        let Some(edit) = &mut editor.edit else { return };
        let mut buffer = vec![0u16; unsafe { GetWindowTextLengthW(self.field.0) } as usize + 1];
        let n = unsafe { GetWindowTextW(self.field.0, &mut buffer) };
        edit.update(editor.doc.pixels(), String::from_utf16_lossy(&buffer[..n as usize]));
        // EM_GETSEL packs two 16-bit offsets. Our input limit is 32,768.
        let span = unsafe { SendMessageW(self.field.0, EM_GETSEL, None, None) }.0 as u32;
        edit.select((span & 0xffff) as usize, (span >> 16) as usize);
    }
    fn select(&self, editor: &mut Editor, anchor: usize, end: usize) {
        unsafe {
            SendMessageW(self.field.0, EM_SETSEL, Some(WPARAM(anchor)), Some(LPARAM(end as isize)));
        }
        if let Some(edit) = &mut editor.edit {
            edit.select(anchor, end);
        }
    }
}
pub(super) fn failed() {
    unsafe {
        let _ = MessageBoxW(None, &HSTRING::from(tr("Could not open the image")), &title(), MB_OK | MB_ICONWARNING);
    }
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}
struct EditorLayers {
    base: Layer,
    ink: Layer,
}
impl EditorLayers {
    fn new(gfx: &std::rc::Rc<Gfx>) -> Result<Self> {
        let base = gfx.layer()?;
        let ink = gfx.layer()?;
        base.visual.Children()?.InsertAtTop(&ink.visual)?;
        Ok(Self { base, ink })
    }
}
pub(super) fn run(source: Option<Source>, pal: Palette) -> Result<()> {
    unsafe {
        RoInitialize(RO_INIT_SINGLETHREADED)?;
    }
    let _apartment = Apartment;
    let _queue =
        unsafe { CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA })? };
    let src = match source {
        Some(s) => s,
        None => match files::choose(HWND::default())? {
            Some(path) => Source::File(path),
            None => return Ok(()),
        },
    };
    let mut editor = Editor::from_source(src, pal)?;
    let win = Window::new(pal.dark)?;
    let h = win.0;
    let gfx = Gfx::new()?;
    let target = unsafe { gfx.compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(h, false)? };
    let layers = EditorLayers::new(&gfx)?;
    target.SetRoot(&layers.base.visual)?;
    let mut input = None;
    let mut msg = MSG::default();
    editor.draw(h, &layers, false)?;
    unsafe {
        let _ = ShowWindow(h, SW_SHOW);
        let _ = SetForegroundWindow(h);
    }
    loop {
        match unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 {
            -1 => return Err(Error::from_thread()),
            0 => break,
            _ => {}
        }
        if msg.hwnd == h || input.as_ref().is_some_and(|i: &Input| i.field.0 == msg.hwnd) {
            match editor.event(h, &msg, &mut input)? {
                Response::Quit => break,
                repaint @ (Response::Redraw | Response::Ink) => {
                    if let Err(err) = editor.draw(h, &layers, repaint == Response::Ink) {
                        if !gfx.recover() {
                            return Err(err);
                        }
                        editor.draw(h, &layers, false)?;
                    }
                    continue;
                }
                Response::Handled => continue,
                Response::Pass => {}
            }
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
#[derive(PartialEq, Eq)]
enum Response {
    Pass,
    Handled,
    Redraw,
    Ink,
    Quit,
}
fn keys(k: VIRTUAL_KEY, tool: Tool, ctrl: bool, shift: bool) -> Option<Action> {
    if ctrl {
        return Some(match k {
            VK_O => Action::Open,
            VK_S => Action::Save,
            VK_C if tool == Tool::SelectText => Action::CopyText,
            VK_A if tool == Tool::SelectText => Action::SelectAll,
            VK_C => Action::Copy,
            VK_Z if shift => Action::Redo,
            VK_Z => Action::Undo,
            VK_Y => Action::Redo,
            VK_R => Action::Rotate,
            VK_0 | VK_NUMPAD0 => Action::Fit,
            VK_OEM_PLUS | VK_ADD => Action::ZoomIn,
            VK_OEM_MINUS | VK_SUBTRACT => Action::ZoomOut,
            _ => return None,
        });
    }
    match k {
        VK_F2 if tool == Tool::SelectText => Some(Action::EditText),
        VK_OEM_PLUS | VK_ADD => Some(Action::ZoomIn),
        VK_OEM_MINUS | VK_SUBTRACT => Some(Action::ZoomOut),
        VK_E => Some(Action::Tool(Tool::Eraser)),
        VK_V => Some(Action::Tool(Tool::Move)),
        _ if (VK_1.0..=VK_9.0).contains(&k.0) => Some(Action::Tool(TOOLS[(k.0 - VK_1.0) as usize])),
        _ => None,
    }
}
fn client(h: HWND) -> Result<(f32, f32, f32)> {
    let mut r = RECT::default();
    unsafe {
        GetClientRect(h, &mut r)?;
    }
    let s = scale(h);
    Ok((r.right as f32 / s, r.bottom as f32 / s, s))
}
fn release(h: HWND) {
    unsafe {
        if GetCapture() == h {
            let _ = ReleaseCapture();
        }
    }
}
impl Editor {
    fn draw(&mut self, h: HWND, layers: &EditorLayers, ink_only: bool) -> Result<()> {
        let (w, height, s) = client(h)?;
        if w < 1. || height < 1. {
            return Ok(());
        }
        let active = self.freehand();
        let partial = ink_only && active && !layers.base.stale();
        if !partial {
            layers.base.paint(w, height, s, |p| self.paint(p, s))?;
            layers.ink.visual.SetIsVisible(active)?;
        }
        if active {
            let canvas = Layout::new(w, height, self.tool).canvas;
            let frame = self.frame(canvas);
            let damage = if partial { self.stroke_damage(frame) } else { None };
            layers.ink.paint_region(w, height, s, damage, |p| {
                p.clip(canvas);
                p.clip(frame);
                self.draw_drag(p, frame);
                p.unclip();
                p.unclip();
            })?;
        }
        Ok(())
    }
    fn finish_label(&mut self, input: &mut Option<Input>) -> bool {
        let Some(i) = input.as_ref() else { return true };
        let mut buffer = vec![0u16; unsafe { GetWindowTextLengthW(i.field.0) } as usize + 1];
        let n = unsafe { GetWindowTextW(i.field.0, &mut buffer) };
        let text = String::from_utf16_lossy(&buffer[..n as usize]);
        if !text.trim().is_empty() && !self.apply(&[i.anchor], &text) {
            self.notice = Some(tr("Text does not fit. Shorten it or choose a smaller size."));
            unsafe {
                let _ = SetFocus(Some(i.field.0));
            }
            return false;
        }
        *input = None;
        self.notice = None;
        true
    }
    fn save(&mut self, h: HWND, save_as: bool) -> bool {
        let previous = if save_as { None } else { self.saved_copy.as_ref() };
        match files::save(h, self.doc.pixels(), self.path.as_deref(), previous) {
            Ok(Some(copy)) => {
                self.saved_copy = Some(copy);
                self.doc.mark_saved();
                self.notice = Some(tr("PNG copy saved"));
                true
            }
            Ok(None) => false,
            Err(_) => {
                self.notice = Some(tr("Could not save the image"));
                false
            }
        }
    }
    fn confirm(&mut self, h: HWND) -> bool {
        if !self.doc.dirty() {
            return true;
        }
        match unsafe { MessageBoxW(Some(h), &HSTRING::from(tr("Save a copy before closing?")), &title(), MB_YESNOCANCEL | MB_ICONQUESTION) } {
            IDYES => self.save(h, false),
            IDNO => true,
            _ => false,
        }
    }
    fn copy_data(&self, action: Action) -> Option<Clip> {
        match action {
            Action::CopyText if self.enabled(action) => {
                let text = self.reading.selected();
                (!text.is_empty()).then_some(Clip::Text(text))
            }
            Action::Copy => Some(Clip::Image(self.doc.pixels().clone())),
            _ => None,
        }
    }
    fn begin_replacement(&mut self, h: HWND, input: &mut Option<Input>) {
        if self.start_edit() {
            match Input::replace(h, self) {
                Ok(i) => {
                    *input = Some(i);
                }
                Err(_) => {
                    self.edit = None;
                    self.notice = Some(tr("Could not open the text field."));
                }
            }
        }
    }
    fn end_replacement(&mut self, h: HWND, input: &mut Option<Input>, apply: bool) -> bool {
        if apply {
            if let Some(i) = input.as_ref() {
                i.preview(self);
            }
            if !self.commit_edit() {
                return false;
            }
        } else {
            self.edit = None;
        }
        self.drag = None;
        release(h);
        *input = None;
        self.keyboard = None;
        self.hover = None;
        unsafe {
            let _ = SetFocus(Some(h));
        }
        if apply {
            self.request_reading(h);
        }
        true
    }
    fn reveal_caret(&mut self, canvas: smooth_core::Rect) {
        let Some(caret) = self.edit.as_ref().and_then(|e| e.caret().filter(|_| e.selection().is_empty())) else { return };
        let f = self.frame(canvas);
        let k = f.w / self.doc.pixels().w as f32;
        let x = f.x + caret.x * k;
        let y = f.y + caret.cy() * k;
        let visible = canvas.inset(8_f32.min(canvas.w * 0.4), (caret.h * k * 0.5 + 6.).min(canvas.h * 0.4));
        if visible.w > 0. && visible.h > 0. {
            self.pan.0 += x.clamp(visible.x, visible.right()) - x;
            self.pan.1 += y.clamp(visible.y, visible.bottom()) - y;
            self.bound_pan(canvas);
        }
    }
    fn act(&mut self, h: HWND, action: Action, layout: &Layout) {
        if !self.enabled(action) {
            return;
        }
        self.notice = None;
        match action {
            Action::Close => unsafe {
                // Follow the same save/cancel path as Alt+F4.
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            Action::Open => match files::choose(h).and_then(|path| path.map(|p| Self::from_source(Source::File(p), self.pal)).transpose()) {
                Ok(Some(next)) if self.confirm(h) => *self = next,
                Err(_) => self.notice = Some(tr("Could not open the image")),
                _ => {}
            },
            Action::Save => {
                self.save(h, held(VK_SHIFT));
            }
            Action::Style(change) => {
                if let Some(e) = &mut self.edit {
                    e.adjust(self.doc.pixels(), change);
                }
            }
            Action::EditText | Action::ApplyText | Action::CancelText => (), // handled alongside the native input
            Action::SelectAll => self.reading.select_all(),
            Action::Copy | Action::CopyText => {
                let Some(clip) = self.copy_data(action) else {
                    return;
                };
                self.notice = Some(if clipboard::write(h.0 as isize, &clip) { tr("Copied to clipboard") } else { tr("Could not copy to the clipboard") });
            }
            Action::Undo | Action::Redo | Action::Rotate => {
                self.history(action);
                self.request_reading(h);
            }
            Action::Fit => self.reset_view(),
            Action::ZoomIn | Action::ZoomOut => self.zoom_at(layout.canvas, layout.canvas.center_point(), if action == Action::ZoomIn { 1.25 } else { 0.8 }),
            Action::Tool(t) => {
                if t == Tool::Marker && self.tool != t {
                    self.ink = 2;
                }
                if t != self.tool {
                    self.reading.clear();
                }
                self.tool = t;
                self.request_reading(h);
            }
            Action::Ink(i) => self.ink = i,
            Action::Width(i) if self.tool == Tool::Eraser => self.eraser = i,
            Action::Width(i) => self.width = i,
            Action::Smooth(i) => self.smoothing = i,
        }
    }
    fn event(&mut self, h: HWND, msg: &MSG, input: &mut Option<Input>) -> Result<Response> {
        use Response::*;
        // CS_DBLCLKS is for the caption. A second click on the canvas or
        // an action is still a regular press.
        let m = match msg.message {
            WM_LBUTTONDBLCLK => WM_LBUTTONDOWN,
            WM_MBUTTONDBLCLK => WM_MBUTTONDOWN,
            other => other,
        };
        let k = VIRTUAL_KEY(msg.wParam.0 as u16);
        if msg.hwnd != h && m != WM_MOUSEWHEEL {
            if m != WM_KEYDOWN {
                return Ok(Pass);
            }
            if self.edit.is_some() {
                if k == VK_ESCAPE {
                    self.end_replacement(h, input, false);
                    return Ok(Redraw);
                }
                if k == VK_RETURN && !held(VK_SHIFT) || k == VK_S && held(VK_CONTROL) {
                    if self.end_replacement(h, input, true) && k == VK_S {
                        self.save(h, held(VK_SHIFT));
                    }
                    return Ok(Redraw);
                }
                if k == VK_A && held(VK_CONTROL) {
                    if let (Some(i), Some(edit)) = (input.as_ref(), &self.edit) {
                        i.select(self, 0, edit.value.encode_utf16().count());
                    }
                    return Ok(Redraw);
                }
                if matches!(k, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT) {
                    // Navigation doesn't send EN_CHANGE. Read the native range
                    // after DispatchMessage has processed the key.
                    unsafe {
                        let _ = PostMessageW(Some(h), EDIT_CHANGED, WPARAM(0), LPARAM(msg.hwnd.0 as isize));
                    }
                }
                return Ok(Pass);
            }
            if k == VK_ESCAPE {
                *input = None;
                self.notice = None;
                return Ok(Redraw);
            }
            if k != VK_RETURN && !(held(VK_CONTROL) && k == VK_S) {
                return Ok(Pass);
            }
            if self.finish_label(input) && k == VK_S {
                self.save(h, held(VK_SHIFT));
            }
            return Ok(Redraw);
        }
        if m == EDIT_CHANGED {
            if let Some(i) = input.as_ref().filter(|i| i.field.0 .0 as isize == msg.lParam.0 && self.edit.is_some()) {
                i.preview(self);
                let (w, height, _) = client(h)?;
                if w > 0. && height > 0. && i.selecting.is_none() {
                    self.reveal_caret(Layout::new(w, height, self.tool).canvas);
                }
                return Ok(Redraw);
            }
            return Ok(Handled);
        }
        if m == reading::READY {
            self.finish_reading(h);
            return Ok(Redraw);
        }
        if !matches!(m, CLOSE | RESIZE | LOST | WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_KEYDOWN | WM_MOUSEWHEEL | WM_RBUTTONDOWN) {
            return Ok(Pass);
        }
        let (w, height, s) = client(h)?;
        let layout = Layout::new(w, height, self.tool).editing(self.edit.is_some());
        let canvas = layout.canvas;
        let frame = self.frame(canvas);
        let mut point = POINT { x: msg.lParam.0 as i16 as i32, y: (msg.lParam.0 >> 16) as i16 as i32 };
        if m == WM_MOUSEWHEEL {
            unsafe {
                let _ = ScreenToClient(h, &mut point);
            }
        }
        let xy = (point.x as f32 / s, point.y as f32 / s);
        let hit = layout.at(xy.0, xy.1);
        let on_photo = canvas.contains(xy.0, xy.1) && frame.contains(xy.0, xy.1);
        match m {
            CLOSE => {
                if self.edit.is_some() && !self.end_replacement(h, input, true) {
                    return Ok(Redraw);
                }
                if !self.finish_label(input) {
                    return Ok(Redraw);
                }
                if self.confirm(h) {
                    return Ok(Quit);
                }
            }
            RESIZE if w <= 0. || height <= 0. => return Ok(Handled),
            RESIZE => {
                self.bound_pan(canvas);
                if let Some(i) = input.as_ref() {
                    i.reposition(self, &layout, s)?;
                }
            }
            LOST | WM_RBUTTONDOWN => {
                if m == LOST && unsafe { GetCapture() } == h {
                    return Ok(Handled);
                }
                let selecting = input.as_mut().and_then(|i| i.selecting.take()).is_some();
                if !std::mem::take(&mut self.close_pressed) && self.drag.take().is_none() && !selecting {
                    return Ok(Handled);
                }
                release(h);
            }
            WM_MOUSEMOVE => {
                let cursor = if hit.is_some() {
                    IDC_HAND
                } else if self.drag.as_ref().is_some_and(|d| d.pan.is_some()) || (self.edit.is_none() && held(VK_SPACE)) {
                    IDC_SIZEALL
                } else if on_photo {
                    if self.tool == Tool::Move {
                        IDC_SIZEALL
                    } else if matches!(self.tool, Tool::Text | Tool::SelectText) {
                        IDC_IBEAM
                    } else {
                        IDC_CROSS
                    }
                } else {
                    IDC_ARROW
                };
                unsafe {
                    let _ = SetCursor(Some(LoadCursorW(None, cursor)?));
                }
                if let Some(i) = input.as_ref().filter(|i| i.selecting.is_some()) {
                    if let Some(pos) = self.edit.as_ref().and_then(|e| e.offset_at(self.reading_point(frame, xy), true)) {
                        i.select(self, i.selecting.unwrap(), pos);
                    }
                } else if self.drag.is_some() {
                    if !self.move_drag(canvas, xy) {
                        return Ok(Handled);
                    }
                    if self.freehand() {
                        return Ok(Ink);
                    }
                } else {
                    if hit == self.hover && self.keyboard.is_none() {
                        return Ok(Handled);
                    }
                    self.hover = hit;
                    self.keyboard = None;
                    if hit.is_some() {
                        self.notice = None;
                    }
                }
            }
            WM_MBUTTONDOWN | WM_LBUTTONDOWN => {
                if self.drag.is_some() || self.close_pressed || (m == WM_MBUTTONDOWN && !canvas.contains(xy.0, xy.1)) {
                    return Ok(Handled);
                }
                if hit == Some(Action::Close) {
                    self.close_pressed = true;
                    unsafe {
                        let _ = SetCapture(h);
                    }
                    return Ok(Redraw);
                }
                if self.edit.is_some() {
                    match hit {
                        Some(a @ Action::Style(_)) => self.act(h, a, &layout),
                        Some(Action::ApplyText) => {
                            self.end_replacement(h, input, true);
                        }
                        Some(Action::CancelText) => {
                            self.end_replacement(h, input, false);
                        }
                        Some(Action::Save) => {
                            if self.end_replacement(h, input, true) {
                                self.save(h, held(VK_SHIFT));
                            }
                        }
                        Some(a @ (Action::ZoomIn | Action::ZoomOut | Action::Fit)) => self.act(h, a, &layout),
                        _ if m == WM_MBUTTONDOWN => {
                            self.drag = Some(Drag { pan: Some(xy), middle: true, ..Default::default() });
                            unsafe {
                                let _ = SetCapture(h);
                            }
                        }
                        _ if on_photo => {
                            let at = self.reading_point(frame, xy);
                            if let (Some(i), Some(edit)) = (input.as_mut(), &self.edit) {
                                if let Some(pos) = edit.offset_at(at, false) {
                                    let range = edit.selection();
                                    let anchor = if held(VK_SHIFT) {
                                        if pos < range.start {
                                            range.end
                                        } else {
                                            range.start
                                        }
                                    } else {
                                        pos
                                    };
                                    i.selecting = Some(anchor);
                                    i.select(self, anchor, pos);
                                    unsafe {
                                        let _ = SetCapture(h);
                                    }
                                } else {
                                    self.end_replacement(h, input, true);
                                }
                            }
                        }
                        _ => {}
                    }
                    if let Some(i) = input.as_ref() {
                        unsafe {
                            let _ = SetFocus(Some(i.field.0));
                        }
                    }
                    return Ok(Redraw);
                }
                if hit == Some(Action::EditText) {
                    self.begin_replacement(h, input);
                    return Ok(Redraw);
                }
                let typing = input.is_some();
                if let (Some(i), Some(action @ (Action::Width(_) | Action::Ink(_)))) = (input.as_ref(), hit) {
                    self.act(h, action, &layout);
                    unsafe {
                        let _ = SetFocus(Some(i.field.0));
                    }
                    return Ok(Redraw);
                }
                if !self.finish_label(input) {
                    return Ok(Redraw);
                }
                unsafe {
                    let _ = SetFocus(Some(h));
                }
                self.keyboard = None;
                self.notice = None;
                if let Some(b) = hit {
                    self.act(h, b, &layout);
                } else if canvas.contains(xy.0, xy.1) {
                    let pan = m == WM_MBUTTONDOWN || held(VK_SPACE);
                    let pt = self.image_point(frame, xy);
                    if !pan && self.tool == Tool::SelectText {
                        self.reading.clear();
                        if on_photo && !self.reading.words.is_empty() {
                            let at = self.reading_point(frame, xy);
                            self.reading.selection.start(&self.reading.words, at);
                            if msg.message == WM_LBUTTONDBLCLK && self.reading.selection.active() {
                                self.begin_replacement(h, input);
                                return Ok(Redraw);
                            }
                            self.drag = Some(Drag::default());
                            unsafe {
                                let _ = SetCapture(h);
                            }
                        }
                    } else if !pan && self.tool == Tool::Text {
                        if on_photo && !typing {
                            *input = Some(Input::new(h, pt, xy, &layout, s)?);
                        }
                    } else if pan || on_photo {
                        let mut drag = Drag { points: vec![pt], pan: pan.then_some(xy), middle: m == WM_MBUTTONDOWN, ..Default::default() };
                        if !pan && self.tool == Tool::Move {
                            let tolerance = (3. * self.doc.pixels().w as f32 / frame.w).round().clamp(1., 32.) as u32;
                            drag.object = self.doc.hit_test(pt, tolerance);
                            if drag.object.is_none() {
                                self.notice = Some(tr("Click a mark or text added in this editor."));
                                return Ok(Redraw);
                            }
                        }
                        unsafe {
                            let _ = SetCapture(h);
                        }
                        self.drag = Some(drag);
                    }
                }
            }
            WM_LBUTTONUP if self.close_pressed => {
                self.close_pressed = false;
                release(h);
                if hit == Some(Action::Close) {
                    self.act(h, Action::Close, &layout);
                }
            }
            WM_LBUTTONUP | WM_MBUTTONUP => {
                if (m == WM_MBUTTONUP) != self.drag.as_ref().is_some_and(|d| d.middle) {
                    return Ok(Handled);
                }
                if let Some(i) = input.as_mut() {
                    if let Some(anchor) = i.selecting.take() {
                        if let Some(pos) = self.edit.as_ref().and_then(|e| e.offset_at(self.reading_point(frame, xy), true)) {
                            i.select(self, anchor, pos);
                        }
                        release(h);
                        return Ok(Redraw);
                    }
                }
                if self.drag.is_none() {
                    return Ok(Handled);
                }
                self.move_drag(canvas, xy);
                if let Some(d) = self.drag.take() {
                    release(h);
                    self.finish_drag(d);
                }
            }
            WM_MOUSEWHEEL => {
                if self.drag.is_none() && canvas.contains(xy.0, xy.1) {
                    let delta = (msg.wParam.0 >> 16) as i16;
                    self.zoom_at(canvas, xy, 1.2_f32.powf(delta as f32 / 120.));
                    if let Some(i) = input.as_ref() {
                        i.reposition(self, &layout, s)?;
                    }
                }
            }
            WM_KEYDOWN => {
                if self.edit.is_some() {
                    match k {
                        VK_ESCAPE => {
                            self.end_replacement(h, input, false);
                        }
                        VK_RETURN => {
                            self.end_replacement(h, input, true);
                        }
                        _ => return Ok(Handled),
                    }
                    return Ok(Redraw);
                }
                if k == VK_ESCAPE {
                    if std::mem::take(&mut self.close_pressed) || self.drag.take().is_some() {
                        release(h);
                        if self.tool == Tool::SelectText {
                            self.reading.clear();
                        }
                    } else if self.tool == Tool::SelectText && self.reading.has_selection() {
                        self.reading.clear();
                        self.notice = None;
                    } else if self.confirm(h) {
                        return Ok(Quit);
                    }
                } else if self.drag.is_some() {
                    return Ok(Handled);
                } else if k == VK_TAB {
                    let controls: Vec<_> = layout.buttons.iter().map(|(a, _)| *a).filter(|&a| self.enabled(a)).collect();
                    let pos = controls.iter().position(|a| Some(*a) == self.keyboard);
                    let n = controls.len();
                    let next = if held(VK_SHIFT) { (pos.unwrap_or(0) + n - 1) % n } else { pos.map_or(0, |i| (i + 1) % n) };
                    self.keyboard = Some(controls[next]);
                    self.notice = None;
                } else if let Some(a) = if k == VK_RETURN { self.keyboard } else { keys(k, self.tool, held(VK_CONTROL), held(VK_SHIFT)) } {
                    if a == Action::EditText {
                        self.begin_replacement(h, input);
                    } else {
                        self.act(h, a, &layout);
                    }
                } else {
                    return Ok(Pass);
                }
            }
            _ => return Ok(Pass),
        }
        Ok(Redraw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photo::default_palette;
    use smooth_core::rect;
    use smooth_platform::image::Pixels;
    use std::sync::Arc;

    fn sample() -> Pixels {
        Pixels { w: 336, h: 220, bgra: vec![255; 336 * 220 * 4] }
    }
    #[test]
    fn resizing_is_only_available_on_the_restored_frame() {
        for (x, y, edge) in [(1., 1., HTTOPLEFT), (400., 1., HTTOP), (799., 1., HTTOPRIGHT), (799., 599., HTBOTTOMRIGHT), (1., 599., HTBOTTOMLEFT), (400., 599., HTBOTTOM)] {
            assert_eq!(hit_test(800., 600., x, y, false), edge);
            assert!(matches!(hit_test(800., 600., x, y, true), HTCAPTION | HTCLIENT));
        }
    }
    #[test]
    fn controls_are_accessible_at_compact_and_normal_widths() {
        for (w, h) in [(660., 450.), (664., 416.), (770., 570.), (864., 565.), (880., 620.), (1080., 720.)] {
            for (tool, editing) in TOOLS.into_iter().map(|t| (t, false)).chain([(Tool::SelectText, true)]) {
                let l = Layout::new(w, h, tool).editing(editing);
                if editing {
                    assert_eq!(l.canvas, Layout::new(w, h, tool).canvas);
                }
                assert_eq!(hit_test(w, h, 100., 37., false), HTCAPTION);
                assert!(l.canvas.bottom() + 36. < h);
                for &(a, r) in &l.buttons {
                    assert!(r.x >= 0. && r.y >= 0. && r.right() <= w && r.bottom() <= h, "{a:?} {r:?}");
                    assert_eq!(l.at(r.cx(), r.cy()), Some(a));
                    assert_eq!(hit_test(w, h, r.cx(), r.cy(), false), HTCLIENT);
                    assert!(r.right() <= l.canvas.x || r.bottom() <= l.canvas.y || r.y >= l.canvas.bottom());
                    for &(b, other) in &l.buttons {
                        if b != a {
                            let dx = r.right().min(other.right()) - r.x.max(other.x);
                            let dy = r.bottom().min(other.bottom()) - r.y.max(other.y);
                            assert!(dx < 0.01 || dy < 0.01, "{a:?} overlaps {b:?}");
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn copy_commands_keep_image_and_recognised_text_separate() {
        assert_eq!(keys(VK_9, Tool::Pen, false, false), Some(Action::Tool(Tool::SelectText)));
        assert_eq!(keys(VK_A, Tool::SelectText, true, false), Some(Action::SelectAll));
        assert_eq!(keys(VK_A, Tool::Pen, true, false), None);
        assert_eq!(keys(VK_C, Tool::SelectText, true, false), Some(Action::CopyText));
        assert_eq!(keys(VK_C, Tool::Text, true, false), Some(Action::Copy));
        let mut e = Editor::new(sample(), None, default_palette(true));
        e.tool = Tool::SelectText;
        assert!(!e.enabled(Action::CopyText));
        assert_eq!(e.copy_data(Action::CopyText), None);
        assert_eq!(e.copy_data(Action::Copy), Some(Clip::Image(sample())));
    }

    #[test]
    fn select_in_a_hidden_editor_without_touching_the_system_clipboard() -> Result<()> {
        unsafe {
            RoInitialize(RO_INIT_SINGLETHREADED)?;
        }
        let _apt = Apartment;
        use windows::{Globalization::Language, Media::Ocr::OcrEngine};
        let lang = Language::CreateLanguage(&HSTRING::from("en-US"))?;
        if !OcrEngine::IsLanguageSupported(&lang)? {
            return Ok(());
        }
        let win = Window::new(true)?;
        let h = win.0;
        let (w, height, s) = client(h)?;
        let l = Layout::new(w, height, Tool::SelectText);
        let mut e = Editor::new(sample(), None, default_palette(true));
        assert!(e.doc.apply(Tool::Text, &[(25, 35)], 0, 29, "Hello world"));
        assert!(e.doc.apply(Tool::Text, &[(25, 95)], 0, 29, "Open file"));
        e.doc.mark_saved();
        let original = e.doc.pixels().clone();
        let wait = |e: &mut Editor| -> Result<()> {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(12);
            while e.reading.busy() {
                assert!(std::time::Instant::now() < end, "recognition timed out");
                let mut m = MSG::default();
                if unsafe { PeekMessageW(&mut m, Some(h), reading::READY, reading::READY, PM_REMOVE) }.as_bool() {
                    e.event(h, &m, &mut None)?;
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            Ok(())
        };
        e.act(h, Action::Tool(Tool::SelectText), &l);
        assert!(e.reading.busy());
        e.act(h, Action::SelectAll, &l);
        wait(&mut e)?;
        let all = e.reading.selected();
        assert_eq!(all.to_lowercase(), "hello world\r\nopen file");
        assert_eq!(e.copy_data(Action::CopyText), Some(Clip::Text(all.clone())));
        let xy = |e: &Editor, index: usize, portion: f32| {
            let word = &e.reading.words[index];
            let frame = e.frame(l.canvas);
            let k = frame.w / e.doc.pixels().w as f32;
            (frame.x + (word.x + word.w * portion) * k, frame.y + (word.y + word.h * 0.5) * k)
        };
        let send = |e: &mut Editor, message: u32, (x, y): XY| -> Result<()> {
            let m = MSG { hwnd: h, message, lParam: LPARAM((x * s).round() as isize | (((y * s).round() as isize) << 16)), ..Default::default() };
            e.event(h, &m, &mut None)?;
            Ok(())
        };
        e.zoom_at(l.canvas, xy(&e, 1, 0.5), 1.25);
        e.pan.0 -= 12.;
        e.bound_pan(l.canvas);
        let word = xy(&e, 1, 0.5);
        send(&mut e, WM_LBUTTONDOWN, word)?;
        send(&mut e, WM_LBUTTONUP, word)?;
        assert_eq!(e.reading.selected().to_lowercase(), "world");
        // Drive the real native edit control, including its change message.
        // The preview is non-destructive, and one undo restores every byte.
        let mut input = None;
        for key in [VK_ESCAPE, VK_RETURN] {
            let msg = MSG { hwnd: h, message: WM_LBUTTONDBLCLK, lParam: LPARAM((word.0 * s).round() as isize | (((word.1 * s).round() as isize) << 16)), ..Default::default() };
            e.event(h, &msg, &mut input)?;
            let child = input.as_ref().expect("replacement input").field.0;
            assert_eq!(e.edit.as_ref().unwrap().original.to_lowercase(), "world");
            assert_eq!(e.edit.as_ref().unwrap().selection(), 0..5);
            let mut native = RECT::default();
            let mut client_area = RECT::default();
            unsafe {
                GetWindowRect(child, &mut native)?;
                GetWindowRect(h, &mut client_area)?;
            }
            assert!(native.right <= client_area.left, "no visible replacement field");
            let sync = |e: &mut Editor, input: &mut Option<Input>| -> Result<()> {
                let mut changed = MSG::default();
                while unsafe { PeekMessageW(&mut changed, Some(h), EDIT_CHANGED, EDIT_CHANGED, PM_REMOVE) }.as_bool() {
                    e.event(h, &changed, input)?;
                }
                Ok(())
            };
            let click = |e: &mut Editor, input: &mut Option<Input>, message, (x, y): XY| -> Result<()> {
                let m = MSG { hwnd: h, message, lParam: LPARAM((x * s).round() as isize | (((y * s).round() as isize) << 16)), ..Default::default() };
                e.event(h, &m, input)?;
                Ok(())
            };
            let type_char = |e: &mut Editor, input: &mut Option<Input>, ch: char| -> Result<()> {
                unsafe {
                    SendMessageW(child, WM_CHAR, Some(WPARAM(ch as usize)), Some(LPARAM(1)));
                }
                sync(e, input)
            };
            // Typing replaces the initially selected word, including at a
            // non-unit zoom and pan. Click inside the replacement to insert.
            for ch in "rver".chars() {
                type_char(&mut e, &mut input, ch)?;
            }
            assert_eq!(e.edit.as_ref().unwrap().value, "rver");
            let boundary = |e: &mut Editor, pos| {
                let frame = e.frame(l.canvas);
                let k = frame.w / e.doc.pixels().w as f32;
                let edit = e.edit.as_mut().unwrap();
                let old = edit.selection();
                edit.select(pos, pos);
                let r = edit.caret().unwrap();
                edit.select(old.start, old.end);
                (frame.x + r.x * k, frame.y + r.cy() * k)
            };
            let at = boundary(&mut e, 1);
            click(&mut e, &mut input, WM_LBUTTONDOWN, at)?;
            click(&mut e, &mut input, WM_LBUTTONUP, at)?;
            assert_eq!(e.edit.as_ref().unwrap().selection(), 1..1);
            type_char(&mut e, &mut input, 'i')?;
            assert_eq!(e.edit.as_ref().unwrap().value, "river");
            // Navigation changes the caret without EN_CHANGE.
            let arrow = MSG { hwnd: child, message: WM_KEYDOWN, wParam: WPARAM(VK_RIGHT.0 as usize), lParam: LPARAM(1), ..Default::default() };
            assert!(e.event(h, &arrow, &mut input)? == Response::Pass);
            unsafe {
                DispatchMessageW(&arrow);
            }
            sync(&mut e, &mut input)?;
            assert_eq!(e.edit.as_ref().unwrap().selection(), 3..3);
            // Select backwards and replace just the middle of the word.
            let old_view = (e.pan, e.zoom);
            e.zoom_at(l.canvas, word, 1.4);
            let from = boundary(&mut e, 4);
            let to = boundary(&mut e, 1);
            for (message, point) in [(WM_LBUTTONDOWN, from), (WM_MOUSEMOVE, to), (WM_LBUTTONUP, to)] {
                click(&mut e, &mut input, message, point)?;
            }
            assert_eq!(e.edit.as_ref().unwrap().selection(), 1..4);
            type_char(&mut e, &mut input, 'и')?;
            assert_eq!(e.edit.as_ref().unwrap().value, "rиr");
            (e.pan, e.zoom) = old_view;
            input.as_ref().unwrap().select(&mut e, 1, 2);
            for ch in "ive".chars() {
                type_char(&mut e, &mut input, ch)?;
            }
            let preview = e.edit.as_ref().unwrap();
            assert_eq!(preview.value, "river");
            assert!(preview.patch.is_some(), "{:?}", preview.error);
            let (face, color) = preview.current();
            let editing = Layout::new(w, height, Tool::SelectText).editing(true);
            use crate::photo::replacement::Style;
            for action in [Style::Next, Style::Larger, Style::Bold, Style::Italic] {
                e.act(h, Action::Style(action), &editing);
            }
            let (modified, tint) = e.edit.as_ref().unwrap().current();
            assert_eq!(modified.size, face.size + 1);
            assert_ne!(modified.family, face.family);
            assert_ne!(modified.italic, face.italic);
            assert_eq!(tint, color);
            e.act(h, Action::Style(Style::Reset), &editing);
            assert_eq!(e.edit.as_ref().unwrap().current(), (face, color));
            let draft = e.edit.as_mut().unwrap();
            draft.update(e.doc.pixels(), "Long ".repeat(50));
            assert!(draft.error.is_some() && draft.patch.is_none());
            draft.update(e.doc.pixels(), "river".into());
            assert_eq!(e.doc.pixels(), &original);
            assert!(!e.doc.dirty());
            let pressed = MSG { hwnd: child, message: WM_KEYDOWN, wParam: WPARAM(key.0 as usize), ..Default::default() };
            e.event(h, &pressed, &mut input)?;
            assert!(input.is_none() && e.edit.is_none());
            if key == VK_RETURN {
                assert!(e.doc.dirty());
                assert_ne!(e.doc.pixels(), &original);
                let changed = e.doc.pixels().clone();
                wait(&mut e)?;
                e.reading.select_all();
                assert!(e.reading.selected().to_lowercase().contains("river"));
                e.act(h, Action::Undo, &l);
                e.act(h, Action::Redo, &l);
                assert_eq!(e.doc.pixels(), &changed);
                e.act(h, Action::Undo, &l);
                wait(&mut e)?;
            }
            assert!(!e.doc.dirty());
            assert_eq!(e.doc.pixels(), &original);
        }
        let (a, b) = (xy(&e, 1, 0.05), xy(&e, 2, 0.95));
        for (from, to) in [(a, b), (b, a)] {
            send(&mut e, WM_LBUTTONDOWN, from)?;
            send(&mut e, WM_MOUSEMOVE, to)?;
            send(&mut e, WM_LBUTTONUP, to)?;
            assert_eq!(e.reading.selected().to_lowercase(), "world\r\nopen");
        }
        assert!(e.start_edit());
        let draft = e.edit.as_mut().unwrap();
        assert!(draft.multiline());
        draft.update(e.doc.pixels(), "river\r\nSave".into());
        assert!(draft.patch.is_some());
        let mut top = 0.;
        for i in [0, 2, 5, 7, 10, 11] {
            draft.select(i, i);
            let caret = draft.caret().unwrap();
            if i == 0 {
                top = caret.y;
            }
            assert_eq!(caret.y > top, i >= 7);
            assert_eq!(draft.offset_at((caret.x, caret.cy()), false), Some(i));
        }
        draft.update(e.doc.pixels(), String::new());
        assert!(draft.patch.is_some() && draft.caret().is_some());
        draft.update(e.doc.pixels(), "a\r\nb\r\nc".into());
        assert!(draft.error.is_some());
        e.end_replacement(h, &mut input, false);
        let esc = MSG { hwnd: h, message: WM_KEYDOWN, wParam: WPARAM(VK_ESCAPE.0 as usize), ..Default::default() };
        assert!(e.event(h, &esc, &mut None)? == Response::Redraw);
        assert!(!e.enabled(Action::CopyText));
        assert!(!e.doc.dirty());
        assert_eq!(e.doc.pixels(), &original);
        e.act(h, Action::Tool(Tool::Crop), &l);
        e.apply(&[(0, 0), (335, 85)], "");
        assert!(e.reading.words.is_empty());
        e.act(h, Action::Tool(Tool::SelectText), &l);
        e.act(h, Action::SelectAll, &l);
        wait(&mut e)?;
        assert_eq!(e.reading.selected().to_lowercase(), "hello world");
        e.act(h, Action::Undo, &l);
        e.act(h, Action::Redo, &l);
        e.act(h, Action::SelectAll, &l);
        wait(&mut e)?;
        assert_eq!(e.reading.selected().to_lowercase(), "hello world");
        assert!(!unsafe { IsWindowVisible(h) }.as_bool());
        Ok(())
    }

    #[test]
    fn zoom_keeps_the_pixel_under_the_pointer_and_clips_to_the_photo() {
        let mut e = Editor::new(sample(), None, default_palette(true));
        let canvas = rect(35., 80., 600., 324.);
        let cursor = (340., 252.);
        let pixel = e.image_point(e.frame(canvas), cursor);
        e.zoom_at(canvas, cursor, 4.);
        let r = e.frame(canvas);
        assert_eq!(e.image_point(r, cursor), pixel);
        assert_eq!(e.image_point(r, (r.right(), r.bottom())), (335, 219));
        assert_eq!(e.image_point(r, (r.x - 1., r.y - 1.)), (0, 0));
    }
    #[test]
    fn release_only_finishes_the_owning_button_and_edits_are_reversible() -> Result<()> {
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
        let _apt = Apartment;
        let _queue =
            unsafe { CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA })? };
        let win = Window::new(true)?;
        let h = win.0;
        let gfx = Gfx::new()?;
        let layers = EditorLayers::new(&gfx)?;
        let mut e = Editor::new(sample(), None, default_palette(true));
        let (w, height, s) = client(h)?;
        let l = Layout::new(w, height, Tool::Pen);
        let press = |e: &mut Editor, m: u32, (x, y): XY| -> Result<()> {
            let msg = MSG { hwnd: h, message: m, lParam: LPARAM((x * s).round() as isize | (((y * s).round() as isize) << 16)), ..Default::default() };
            let response = e.event(h, &msg, &mut None)?;
            if matches!(response, Response::Ink | Response::Redraw) {
                e.draw(h, &layers, response == Response::Ink)?;
            }
            Ok(())
        };
        let choose = |e: &mut Editor, action: Action| -> Result<()> {
            let at = Layout::new(w, height, e.tool).buttons.into_iter().find(|(a, _)| *a == action).unwrap().1.center_point();
            press(e, WM_LBUTTONDOWN, at)?;
            press(e, WM_LBUTTONUP, at)
        };
        choose(&mut e, Action::Smooth(2))?;
        assert_eq!(e.smoothing, 2);
        let f = e.frame(l.canvas);
        let mid = f.center_point();
        press(&mut e, WM_LBUTTONDOWN, (mid.0 - 50., mid.1))?;
        press(&mut e, WM_MBUTTONDOWN, mid)?;
        press(&mut e, WM_MBUTTONUP, mid)?;
        assert!(e.drag.is_some() && !e.doc.dirty());
        press(&mut e, WM_MOUSEMOVE, mid)?;
        press(&mut e, WM_LBUTTONUP, (mid.0 + 50., mid.1))?;
        let before = e.doc.pixels().clone();
        assert!(e.doc.hit_test((168, 110), 1).is_some());
        choose(&mut e, Action::Tool(Tool::Move))?;
        let moved = e.frame(Layout::new(w, height, e.tool).canvas);
        let to = (moved.cx(), moved.cy() + 40.);
        press(&mut e, WM_LBUTTONDOWN, moved.center_point())?;
        press(&mut e, WM_MOUSEMOVE, to)?;
        assert_eq!(e.doc.pixels(), &before);
        press(&mut e, WM_LBUTTONUP, to)?;
        let after = e.doc.pixels().clone();
        let pt = e.image_point(moved, to);
        assert!(e.doc.hit_test((168, 110), 1).is_none() && e.doc.hit_test(pt, 1).is_some());
        choose(&mut e, Action::Tool(Tool::Eraser))?;
        choose(&mut e, Action::Width(1))?;
        let erase = (mid.0, mid.1 + (pt.1 - 110) as f32 * f.h / 220.);
        press(&mut e, WM_LBUTTONDOWN, erase)?;
        press(&mut e, WM_LBUTTONUP, erase)?;
        assert!(e.doc.hit_test(pt, 1).is_none());
        choose(&mut e, Action::Undo)?;
        assert_eq!(e.doc.pixels(), &after);
        choose(&mut e, Action::Undo)?;
        assert_eq!(e.doc.pixels(), &before);
        choose(&mut e, Action::Undo)?;
        assert_eq!(e.doc.pixels(), &sample());
        assert_eq!(keys(VK_E, Tool::Pen, false, false), Some(Action::Tool(Tool::Eraser)));
        assert_eq!(keys(VK_V, Tool::Pen, false, false), Some(Action::Tool(Tool::Move)));
        press(&mut e, WM_MBUTTONDOWN, mid)?;
        press(&mut e, WM_LBUTTONUP, mid)?;
        assert!(e.drag.is_some());
        press(&mut e, WM_MBUTTONUP, mid)?;
        assert!(e.drag.is_none());
        Ok(())
    }

    #[test]
    fn pen_leaving_the_photo_does_not_draw_along_its_border() {
        let mut e = Editor::new(sample(), None, default_palette(true));
        let canvas = rect(0., 0., 372., 256.);
        let f = e.frame(canvas);
        e.drag = Some(Drag { points: vec![(35, 35)], ..Default::default() });
        for (x, y) in [(-10., 35.), (-10., 180.), (35., 180.)] {
            e.move_drag(canvas, (f.x + x, f.y + y));
        }
        let d = e.drag.take().unwrap();
        assert!(d.points.contains(&crate::photo::model::BREAK));
        e.finish_drag(d);
        assert!(e.doc.hit_test((0, 110), 2).is_none());
        assert!(e.doc.hit_test((2, 35), 2).is_some());
        assert!(e.doc.hit_test((2, 180), 2).is_some());
        e.history(Action::Undo);
        assert_eq!(e.doc.pixels(), &sample());
    }
    #[test]
    fn pen_stays_with_pointer_in_hidden_window() -> Result<()> {
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
        let _apt = Apartment;
        let _queue =
            unsafe { CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA })? };
        let win = Window::new(true)?;
        let h = win.0;
        let gfx = Gfx::new()?;
        let target = unsafe { gfx.compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(h, false)? };
        let layers = EditorLayers::new(&gfx)?;
        target.SetRoot(&layers.base.visual)?;
        let bench = std::env::var_os("OPAL_PEN_BENCH").is_some();
        if bench {
            // The monitor under the pointer can change between runs.
            unsafe { SetWindowPos(h, None, 0, 0, 1120, 790, SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER)? };
        }
        let (w, height, s) = client(h)?;
        let original = Arc::new(if bench { Pixels { w: 3840, h: 2160, bgra: vec![255; 3840 * 2160 * 4] } } else { sample() });
        let mut e = Editor::from_source(Source::Memory(original.clone()), default_palette(true))?;
        let send = |e: &mut Editor, message, (x, y): XY| -> Result<Response> {
            let (px, py) = ((x * s).round() as isize, (y * s).round() as isize);
            let msg = MSG { hwnd: h, message, lParam: LPARAM(px | (py << 16)), ..Default::default() };
            let result = e.event(h, &msg, &mut None)?;
            if matches!(result, Response::Redraw | Response::Ink) {
                e.draw(h, &layers, result == Response::Ink)?;
            }
            Ok(result)
        };
        for tool in [Tool::Pen, Tool::Marker] {
            e.tool = tool;
            let canvas = Layout::new(w, height, tool).canvas;
            let frame = e.frame(canvas);
            let pos = |i: usize| {
                let t = i as f32 * 0.035;
                (frame.cx() + 0.36 * frame.w * t.sin(), frame.cy() + 0.34 * frame.h * (2. * t).sin())
            };
            send(&mut e, WM_LBUTTONDOWN, pos(0))?;
            assert!(layers.ink.visual.IsVisible()?);
            assert!(send(&mut e, WM_MOUSEMOVE, pos(0))? == Response::Handled);
            let count = if bench { 240 } else { 16 };
            let mut times = vec![];
            for i in 1..=count {
                let at = pos(i);
                let start = std::time::Instant::now();
                let response = send(&mut e, WM_MOUSEMOVE, at)?;
                times.push(start.elapsed().as_micros());
                assert!(response == Response::Ink || response == Response::Handled);
                let xy = ((at.0 * s).round() / s, (at.1 * s).round() / s);
                assert_eq!(e.drag.as_ref().unwrap().points.last(), Some(&e.image_point(frame, xy)));
            }
            if bench {
                times.sort_unstable();
                println!("{tool:?} {count} moves, {w}x{height} @{s} median={}us p95={}us sum={}us", times[count / 2], times[count * 95 / 100], times.iter().sum::<u128>());
            }
            assert!(e.doc.pixels().bgra == original.bgra);
            let end = (frame.x + frame.w * 0.93, frame.cy());
            send(&mut e, WM_LBUTTONUP, end)?;
            assert!(!layers.ink.visual.IsVisible()?);
            let (x, y) = e.image_point(frame, ((end.0 * s).round() / s, (end.1 * s).round() / s));
            let offset = (y as usize * original.w as usize + x as usize) * 4;
            assert_ne!(&e.doc.pixels().bgra[offset..offset + 4], &[255; 4]);
            e.history(Action::Undo);
            assert!(e.doc.pixels().bgra == original.bgra);
            if !bench {
                for zoom in [0.5, 1.5, 4.] {
                    e.zoom = zoom;
                    let frame = e.frame(canvas);
                    let from = frame.center_point();
                    let to = (from.0 + 59., from.1 - 21.);
                    send(&mut e, WM_LBUTTONDOWN, from)?;
                    assert!(send(&mut e, WM_MOUSEMOVE, to)? == Response::Ink);
                    let damage = e.stroke_damage(frame).unwrap();
                    assert!(damage.contains(from.0, from.1) && damage.contains(to.0, to.1));
                    send(&mut e, WM_RBUTTONDOWN, to)?;
                    assert!(!layers.ink.visual.IsVisible()? && e.drag.is_none());
                    assert!(e.doc.pixels().bgra == original.bgra);
                }
                e.reset_view();
            }
        }
        assert!(!unsafe { IsWindowVisible(h) }.as_bool());
        Ok(())
    }
    #[test]
    fn oversized_label_stays_editable_until_it_fits() -> Result<()> {
        let win = Window::new(true)?;
        let h = win.0;
        let mut editor = Editor::new(sample(), None, default_palette(true));
        editor.tool = Tool::Text;
        let (w, height, scale) = client(h)?;
        let layout = Layout::new(w, height, editor.tool);
        let mut input = Some(Input::new(h, (335, 219), layout.canvas.center_point(), &layout, scale)?);
        let field = input.as_ref().unwrap().field.0;
        let long = HSTRING::from("abc".repeat(250));
        unsafe {
            SendMessageW(field, windows::Win32::UI::Controls::EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(long.as_ptr() as isize)));
        }
        let enter = MSG { hwnd: field, message: WM_KEYDOWN, wParam: WPARAM(VK_RETURN.0 as usize), ..Default::default() };
        editor.event(h, &enter, &mut input)?;
        assert!(input.is_some() && editor.notice.is_some() && !editor.doc.dirty());
        assert_eq!(unsafe { GetWindowTextLengthW(field) }, 750);
        let close = MSG { hwnd: h, message: CLOSE, ..Default::default() };
        assert!(editor.event(h, &close, &mut input)? == Response::Redraw);
        assert!(input.is_some());
        unsafe { SetWindowTextW(field, w!("Label"))? };
        editor.event(h, &enter, &mut input)?;
        assert!(input.is_none() && editor.notice.is_none() && editor.doc.dirty());
        editor.history(Action::Undo);
        assert_eq!(editor.doc.pixels(), &sample());
        Ok(())
    }
    #[test]
    fn editor_draws_and_undoes_in_a_private_hidden_window() -> Result<()> {
        unsafe {
            RoInitialize(RO_INIT_SINGLETHREADED)?;
        }
        let _apt = Apartment;
        let _queue =
            unsafe { CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA })? };
        let win = Window::new(true)?;
        let h = win.0;
        let mut outer = RECT::default();
        let mut inner = RECT::default();
        unsafe {
            GetWindowRect(h, &mut outer)?;
            GetClientRect(h, &mut inner)?;
        }
        assert_eq!((inner.right, inner.bottom), (outer.right - outer.left, outer.bottom - outer.top));
        let gfx = Gfx::new()?;
        let target = unsafe { gfx.compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(h, false)? };
        let layers = EditorLayers::new(&gfx)?;
        target.SetRoot(&layers.base.visual)?;
        let original = Arc::new(sample());
        let mut e = Editor::from_source(Source::Memory(original.clone()), default_palette(true))?;
        e.draw(h, &layers, false)?;
        let (w, height, s) = client(h)?;
        let l = Layout::new(w, height, e.tool);
        let r = e.frame(l.canvas);
        let send = |e: &mut Editor, m: u32, (x, y): XY| -> Result<()> {
            let msg = MSG { hwnd: h, message: m, lParam: LPARAM((x * s) as isize | (((y * s) as isize) << 16)), ..Default::default() };
            e.event(h, &msg, &mut None)?;
            Ok(())
        };
        let click = |e: &mut Editor, a| -> Result<()> {
            let rect = l.buttons.iter().find(|t| t.0 == a).unwrap().1;
            send(e, WM_LBUTTONDOWN, rect.center_point())
        };
        click(&mut e, Action::Close)?;
        assert!(e.close_pressed);
        send(&mut e, WM_LBUTTONUP, r.center_point())?;
        assert!(!e.close_pressed);
        click(&mut e, Action::Tool(Tool::Arrow))?;
        send(&mut e, WM_LBUTTONDOWN, (r.cx() - 60., r.cy() - 45.))?;
        send(&mut e, WM_MOUSEMOVE, r.center_point())?;
        e.draw(h, &layers, false)?;
        send(&mut e, WM_LBUTTONUP, (r.cx() + 60., r.cy() + 45.))?;
        assert_ne!(e.doc.pixels(), original.as_ref());
        click(&mut e, Action::Undo)?;
        assert!(!e.doc.dirty());
        assert_eq!(e.doc.pixels(), original.as_ref());
        click(&mut e, Action::Redo)?;
        assert!(e.doc.dirty());
        e.draw(h, &layers, false)?;
        assert!(!unsafe { IsWindowVisible(h) }.as_bool());
        Ok(())
    }
}
