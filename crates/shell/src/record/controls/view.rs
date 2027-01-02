//! Software Direct2D keeps the controls available when GPU encoding is unavailable.
//! All hit targets and text positions share the same logical coordinates.
use super::*;
use smooth_core::color::rgb;
use windows::Win32::Graphics::{
    Direct2D::{Common::*, *},
    DirectWrite::*,
};

const BG: u32 = 0x1c1c1c;
const CARD: u32 = 0x292929;
const TEXT: u32 = 0xf5f5f5;
const DIM: u32 = 0xbdbdbd;
const RED: u32 = 0xff7279;

fn color(hex: u32) -> D2D1_COLOR_F {
    let c = rgb(hex);
    D2D1_COLOR_F { r: c.r, g: c.g, b: c.b, a: 1. }
}
fn area(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}
fn rounded(r: Rect, k: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: area(r), radiusX: k, radiusY: k }
}

pub(super) struct Canvas {
    target: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    sheen: Option<ID2D1LinearGradientBrush>,
    title: IDWriteTextFormat,
    label: IDWriteTextFormat,
    detail: IDWriteTextFormat,
    button: IDWriteTextFormat,
    pub(super) scale: f32,
}
impl Canvas {
    pub(super) fn new(h: HWND) -> Result<Self> {
        let look = smooth_core::config::Config::for_shell(&smooth_platform::util::data_dir()).look;
        Self::themed(h, look.liquid_glass)
    }
    pub(super) fn themed(h: HWND, liquid: bool) -> Result<Self> {
        unsafe {
            let f: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let target = f.CreateHwndRenderTarget(
                &D2D1_RENDER_TARGET_PROPERTIES { r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE, ..Default::default() },
                &D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd: h, pixelSize: D2D_SIZE_U { width: 1, height: 1 }, presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY },
            )?;
            let format = |size, weight, align| -> Result<IDWriteTextFormat> {
                let f = write.CreateTextFormat(w!("Segoe UI Variable Text"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetTextAlignment(align)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &write.CreateEllipsisTrimmingSign(&f)?)?;
                Ok(f)
            };
            let sheen = if liquid { Self::reflection(&target).ok() } else { None };
            #[cfg(test)]
            assert_eq!(sheen.is_some(), liquid);
            Ok(Self {
                brush: target.CreateSolidColorBrush(&color(TEXT), None)?,
                sheen,
                target,
                title: format(19., DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                label: format(13.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                detail: format(12., DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                button: format(13., DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                scale: 1.,
            })
        }
    }
    pub(super) fn paint(&mut self, h: HWND, p: &Panel) -> Result<()> {
        let mut r = RECT::default();
        unsafe {
            GetClientRect(h, &mut r)?;
            if r.right <= 0 || r.bottom <= 0 {
                return Ok(());
            }
            let (w, hgt) = p.page.size();
            self.scale = (r.right as f32 / w).min(r.bottom as f32 / hgt);
            let size = self.target.GetPixelSize();
            if size.width != r.right as u32 || size.height != r.bottom as u32 {
                self.target.Resize(&D2D_SIZE_U { width: r.right as u32, height: r.bottom as u32 })?;
            }
            self.target.SetDpi(96. * self.scale, 96. * self.scale);
            self.target.BeginDraw();
            self.target.Clear(Some(&color(BG)));
            self.draw(p);
            self.target.EndDraw(None, None)
        }
    }
    // Recording uses a software HWND target, including while the GPU is busy.
    // Allocate one brush per window and only move its endpoints when drawing.
    fn reflection(target: &ID2D1HwndRenderTarget) -> Result<ID2D1LinearGradientBrush> {
        let stops = [(0., 0.72), (0.32, 0.11), (0.65, 0.), (1., 0.42)].map(|(position, a)| D2D1_GRADIENT_STOP { position, color: D2D1_COLOR_F { a, ..color(0xffffff) } });
        unsafe {
            let ramp = target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            target.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default(), None, &ramp)
        }
    }
    fn fill(&self, r: Rect, k: f32, c: u32) {
        unsafe {
            self.brush.SetColor(&color(c));
            self.target.FillRoundedRectangle(&rounded(r, k), &self.brush);
            if let Some(brush) = self.sheen.as_ref().filter(|_| k >= 3. && r.w.min(r.h) >= 8.) {
                use windows_numerics::Vector2;
                brush.SetStartPoint(Vector2 { X: r.cx(), Y: r.y });
                brush.SetEndPoint(Vector2 { X: r.cx(), Y: r.bottom() });
                brush.SetOpacity(0.23);
                self.target.FillRoundedRectangle(&rounded(r, k), brush);
                brush.SetOpacity(0.72);
                self.target.DrawRoundedRectangle(&rounded(r.inset(0.5, 0.5), k - 0.5), brush, 1., None);
            }
        }
    }
    fn text(&self, txt: &str, r: Rect, style: &IDWriteTextFormat, c: u32) {
        unsafe {
            self.brush.SetColor(&color(c));
            self.target.DrawText(&txt.encode_utf16().collect::<Vec<_>>(), style, &area(r), &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }
    fn header(&self, p: &Page) {
        for (i, c) in [0xa1a1a1, 0xd4d4d4, 0xd4d4d4, 0xa1a1a1].into_iter().enumerate() {
            self.fill(rect(22. + (i % 2) as f32 * 11., 21. + (i / 2) as f32 * 11., 9.5, 9.5), 3.8, c);
        }
        self.text(p.title(), rect(54., 12., 310., 38.), &self.title, TEXT);
    }
    fn setup(&self, o: Options, w: u32, h: u32) {
        self.text(&format!("{w} × {h}"), rect(357., 12., 165., 38.), &self.button, DIM);
        for (i, label) in [tr("Audio"), tr("Frame rate, FPS"), tr("Quality"), tr("Bitrate")].into_iter().enumerate() {
            let r = row(i as u32);
            self.fill(r, 12., CARD);
            self.text(label, rect(r.x + 16., r.y, 112., r.h), &self.label, TEXT);
            if i < 3 {
                self.fill(well(i as u32), 12., BG);
            }
        }
        let n = o.bitrate(w, h) as f32 / 1_000_000.;
        let unit = tr("Mbps");
        if o.quality == 3 {
            let track = RATE.inset(8., 15.);
            self.fill(track, 2., 0x555555);
            let fill = Rect { w: track.w * (o.mbps as f32 - 1.) / 99., ..track };
            self.fill(fill, 2., TEXT);
            self.fill(rect(fill.right() - 7., track.cy() - 7., 14., 14.), 7., TEXT);
        } else {
            self.text(tr("Based on frame size and FPS"), RATE, &self.detail, DIM);
        }
        self.text(&format!("{n:.1} {unit}"), rect(437., RATE.y, 113., RATE.h), &self.button, TEXT);
        self.text("H.264  ·  MP4", rect(24., 426., 218., 38.), &self.detail, DIM);
    }
    fn draw(&self, p: &Panel) {
        if !p.page.live() {
            self.header(&p.page)
        }
        match &p.page {
            Page::Setup(w, h) => self.setup(p.opts, *w, *h),
            Page::Saved(name) => {
                self.fill(rect(20., 55., 408., 38.), 11., CARD);
                self.text(name, rect(34., 55., 380., 38.), &self.label, TEXT);
            }
            Page::Live { seconds, paused, gpu, fps } => {
                let c = if *paused { 0xffc35e } else { RED };
                self.fill(rect(16., 17., 10., 10.), 5., c);
                self.text(&timer(*seconds), rect(35., 7., 138., 28.), &self.title, TEXT);
                let engine = if *gpu { "GPU" } else { "CPU" };
                self.text(p.page.title(), rect(15., 34., 80., 22.), &self.detail, c);
                self.text(&format!("{engine} · {fps} FPS"), rect(94., 34., 83., 22.), &self.detail, DIM);
            }
        }
        for &(b, r) in &p.buttons {
            let active = p.pressed == Some(b);
            let over = p.hover == Some(b);
            let o = p.opts;
            let mut text = TEXT;
            match b {
                Rate => {}
                Hardware | Cursor | Clicks => {
                    let (label, checked) = match b {
                        Cursor => (tr("Show cursor"), o.cursor),
                        Clicks => (tr("Highlight mouse clicks"), o.clicks),
                        _ => (tr("Hardware encoding"), o.hardware),
                    };
                    self.fill(r, 12., if over { 0x353535 } else { CARD });
                    self.text(label, rect(r.x + 16., r.y, 290., r.h), &self.label, TEXT);
                    if b == Hardware {
                        let mode = if checked { tr("Auto · GPU / CPU") } else { tr("Off · CPU") };
                        self.text(mode, rect(347., r.y, 140., r.h), &self.button, DIM);
                    }
                    let track = rect(r.right() - 58., r.cy() - 12., 42., 24.);
                    self.fill(track, 12., if checked { 0xbfbfbf } else { 0x484848 });
                    self.fill(rect(track.x + if checked { 22. } else { 4. }, r.cy() - 8., 16., 16.), 8., if checked { 0x141414 } else { 0xd8d8d8 });
                }
                _ => {
                    let selected = match b {
                        Audio(i) => o.audio == i,
                        Fps(f) => o.fps == f,
                        Quality(i) => o.quality == i,
                        _ => false,
                    };
                    let primary = matches!(b, Start | Done);
                    let bg = if primary {
                        text = BG;
                        if active {
                            0xbfbfbf
                        } else if over {
                            0xffffff
                        } else {
                            0xe4e4e4
                        }
                    } else if b == End {
                        text = 0xffcacc;
                        if over {
                            0x87343b
                        } else {
                            0x69282f
                        }
                    } else if active {
                        0x505050
                    } else if selected {
                        0x474747
                    } else if over {
                        0x3a3a3a
                    } else if matches!(b, Audio(_) | Fps(_) | Quality(_) | Close) {
                        text = DIM;
                        BG
                    } else {
                        0x333333
                    };
                    self.fill(r, 9., bg);
                    if b == Start {
                        self.fill(rect(r.x + 17., r.cy() - 5., 10., 10.), 5., 0xbf242e);
                    }
                    if b == End {
                        self.fill(rect(r.x + 12., r.cy() - 4., 8., 8.), 2., RED);
                    }
                    let label = b.label(matches!(p.page, Page::Live { paused: true, .. }));
                    self.text(label, if matches!(b, Start | End) { r.inset(9., 0.).offset(6., 0.) } else { r }, &self.button, text);
                }
            }
            if p.focus == Some(b) {
                unsafe {
                    self.brush.SetColor(&color(TEXT));
                    self.target.DrawRoundedRectangle(&rounded(r.inset(-1., -1.), 10.), &self.brush, 1.5, None);
                }
            }
        }
    }
}
impl Button {
    fn label(self, paused: bool) -> &'static str {
        match self {
            Audio(1) => tr("No audio"),
            Audio(2) => tr("System audio"),
            Audio(_) => tr("System + mic"),
            Fps(20) => "20",
            Fps(30) => "30",
            Fps(60) => "60",
            Fps(_) => "120",
            Quality(0) => tr("Economy"),
            Quality(1) => tr("Standard"),
            Quality(2) => tr("High"),
            Quality(_) => tr("Manual"),
            Start => tr("Start recording"),
            Cancel => tr("Cancel"),
            Pause if paused => tr("Resume"),
            Pause => tr("Pause"),
            End => tr("Stop"),
            Open => tr("Show in folder"),
            Trim => tr("Trim"),
            Done => tr("Done"),
            Close => "✕",
            _ => "",
        }
    }
}
