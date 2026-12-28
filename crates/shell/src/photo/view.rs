use super::{Action, Editor, Tool, COLOURS, SIZES, TOOLS};
use crate::ui::g;
use smooth_compose::{Align, Bitmap, Painter, TextStyle};
use smooth_core::{
    color::{rgb, Color},
    i18n::tr,
    rect, Rect,
};

pub(super) struct Layout {
    pub canvas: Rect,
    pub buttons: Vec<(Action, Rect)>,
}
impl Layout {
    pub fn new(w: f32, h: f32, tool: Tool) -> Self {
        let rail = if h >= 568. && w >= 770. { 118. } else { 64. };
        let canvas = rect(rail, 64., (w - rail).max(1.), (h - 64. - 94.).max(1.));
        let mut buttons = vec![(Action::Open, rect(16., 13., if w >= 780. { 112. } else { 40. }, 38.))];
        let mut x = buttons[0].1.right() + 13.;
        for a in [Action::Undo, Action::Redo, Action::Rotate] {
            buttons.push((a, rect(x, 13., 38., 38.)));
            x += 40.;
        }
        let save_width = if w >= 740. { 152. } else { 46. };
        let copy_width = if w >= 860. { 132. } else { 42. };
        let end = w - 16. - save_width;
        buttons.push((Action::Copy, rect(end - 8. - copy_width, 13., copy_width, 38.)));
        buttons.push((Action::Save, rect(end, 13., save_width, 38.)));
        let step = ((h - 80.) / 8.).clamp(30., 72.);
        for (i, t) in TOOLS.iter().enumerate() {
            buttons.push((Action::Tool(*t), rect(8., 71. + i as f32 * step, rail - 16., step - 4.)));
        }
        let mut x = rail + 14.;
        let gap = ((w - rail - 360.) / 9.).clamp(22., 33.);
        let y = h - 30.;
        if !matches!(tool, Tool::Crop | Tool::Mosaic) {
            for j in 0..COLOURS.len() {
                buttons.push((Action::Ink(j), rect(x, y - 17., gap, 34.)));
                x += gap;
            }
            x += 12.;
        }
        if tool != Tool::Crop {
            let step = ((w - x - 185.) / 4.).clamp(22., 38.);
            for i in 0..4 {
                buttons.push((Action::Width(i), rect(x, y - 17., step, 34.)));
                x += step;
            }
        }
        buttons.extend([(Action::ZoomOut, rect(w - 180., y - 17., 36., 34.)), (Action::Fit, rect(w - 142., y - 17., 86., 34.)), (Action::ZoomIn, rect(w - 54., y - 17., 36., 34.))]);
        Self { canvas, buttons }
    }
    pub fn at(&self, x: f32, y: f32) -> Option<Action> {
        self.buttons.iter().find(|(_, r)| r.contains(x, y)).map(|b| b.0)
    }
}

