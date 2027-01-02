//! Opal Typing overlays. The worker never waits for a paint or sends text to a
//! window. Only DirectWrite sees the proposed suffix. There is no screen capture.
use smooth_core::color::{Color, Palette};
use smooth_core::config::{TypingAccept, TypingEffect};
use smooth_core::{rect, Rect};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{w, Error, Result};
use windows::Win32::Foundation::{COLORREF, E_FAIL, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;

enum Visual {
    Hint { rest: String, key: TypingAccept, below: bool, eco: bool },
    Flash(TypingEffect),
}

struct Request {
    owner: isize,
    bounds: [i32; 4],
    pal: Palette,
    visual: Visual,
    serial: usize,
    opacity: u8,
}

enum Message {
    Paint(Box<Request>),
    Hide,
    Stop,
}

// Acceptance must be disabled immediately on hide(), even if an old frame is
// still being rasterized. A late paint can only acknowledge its own serial.
#[derive(Default)]
struct Visibility {
    wanted: AtomicUsize,
    shown: AtomicUsize,
}

struct Worker {
    tx: mpsc::Sender<Message>,
    handle: JoinHandle<()>,
}

#[derive(Default)]
pub struct Effects {
    worker: OnceLock<Option<Worker>>,
    state: Arc<Visibility>,
}

impl Effects {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(&self, owner: isize, caret: [i32; 4], below: bool, rest: String, accept: TypingAccept, pal: Palette, eco: bool, opacity: u8) {
        if rest.is_empty() {
            return self.hide();
        }
        self.paint(owner, caret, pal, opacity, Visual::Hint { rest, key: accept, below, eco });
    }

    pub fn flash(&self, owner: isize, rect: [i32; 4], effect: TypingEffect, pal: Palette, opacity: u8) {
        if matches!(effect, TypingEffect::Off) {
            return self.hide();
        }
        self.paint(owner, rect, pal, opacity, Visual::Flash(effect));
    }

    fn paint(&self, owner: isize, bounds: [i32; 4], pal: Palette, opacity: u8, visual: Visual) {
        let serial = self.state.wanted.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        let worker = self.worker.get_or_init(|| {
            let state = self.state.clone();
            let (tx, rx) = mpsc::channel();
            let handle = thread::Builder::new().name("Opal Typing FX".into()).spawn(move || run(rx, state)).ok()?;
            Some(Worker { tx, handle })
        });
        if let Some(worker) = worker {
            let _ = worker.tx.send(Message::Paint(Box::new(Request { owner, bounds, pal, opacity: opacity.clamp(30, 100), visual, serial })));
        }
    }

    pub fn hide(&self) {
        self.state.wanted.fetch_add(1, Ordering::SeqCst);
        if let Some(Some(worker)) = self.worker.get() {
            let _ = worker.tx.send(Message::Hide);
        }
    }

    pub fn visible(&self) -> bool {
        let shown = self.state.shown.load(Ordering::SeqCst);
        shown != 0 && shown == self.state.wanted.load(Ordering::SeqCst)
    }
}

impl Drop for Effects {
    fn drop(&mut self) {
        if let Some(Some(worker)) = self.worker.take() {
            let _ = worker.tx.send(Message::Stop);
            let _ = worker.handle.join();
        }
    }
}

fn foreground(owner: isize) -> bool {
    owner != 0 && unsafe { GetForegroundWindow().0 as isize == owner }
}

// There is no HWND or periodic wake-up at rest. The two factories are shared by
// all paints on this thread. No second compositor or D3D device is required.
fn run(rx: mpsc::Receiver<Message>, state: Arc<Visibility>) {
    let Ok(renderer) = Renderer::new() else { return };
    let mut active: Option<Popup> = None;
    let mut wait = Duration::ZERO;
    loop {
        let message = if active.is_some() {
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return;
                    }
                    DispatchMessageW(&msg);
                }
            }
            match rx.recv_timeout(wait) {
                Ok(message) => Some(message),
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => None,
            }
        } else {
            let Ok(message) = rx.recv() else { return };
            Some(message)
        };
        match message {
            Some(Message::Stop) => return,
            Some(Message::Paint(r)) => {
                if matches!(r.visual, Visual::Hint { .. }) && r.serial != state.wanted.load(Ordering::SeqCst) {
                    continue;
                }
                active = Popup::new(&renderer, *r);
            }
            Some(Message::Hide) if active.as_ref().is_some_and(Popup::is_hint) => active = None,
            Some(Message::Hide) | None => (),
        }
        if let Some(delay) = active.as_mut().and_then(|popup| popup.tick(&state)) {
            wait = Duration::from_millis(delay);
        } else {
            state.shown.store(0, Ordering::SeqCst);
            active = None;
        }
    }
}