fn text(p: &Painter, s: &str, r: Rect, size: f32, col: Color, align: Align, weight: u16) {
    p.text(s, r, TextStyle { size, weight, align, color: col, wrap: false });
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Open => tr("Open"),
            Self::Copy => tr("Copy"),
            Self::Save => tr("Save a copy"),
            Self::Undo => tr("Undo"),
            Self::Redo => tr("Redo"),
            Self::Rotate => tr("Rotate right"),
            Self::ZoomOut => tr("Zoom out"),
            Self::ZoomIn => tr("Zoom in"),
            Self::Fit => tr("Fit image"),
            Self::Ink(_) => tr("Colours"),
            Self::Width(_) => tr("Size"),
            Self::Tool(t) => match t {
                Tool::Pen => tr("Pen"),
                Tool::Marker => tr("Highlighter"),
                Tool::Arrow => tr("Arrow"),
                Tool::Rect => tr("Rectangle"),
                Tool::Ellipse => tr("Ellipse"),
                Tool::Text => tr("Text"),
                Tool::Mosaic => tr("Pixelate"),
                Tool::Crop => tr("Crop"),
            },
        }
    }
    fn hint(self) -> String {
        let hotkey = match self {
            Self::Open => "Ctrl + O",
            Self::Copy => "Ctrl + C",
            Self::Save => "Ctrl + S",
            Self::Undo => "Ctrl + Z",
            Self::Redo => "Ctrl + Y",
            Self::Rotate => "Ctrl + R",
            Self::ZoomOut => "−",
            Self::ZoomIn => "+",
            Self::Fit => "Ctrl + 0",
            Self::Tool(t) => return format!("{}   ·   {}", self.label(), TOOLS.iter().position(|&v| v == t).unwrap_or_default() + 1),
            Self::Ink(i) => return format!("#{:06X}", COLOURS[i]),
            Self::Width(_) => return self.label().into(),
        };
        format!("{}   ·   {hotkey}", self.label())
    }
}
fn tool_icon(p: &Painter, t: Tool, r: Rect, c: Color) {
    let (x, y) = r.center_point();
    let line = |v: &[(f32, f32)]| p.polyline(&v.iter().map(|(a, b)| (x + a, y + b)).collect::<Vec<_>>(), 1.8, c);
    match t {
        Tool::Pen => p.icon(g::EDIT, r, 19., c),
        Tool::Marker => {
            line(&[(-8., 5.), (-6., 0.), (3., -9.), (9., -3.), (0., 6.), (-5., 7.), (-8., 5.)]);
            line(&[(-5., 0.), (0., 5.)]);
            line(&[(-9., 9.), (3., 9.)]);
        }
        Tool::Arrow => {
            line(&[(-8., 8.), (8., -8.)]);
            line(&[(-2., -8.), (8., -8.), (8., 2.)]);
        }
        Tool::Rect => p.stroke(r.center(19., 15.), 2., 1.8, c),
        Tool::Ellipse => p.outline_ellipse(r.center(20., 16.), 1.8, c),
        Tool::Text => {
            line(&[(-8., -4.), (-8., -8.), (8., -8.), (8., -4.)]);
            line(&[(0., -8.), (0., 8.)]);
            line(&[(-4., 8.), (4., 8.)]);
        }
        Tool::Crop => {
            line(&[(-10., -6.), (6., -6.), (6., 10.)]);
            line(&[(-6., -10.), (-6., 6.), (10., 6.)]);
        }
        Tool::Mosaic => {
            for i in -1..=1 {
                for j in -1..=1 {
                    p.fill(rect(x - 2.5 + i as f32 * 6.5, y - 2.5 + j as f32 * 6.5, 5., 5.), 0.9, c.alpha(if (i + j) % 2 == 0 { 1. } else { 0.5 }));
                }
            }
        }
    }
}
impl Editor {
    fn paint_image(&mut self, p: &mut Painter, canvas: Rect) {
        let r = self.frame(canvas);
        let src = self.doc.pixels();
        // Large photographs may exceed the D2D texture limit. Only the preview
        // is resampled, edits and exported files always use the original.
        let thumb = self.bitmap.get_or_insert_with(|| {
            let k = (6144. / src.w.max(src.h) as f32).min(1.);
            if k < 1. {
                let small = src.shrink((src.w as f32 * k).max(1.) as u32, (src.h as f32 * k).max(1.) as u32);
                Bitmap::new(small.w, small.h, small.bgra)
            } else {
                Bitmap::new(src.w, src.h, src.bgra.clone())
            }
        });
        p.clip(canvas);
        for i in 1..=7 {
            p.fill(r.inset(-(i as f32), -(i as f32)).offset(0., 2.), i as f32, Color::BLACK.alpha(0.028));
        }
        p.clip(r);
        p.fill(r, 0., rgb(0xededf0));
        if self.transparent {
            let pitch = 12.;
            let mut y = canvas.y;
            let mut odd = false;
            while y < canvas.bottom() {
                let mut x = canvas.x + if odd { pitch } else { 0. };
                while x < canvas.right() {
                    p.fill(rect(x, y, pitch, pitch), 0., rgb(0xd5d5db));
                    x += pitch * 2.;
                }
                odd = !odd;
                y += pitch;
            }
        }
        p.image(thumb, r, 0., 1.);
        self.draw_drag(p, r);
        p.unclip();
        p.unclip();
    }
    pub(super) fn paint(&mut self, p: &mut Painter, scale: f32) {
        let a = p.area();
        let (w, h) = (a.w, a.h);
        let layout = Layout::new(w, h, self.tool);
        let panel = if self.dark { rgb(0x202028) } else { rgb(0xfafaff) };
        let fg = if self.dark { rgb(0xf2f2f8) } else { rgb(0x1e1e29) };
        let accent = if self.dark { rgb(0xb3a2ff) } else { rgb(0x654ac9) };
        let secondary = fg.mix(panel, 0.35);
        let line = fg.alpha(0.09);
        let canvas = layout.canvas;
        p.fill(a, 0., panel);
        p.fill(canvas, 0., if self.dark { rgb(0x121217) } else { rgb(0xe5e6ee) });
        self.paint_image(p, canvas);
        p.fill(rect(0., 63., w, 1.), 0., line);
        p.fill(rect(canvas.x - 1., 64., 1., h - 64.), 0., line);
        let l = layout.buttons[3].1.right() + 12.;
        let right = layout.buttons[4].1.x - 12.;
        let title = rect(l, 0., (right - l).max(0.), 64.);
        let pix = self.doc.pixels();
        let dirty = if self.doc.dirty() { "  •" } else { "" };
        text(p, &format!("{}{dirty}", self.name()), rect(l, 8., title.w, 26.), 14., fg, Align::Center, 600);
        text(p, &format!("{} × {} px", pix.w, pix.h), rect(l, 31., title.w, 22.), 12., secondary, Align::Center, 400);

        let percent = self.frame(canvas).w * scale / pix.w as f32 * 100.;
        for &(button, r) in &layout.buttons {
            let active = matches!(button,Action::Tool(t) if self.tool==t) || matches!(button,Action::Width(i) if self.width==i);
            let hot = self.hover == Some(button) && self.enabled(button);
            let (mut c, bg) = if button == Action::Save {
                (if self.dark { rgb(0x201833) } else { Color::WHITE }, accent.mix(fg, if hot { 0.14 } else { 0. }))
            } else if active {
                (accent, accent.alpha(if hot { 0.24 } else { 0.15 }))
            } else {
                (
                    fg,
                    fg.alpha(if hot {
                        0.12
                    } else if matches!(button, Action::Copy | Action::Open | Action::Fit) {
                        0.065
                    } else {
                        0.
                    }),
                )
            };
            if !self.enabled(button) {
                c = c.alpha(0.28);
            }
            if bg.a > 0. {
                p.fill(r, 10., bg);
            }
            if self.keyboard == Some(button) {
                p.stroke(r, 10., 1.6, accent);
            }
            match button {
                Action::Tool(t) => {
                    if r.w >= 90. && r.h >= 52. {
                        tool_icon(p, t, r.offset(0., -10.), c);
                        text(p, button.label(), rect(r.x, r.cy() + 3., r.w, 23.), 12., c, Align::Center, 550);
                    } else {
                        tool_icon(p, t, r, c);
                    }
                }
                Action::Ink(i) => {
                    let radius = (r.w * 0.5 - 5.).clamp(6., 10.);
                    p.circle(r.cx(), r.cy(), radius, rgb(COLOURS[i]));
                    p.outline_ellipse(r.center(2. * radius, 2. * radius), 1., fg.alpha(0.19));
                    if self.ink == i {
                        p.outline_ellipse(r.center(2. * radius + 6., 2. * radius + 6.), 2., accent);
                    }
                }
                Action::Width(i) => {
                    if self.tool == Tool::Text {
                        text(p, &[18, 28, 44, 68][i].to_string(), r, 12., c, Align::Center, 600);
                    } else {
                        p.circle(r.cx(), r.cy(), SIZES[i] as f32 * 0.45 + 1., c);
                    }
                }
                Action::Fit => text(p, &format!("{percent:.0}%"), r, 13., c, Align::Center, 550),
                _ => {
                    let glyph = match button {
                        Action::Open => g::FOLDER,
                        Action::Copy => g::COPY,
                        Action::Save => '\u{e74e}',
                        Action::Undo => '\u{e7a7}',
                        Action::Redo => '\u{e7a6}',
                        Action::Rotate => '\u{e7ad}',
                        Action::ZoomIn => g::ADD,
                        _ => '\u{e738}',
                    };
                    if r.w > 55. {
                        let size = 13.;
                        let tw = p.measure(button.label(), size, 600).min(r.w - 35.);
                        let x = r.cx() - (tw + 24.) * 0.5;
                        p.icon(glyph, rect(x, r.y, 17., r.h), 16., c);
                        text(p, button.label(), rect(x + 24., r.y, tw + 4., r.h), size, c, Align::Left, 600);
                    } else {
                        p.icon(glyph, r, 17., c);
                    }
                }
            }
        }
        let hint = if let Some(note) = self.notice {
            note.into()
        } else if let Some(b) = self.keyboard.or(self.hover) {
            b.hint()
        } else {
            match self.tool {
                Tool::Text => tr("Click the image to type. Enter applies the text.").into(),
                Tool::Crop => tr("Drag to crop. Esc cancels the selection.").into(),
                Tool::Mosaic => tr("Drag over the area to pixelate.").into(),
                _ => tr("Scroll to zoom. Hold Space and drag to pan.").into(),
            }
        };
        let status = rect(canvas.x + 18., canvas.bottom() + 4., canvas.w - 36., 28.);
        text(p, &hint, status, 12.5, if self.notice.is_some() { accent } else { secondary }, Align::Left, 450);
        if self.tool == Tool::Crop {
            text(p, tr("Crop"), rect(status.x, h - 48., 150., 36.), 14., fg, Align::Left, 600);
        }
    }
}