struct Popup {
    window: HWND,
    canvas: Canvas,
    at: POINT,
    request: Request,
    start: Instant,
    last_alpha: u8,
}

impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.window);
        }
    }
}

fn screen([left, top, right, bottom]: [i32; 4]) -> Option<(RECT, f32)> {
    if right < left || bottom <= top || bottom.checked_sub(top)? > 2048 || right.checked_sub(left)? > 8192 {
        return None;
    }
    unsafe {
        let at = POINT { x: right.saturating_sub(1).max(left), y: top.midpoint(bottom) };
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let (mut x, mut y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        Some((info.rcWork, (x as f32 / 96.0).clamp(1.0, 5.0)))
    }
}

fn position([left, top, right, bottom]: [i32; 4], below: bool, size: SIZE, area: RECT, scale: f32) -> POINT {
    let gap = (3.0 * scale).round() as i32;
    let x_max = (area.right - size.cx).max(area.left);
    let y_max = (area.bottom - size.cy).max(area.top);
    let inline = right + gap;
    let (x, y) = if !below && inline <= x_max {
        (inline, top.midpoint(bottom) - size.cy / 2)
    } else {
        let under = bottom + gap;
        let over = top - gap - size.cy;
        (left, if under <= y_max || over < area.top { under } else { over })
    };
    POINT { x: x.clamp(area.left, x_max), y: y.clamp(area.top, y_max) }
}

impl Popup {
    fn new(renderer: &Renderer, request: Request) -> Option<Self> {
        if !foreground(request.owner) {
            return None;
        }
        let (area, scale) = screen(request.bounds)?;
        let (canvas, at) = match &request.visual {
            Visual::Hint { rest, key, below, .. } => {
                let limit = ((area.right - area.left) as f32 / scale).min(320.0);
                let canvas = renderer.hint(rest, *key, request.pal, scale, limit).ok()?;
                let at = position(request.bounds, *below, canvas.dib.size, area, scale);
                (canvas, at)
            }
            Visual::Flash(_) => {
                let [l, t, r, b] = request.bounds;
                let width = r.checked_sub(l)? as f32 / scale;
                let height = b.checked_sub(t)? as f32 / scale;
                if !(1.0..=1024.0).contains(&width) || !(1.0..=128.0).contains(&height) {
                    return None;
                }
                let pad = (PAD * scale) as i32;
                let canvas = renderer.canvas(width + PAD * 2.0, height + PAD * 2.0, scale).ok()?;
                (canvas, POINT { x: l - pad, y: t - pad })
            }
        };
        Self::hidden(canvas, at, request).ok()
    }

    fn hidden(canvas: Canvas, at: POINT, request: Request) -> Result<Self> {
        let style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
        let window = unsafe { CreateWindowExW(style, w!("STATIC"), w!(""), WS_POPUP, at.x, at.y, 0, 0, None, None, None, None)? };
        Ok(Self { window, canvas, at, request, start: Instant::now(), last_alpha: 0 })
    }

    fn upload(&self, alpha: u8) -> Result<()> {
        let dib = &self.canvas.dib;
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
        unsafe { UpdateLayeredWindow(self.window, None, Some(&self.at), Some(&dib.size), Some(dib.dc), Some(&POINT::default()), COLORREF::default(), Some(&blend), ULW_ALPHA) }
    }

    fn is_hint(&self) -> bool {
        matches!(self.request.visual, Visual::Hint { .. })
    }

    fn tick(&mut self, state: &Visibility) -> Option<u64> {
        if !foreground(self.request.owner) {
            return None;
        }
        let ms = self.start.elapsed().as_secs_f32() * 1000.0;
        let (opacity, delay) = match self.request.visual {
            Visual::Hint { eco, .. } => {
                if self.request.serial != state.wanted.load(Ordering::SeqCst) || ms > 10000.0 {
                    return None;
                }
                if eco || ms >= 95.0 {
                    (1.0, if eco { 80 } else { 45 })
                } else {
                    (1.0 - 0.88 * (1.0 - ms / 95.0).powi(3), 16)
                }
            }
            Visual::Flash(kind) => {
                let t = ms / 480.0;
                if t >= 1.0 {
                    return None;
                }
                self.canvas.paint(|c| c.mark(c.area().inset(PAD, PAD), kind, self.request.pal, t)).ok()?;
                ((1.0 - t * t).min(0.45 + t * 7.0), 20)
            }
        };
        let alpha = (2.55 * self.request.opacity as f32 * opacity).round() as u8;
        if !self.is_hint() || alpha != self.last_alpha {
            self.upload(alpha).ok()?;
            if self.last_alpha == 0 {
                unsafe {
                    let _ = ShowWindow(self.window, SW_SHOWNOACTIVATE);
                }
                if self.is_hint() {
                    state.shown.store(self.request.serial, Ordering::SeqCst);
                }
            }
            self.last_alpha = alpha;
        }
        Some(delay)
    }
}

// Draw directly into a small, premultiplied BGRA DIB. The DC, selection and
// bitmap are always released together, also on failed paints and shutdown.
struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    size: SIZE,
    #[cfg(test)]
    bits: *const u8,
}

impl Dib {
    fn new(size: SIZE) -> Result<Self> {
        unsafe {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size.cx,
                    biHeight: -size.cy,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, bitmap.into());
            let dib = Self {
                dc,
                bitmap,
                old,
                size,
                #[cfg(test)]
                bits: bits.cast(),
            };
            if dc.is_invalid() || old.is_invalid() || bits.is_null() {
                return Err(Error::from(E_FAIL));
            }
            Ok(dib)
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_invalid() {
                SelectObject(self.dc, self.old);
            }
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

struct Renderer {
    factory: ID2D1Factory,
    write: IDWriteFactory,
}

struct Canvas {
    target: ID2D1DCRenderTarget,
    dib: Dib,
    scale: f32,
}

const PAD: f32 = 12.0;
const HEIGHT: f32 = 38.0;

impl Renderer {
    fn new() -> Result<Self> {
        unsafe { Ok(Self { factory: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?, write: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? }) }
    }

    fn canvas(&self, w: f32, h: f32, scale: f32) -> Result<Canvas> {
        let size = SIZE { cx: (w * scale).ceil() as i32, cy: (h * scale).ceil() as i32 };
        let dib = Dib::new(size)?;
        unsafe {
            let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };
            let target = self.factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: format, dpiX: 96.0 * scale, dpiY: 96.0 * scale, ..Default::default() })?;
            target.BindDC(dib.dc, &RECT { left: 0, top: 0, right: size.cx, bottom: size.cy })?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Ok(Canvas { target, dib, scale })
        }
    }

    fn label(&self, text: &str, size: f32, limit: f32) -> Result<Label> {
        unsafe {
            let format = self.write.CreateTextFormat(w!("Segoe UI Variable Text"), None, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            let dots = self.write.CreateEllipsisTrimmingSign(&format)?;
            format.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &dots)?;
            let layout = self.write.CreateTextLayout(&text.encode_utf16().collect::<Vec<_>>(), &format, limit, HEIGHT)?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            Ok(Label { layout, width: metrics.widthIncludingTrailingWhitespace.ceil().min(limit) })
        }
    }

    fn pill(&self, rest: &str, key: TypingAccept, limit: f32) -> Result<Pill> {
        let cap = match key {
            TypingAccept::Tab => self.label("Tab", 10.5, 28.0)?,
            TypingAccept::Right => self.label("→", 13.0, 28.0)?,
            TypingAccept::RightAlt => self.label("RAlt", 10.5, 28.0)?,
        };
        let suffix = self.label(rest, 13.5, (limit - cap.width - 52.0).max(16.0))?;
        Ok(Pill { suffix, cap })
    }

    fn hint(&self, rest: &str, key: TypingAccept, pal: Palette, scale: f32, limit: f32) -> Result<Canvas> {
        let pill = self.pill(rest, key, limit)?;
        let canvas = self.canvas(pill.width(), HEIGHT, scale)?;
        canvas.paint(|c| pill.draw(c, 0.0, 0.0, pal))?;
        Ok(canvas)
    }
}

struct Label {
    layout: IDWriteTextLayout,
    width: f32,
}

struct Pill {
    suffix: Label,
    cap: Label,
}

impl Pill {
    fn width(&self) -> f32 {
        self.suffix.width + self.cap.width + 52.0
    }

    fn draw(&self, c: &Canvas, x: f32, y: f32, p: Palette) -> Result<()> {
        let glass = rect(x + 5.0, y + 5.0, self.width() - 10.0, HEIGHT - 10.0);
        for i in 0..4 {
            let d = i as f32;
            c.fill(glass.inset(-d, -d).offset(0.0, 1.0), 12.0 + d, Color::BLACK.alpha(0.052 - d * 0.012))?;
        }
        let top = p.tint.0.mix(p.accent, 0.15).alpha(0.91);
        let bottom = p.tint.1.mix(p.solid, 0.16).alpha(0.94);
        unsafe {
            let stop = |(position, col)| D2D1_GRADIENT_STOP { position, color: color(col) };
            let plain = [(0., top), (1., bottom)].map(stop);
            let liquid = p.liquid_tint().map(|(at, col)| stop((at, col.alpha(0.92))));
            let stops = c.target.CreateGradientStopCollection(if p.liquid { &liquid } else { &plain }, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            let gradient = c.target.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2 { X: glass.x, Y: glass.y }, endPoint: Vector2 { X: glass.x + 7.0, Y: glass.bottom() } },
                None,
                &stops,
            )?;
            c.target.FillRoundedRectangle(&rounded(glass, 12.0), &gradient);
        }
        c.stroke(glass.inset(0.5, 0.5), 11.5, 1.0, p.rim.mix(p.accent, 0.22))?;
        c.label(&self.suffix, glass.x + 11.0, y, p.text)?;
        let cap = rect(glass.right() - self.cap.width - 18.0, glass.y + 5.0, self.cap.width + 12.0, 18.0);
        c.fill(cap, 7.0, p.track)?;
        c.stroke(cap.inset(0.5, 0.5), 6.5, 1.0, if p.liquid { p.rim.alpha(p.rim.a * 0.55) } else { p.line })?;
        c.label(&self.cap, cap.x + 6.0, y, p.dim)
    }
}

fn color(v: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: v.r, g: v.g, b: v.b, a: v.a }
}

fn rounded(a: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
    let r = radius.min(a.w / 2.0).min(a.h / 2.0);
    D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: a.x, top: a.y, right: a.right(), bottom: a.bottom() }, radiusX: r, radiusY: r }
}

impl Canvas {
    fn area(&self) -> Rect {
        rect(0.0, 0.0, self.dib.size.cx as f32 / self.scale, self.dib.size.cy as f32 / self.scale)
    }

    fn paint(&self, draw: impl FnOnce(&Self) -> Result<()>) -> Result<()> {
        unsafe {
            self.target.BeginDraw();
            self.target.Clear(None);
            let result = draw(self);
            self.target.EndDraw(None, None)?;
            result
        }
    }

    fn fill(&self, a: Rect, radius: f32, col: Color) -> Result<()> {
        unsafe { self.target.FillRoundedRectangle(&rounded(a, radius), &self.target.CreateSolidColorBrush(&color(col), None)?) };
        Ok(())
    }

    fn stroke(&self, a: Rect, radius: f32, width: f32, col: Color) -> Result<()> {
        unsafe { self.target.DrawRoundedRectangle(&rounded(a, radius), &self.target.CreateSolidColorBrush(&color(col), None)?, width, None) };
        Ok(())
    }

    fn label(&self, label: &Label, x: f32, y: f32, col: Color) -> Result<()> {
        unsafe { self.target.DrawTextLayout(Vector2 { X: x, Y: y }, &label.layout, &self.target.CreateSolidColorBrush(&color(col), None)?, D2D1_DRAW_TEXT_OPTIONS_NONE) };
        Ok(())
    }

    // Only the measured word bounds are needed. Never repaint the user's text.
    fn mark(&self, a: Rect, kind: TypingEffect, p: Palette, t: f32) -> Result<()> {
        let ease = 1.0 - (1.0 - t).powi(3);
        let accent = p.accent;
        let base = a.inset(-2.0, -0.5);
        match kind {
            TypingEffect::Off => (),
            TypingEffect::Glow => {
                for i in 0..9 {
                    let d = (i as f32 / 8.0) * (3.0 + ease * 5.0);
                    self.fill(base.inset(-d, -d), 5.0 + d, accent.alpha(0.042 - i as f32 * 0.0045))?;
                }
                self.stroke(base, 5.0, 1.0, accent.alpha(0.55))?;
            }
            TypingEffect::Stroke => {
                let w = base.w * (0.12 + 0.88 * (ease * 1.6).min(1.0));
                self.fill(rect(base.x, base.bottom() - 1.0, w, 2.2), 1.1, accent)?;
                self.fill(rect(base.x + w - 3.0, base.bottom() - 1.4, 3.0, 3.0), 1.5, accent.mix(p.text, 0.4))?;
            }
            TypingEffect::Watercolor => {
                let width = base.w * (0.35 + ease * 0.65);
                for i in 0..7 {
                    let x = base.x + width * 0.70 * i as f32 / 6.0;
                    let ratio = ((i * 13) % 7) as f32 / 7.0;
                    let ink = accent.mix(p.good, ratio * 0.58);
                    let spot = rect(x, base.y + ratio * 3.0, width * 0.30, base.h);
                    self.fill(spot, 9.0, ink.alpha(0.13))?;
                    self.fill(spot.inset(1.0, 1.0), 10.0, ink.alpha(0.06))?;
                }
            }
            TypingEffect::Echo => {
                for i in 0..3 {
                    let phase = (t * 1.4 - i as f32 * 0.2).clamp(0.0, 1.0);
                    if phase > 0.0 && phase < 1.0 {
                        let d = phase * 8.0;
                        self.stroke(base.inset(-d, -d), 5.0 + d, 1.25, accent.alpha(0.78 * (1.0 - phase)))?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_core::color::rgb;
    use smooth_platform::image::{save_png, Pixels};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    #[test]
    fn inline_wrap_and_flip_on_a_left_monitor() {
        let area = RECT { left: -1920, top: -80, right: 0, bottom: 960 };
        let size = SIZE { cx: 170, cy: 58 };
        let caret = [-450, 160, -448, 192];
        let inline = position(caret, false, size, area, 1.5);
        assert!(inline.x > caret[2]);
        assert_eq!(inline.y + size.cy / 2, 176);
        let below = position(caret, true, size, area, 1.5);
        assert!(below.y > caret[3]);
        let edge = position([-4, 921, -2, 950], false, size, area, 1.5);
        assert_eq!(edge.x + size.cx, 0);
        assert!(edge.y + size.cy < 921);
    }

    #[test]
    fn uploads_to_a_hidden_click_through_layer_and_releases_it() -> Result<()> {
        let renderer = Renderer::new()?;
        let pal = Palette::new(true, rgb(0xb498ff), 0.8);
        let canvas = renderer.hint("вет", TypingAccept::Tab, pal, 1.0, 280.0)?;
        let size = canvas.dib.size;
        let mut glass = pal;
        glass.liquid_glass();
        let other = renderer.hint("вет", TypingAccept::Tab, glass, 1.0, 280.0)?;
        assert_eq!(other.dib.size, size);
        assert!(pixels(&other).bgra != pixels(&canvas).bgra);
        let visual = Visual::Hint { rest: "вет".into(), key: TypingAccept::Tab, below: false, eco: false };
        let request = Request { owner: 0, bounds: [0; 4], pal, visual, serial: 1, opacity: 100 };
        let popup = Popup::hidden(canvas, POINT::default(), request)?;
        let window = popup.window;
        popup.upload(0)?;
        unsafe {
            assert!(!IsWindowVisible(window).as_bool());
            let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
            let must = (WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW).0;
            assert_eq!(style & must, must);
            let mut bounds = RECT::default();
            GetWindowRect(window, &mut bounds)?;
            assert_eq!((bounds.right - bounds.left, bounds.bottom - bounds.top), (size.cx, size.cy));
            drop(popup);
            assert!(!IsWindow(Some(window)).as_bool());
        }
        Ok(())
    }

    fn pixels(canvas: &Canvas) -> Pixels {
        let dib = &canvas.dib;
        let (w, h) = (dib.size.cx as u32, dib.size.cy as u32);
        unsafe {
            let _ = GdiFlush();
            let bgra = std::slice::from_raw_parts(dib.bits, (w * h * 4) as usize).to_vec();
            Pixels { w, h, bgra }
        }
    }

    #[test]
    fn preview() -> Result<()> {
        let renderer = Renderer::new()?;
        let dark = Palette::new(true, rgb(0xb498ff), 0.8);
        let light = Palette::new(false, rgb(0x4569ee), 0.8);
        let hint = renderer.hint("вет", TypingAccept::Tab, dark, 1.5, 280.0)?;
        let data = pixels(&hint);
        assert_eq!(data.bgra[3], 0);
        assert!(data.bgra.as_chunks::<4>().0.iter().any(|p| p[3] > 220));
        let kinds = [TypingEffect::Glow, TypingEffect::Stroke, TypingEffect::Watercolor, TypingEffect::Echo];
        let mark = renderer.canvas(106.0, 46.0, 1.5)?;
        for kind in kinds.into_iter().chain([TypingEffect::Off]) {
            mark.paint(|c| c.mark(c.area().inset(PAD, PAD), kind, dark, 0.37))?;
            assert_eq!(pixels(&mark).bgra.iter().any(|b| *b != 0), kind != TypingEffect::Off);
        }

        // Optional PNG uses the same dimensions, brushes and labels as live
        // overlays, composited over test strings. No desktop or editor data.
        let Some(path) = std::env::var_os("OPAL_TYPING_PREVIEW") else { return Ok(()) };
        let sheet = renderer.canvas(540.0, 320.0, 2.0)?;
        sheet.paint(|c| {
            for (p, y) in [(dark, 0.0), (light, 160.0)] {
                c.fill(rect(0.0, y, 540.0, 160.0), 0.0, p.solid)?;
                c.label(&renderer.label("Opal Typing", 15.0, 180.0)?, 24.0, y + 6.0, p.accent)?;
                for (i, (prefix, rest, key)) in [("При", "вет", TypingAccept::Tab), ("обнов", "ление", TypingAccept::Right), ("key", "board", TypingAccept::RightAlt)].into_iter().enumerate()
                {
                    let x = 24.0 + i as f32 * 170.0;
                    let prefix = renderer.label(prefix, 14.0, 60.0)?;
                    c.label(&prefix, x, y + 43.0, p.text)?;
                    c.fill(rect(x + prefix.width + 1.0, y + 53.0, 1.0, 18.0), 0.5, p.accent)?;
                    renderer.pill(rest, key, 142.0)?.draw(c, x + prefix.width + 3.0, y + 43.0, p)?;
                }
                for (i, (kind, title)) in kinds.into_iter().zip(["Свечение", "Штрих", "Акварель", "Эхо"]).enumerate() {
                    let word = renderer.label("привет", 14.0, 88.0)?;
                    let x = 24.0 + i as f32 * 130.0;
                    c.label(&word, x, y + 86.0, p.text)?;
                    c.mark(rect(x, y + 95.0, word.width, 20.0), kind, p, 0.37)?;
                    c.label(&renderer.label(title, 11.5, 115.0)?, x, y + 115.0, p.dim)?;
                }
            }
            Ok(())
        })?;
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        let result = save_png(std::path::Path::new(&path), &pixels(&sheet));
        unsafe { CoUninitialize() };
        result
    }
}
