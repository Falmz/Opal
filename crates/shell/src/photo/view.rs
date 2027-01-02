use super::{replacement::Style, Action, Editor, Tool, COLOURS, SIZES, TOOLS};
use crate::ui::g;
use smooth_compose::{Align, Bitmap, Painter, TextStyle};
use smooth_core::{
    color::{rgb, Color},
    i18n::tr,
    rect, Rect,
};

use crate::views::{
    settings::{NAV, ROW_PAD, ROW_RADIUS},
    welcome::brand,
};

const TOP: f32 = 66.;
const HEAD_Y: f32 = 37.;
const HEADER_ACTIONS: [(Action, f32); 4] = [(Action::Undo, 165.), (Action::Redo, 129.), (Action::Rotate, 93.), (Action::Close, 43.)];

fn header(w: f32) -> [(Action, Rect); 4] {
    HEADER_ACTIONS.map(|(a, offset)| (a, rect(w - offset - 16., HEAD_Y - 16., 32., 32.)))
}

pub(super) struct Layout {
    pub canvas: Rect,
    pub buttons: Vec<(Action, Rect)>,
    rail: f32,
    divider: f32,
    zoom: Rect,
    card: Rect,
    ink: Option<(Rect, Rect)>,
    width: Option<(Rect, Rect)>,
}

impl Layout {
    pub fn new(w: f32, h: f32, tool: Tool) -> Self {
        let rail = (w * 0.25).clamp(178., NAV);
        let step = ((h - TOP - 28.) / (TOOLS.len() + 3) as f32).min(40.);
        let row = |y| rect(12., y + 1.5, rail - 24., step - 3.);
        let mut buttons = Vec::with_capacity(32);
        // Put related tools together without changing the nine number shortcuts.
        for (i, t) in TOOLS[..2].iter().chain(&TOOLS[9..]).chain(&TOOLS[2..9]).enumerate() {
            buttons.push((Action::Tool(*t), row(TOP + i as f32 * step)));
        }
        let commands = h - 14. - step * 3.;
        for (i, a) in [Action::Open, Action::Copy, Action::Save].into_iter().enumerate() {
            buttons.push((a, row(commands + i as f32 * step)));
        }
        let divider = commands - 7.;
        buttons.extend(header(w));

        let x = rail + 26.;
        let right = w - 26.;
        let span = right - x;
        let zoom = rect(right - 136., TOP, 136., 32.);
        let mut q = zoom.inset(3., 2.);
        buttons.push((Action::ZoomOut, q.cut_left(32.)));
        let plus = q.cut_right(32.);
        buttons.push((Action::Fit, q));
        buttons.push((Action::ZoomIn, plus));

        let row_y = h - 62.;
        let status_bottom = if matches!(tool, Tool::Crop | Tool::Move) { h - 6. } else { row_y };
        let card = rect(x, 106., span, (status_bottom - 36. - 106.).max(12.));
        let canvas = card.inset(5., 5.);
        if tool == Tool::SelectText {
            let step = 137.0_f32.min((span - 16.) / 3.);
            buttons.push((Action::EditText, rect(right - step * 3. - 16., row_y, step, 44.)));
            buttons.push((Action::SelectAll, rect(right - step * 2. - 8., row_y, step, 44.)));
            buttons.push((Action::CopyText, rect(right - step, row_y, step, 44.)));
            return Self { canvas, buttons, rail, divider, zoom, card, ink: None, width: None };
        }
        if tool == Tool::Pen {
            for i in 0..3 {
                buttons.push((Action::Smooth(i), rect(right - 225. + i as f32 * 75., card.bottom() + 5., 75., 26.)));
            }
        }
        let single = matches!(tool, Tool::Mosaic | Tool::Eraser);
        let compact = span < 550. && !single;
        let split = if single { 0. } else { (span * 0.57).round() };
        let mut choices = |r: Rect, n: usize, max_step: f32, label_width: f32, make: fn(usize) -> Action| {
            let pad = if compact { 8. } else { ROW_PAD };
            let reserve = if compact { 0. } else { label_width };
            let step = ((r.w - reserve - pad * 2. - 6.) / n as f32).min(max_step);
            let well_w = n as f32 * step + 6.;
            let well = rect(if compact { r.cx() - well_w * 0.5 } else { r.right() - pad - well_w }, r.y + 5., well_w, 34.);
            for i in 0..n {
                buttons.push((make(i), rect(well.x + 3. + i as f32 * step, well.y + 3., step, 28.)));
            }
            (r, well)
        };
        let ink = (!matches!(tool, Tool::Crop | Tool::Mosaic | Tool::Eraser | Tool::Move)).then(|| choices(rect(x, row_y, split - 4., 44.), COLOURS.len(), 30., 54., Action::Ink));
        let start = if split > 0. { split + 4. } else { 0. };
        let width = (!matches!(tool, Tool::Crop | Tool::Move)).then(|| choices(rect(x + start, row_y, span - start, 44.), SIZES.len(), 42., 66., Action::Width));
        Self { canvas, buttons, rail, divider, zoom, card, ink, width }
    }
    pub(super) fn editing(mut self, active: bool) -> Self {
        if active {
            self.buttons.retain(|(a, _)| !matches!(*a, Action::Tool(_) | Action::Copy | Action::Open | Action::EditText));
            let w = self.rail - 24.;
            for (y, left, right) in [(90., Style::Prev, Style::Next), (158., Style::Smaller, Style::Larger)] {
                self.buttons.push((Action::Style(left), rect(12., y, 28., 36.)));
                self.buttons.push((Action::Style(right), rect(self.rail - 40., y, 28., 36.)));
            }
            let half = (w - 6.) * 0.5;
            self.buttons.push((Action::Style(Style::Bold), rect(12., 204., half, 36.)));
            self.buttons.push((Action::Style(Style::Italic), rect(18. + half, 204., half, 36.)));
            self.buttons.push((Action::Style(Style::Reset), rect(12., 301., w, 36.)));
            for (action, r) in &mut self.buttons {
                let step = 114.0_f32.min((self.card.w - 170.) / 2.);
                match action {
                    Action::CopyText => {
                        *action = Action::ApplyText;
                        r.w = step;
                        r.x = self.card.right() - step;
                    }
                    Action::SelectAll => {
                        *action = Action::CancelText;
                        r.w = step;
                        r.x = self.card.right() - step * 2. - 8.;
                    }
                    _ => {}
                }
            }
        }
        self
    }
    pub fn at(&self, x: f32, y: f32) -> Option<Action> {
        self.buttons.iter().find(|(_, r)| r.contains(x, y)).map(|b| b.0)
    }
    pub fn draggable(w: f32, _h: f32, x: f32, y: f32) -> bool {
        y < TOP && !header(w).iter().any(|(_, r)| r.contains(x, y))
    }
}
fn text(p: &Painter, s: &str, r: Rect, size: f32, col: Color, align: Align, weight: u16) {
    p.text(s, r, TextStyle { size, weight, align, color: col, wrap: false });
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Close => tr("Close"),
            Self::Open => tr("Open"),
            Self::Copy => tr("Copy"),
            Self::CopyText => tr("Copy text"),
            Self::Style(style) => match style {
                Style::Prev => "‹",
                Style::Next => "›",
                Style::Smaller => "−",
                Style::Larger => "+",
                Style::Bold => tr("Bold"),
                Style::Italic => tr("Italic"),
                Style::Reset => tr("Match original"),
            },
            Self::EditText => tr("Edit text"),
            Self::ApplyText => tr("Apply"),
            Self::CancelText => tr("Cancel"),
            Self::SelectAll => tr("Select all"),
            Self::Save => tr("Save a copy"),
            Self::Undo => tr("Undo"),
            Self::Redo => tr("Redo"),
            Self::Rotate => tr("Rotate right"),
            Self::ZoomOut => tr("Zoom out"),
            Self::ZoomIn => tr("Zoom in"),
            Self::Fit => tr("Fit image"),
            Self::Ink(_) => tr("Colours"),
            Self::Width(_) => tr("Size"),
            Self::Smooth(i) => [tr("Off"), tr("Gentle"), tr("Strong")][i],
            Self::Tool(t) => match t {
                Tool::Eraser => tr("Eraser"),
                Tool::Move => tr("Move"),
                Tool::Pen => tr("Pen"),
                Tool::Marker => tr("Highlighter"),
                Tool::Arrow => tr("Arrow"),
                Tool::Rect => tr("Rectangle"),
                Tool::Ellipse => tr("Ellipse"),
                Tool::Text => tr("Text"),
                Tool::SelectText => tr("Select text"),
                Tool::Mosaic => tr("Pixelate"),
                Tool::Crop => tr("Crop"),
            },
        }
    }
    fn hint(self) -> String {
        let hotkey = match self {
            Self::Close => "Esc",
            Self::Open => "Ctrl + O",
            Self::Copy | Self::CopyText => "Ctrl + C",
            Self::SelectAll => "Ctrl + A",
            Self::Style(_) => return self.label().to_owned(),
            Self::EditText => "F2",
            Self::ApplyText => "Enter",
            Self::CancelText => "Esc",
            Self::Save => return format!("{}   Ctrl + S    ·    {}   Ctrl + Shift + S", tr("Save"), tr("Save as")),
            Self::Undo => "Ctrl + Z",
            Self::Redo => "Ctrl + Y",
            Self::Rotate => "Ctrl + R",
            Self::ZoomOut => "−",
            Self::ZoomIn => "+",
            Self::Fit => "Ctrl + 0",
            Self::Tool(Tool::Eraser) => "E",
            Self::Tool(Tool::Move) => "V",
            Self::Smooth(_) => return tr("Smoothing").into(),
            Self::Tool(t) => return format!("{}   ·   {}", self.label(), TOOLS.iter().position(|&v| v == t).unwrap_or_default() + 1),
            Self::Ink(i) => return format!("#{:06X}", COLOURS[i]),
            Self::Width(_) => return self.label().into(),
        };
        format!("{}   ·   {hotkey}", self.label())
    }
}
fn tool_icon(p: &Painter, t: Tool, r: Rect, c: Color) {
    let (x, y) = r.center_point();
    let line = |v: &[(f32, f32)]| p.polyline(&v.iter().map(|(a, b)| (x + a * 0.78, y + b * 0.78)).collect::<Vec<_>>(), 1.35, c);
    match t {
        Tool::Pen => p.icon(g::EDIT, r, 15., c),
        Tool::Eraser => {
            line(&[(-9., 3.), (3., -9.), (10., -2.), (-1., 9.), (-4., 9.), (-9., 3.)]);
            line(&[(-4., -2.), (3., 5.)]);
            line(&[(-3., 9.), (10., 9.)]);
        }
        Tool::Move => {
            line(&[(-10., 0.), (10., 0.)]);
            line(&[(0., -10.), (0., 10.)]);
            for s in [-1., 1.] {
                line(&[(6. * s, -4.), (10. * s, 0.), (6. * s, 4.)]);
                line(&[(-4., 6. * s), (0., 10. * s), (4., 6. * s)]);
            }
        }
        Tool::Marker => {
            line(&[(-8., 5.), (-6., 0.), (3., -9.), (9., -3.), (0., 6.), (-5., 7.), (-8., 5.)]);
            line(&[(-5., 0.), (0., 5.)]);
            line(&[(-9., 9.), (3., 9.)]);
        }
        Tool::Arrow => {
            line(&[(-8., 8.), (8., -8.)]);
            line(&[(-2., -8.), (8., -8.), (8., 2.)]);
        }
        Tool::Rect => p.stroke(r.center(15., 12.), 2., 1.35, c),
        Tool::Ellipse => p.outline_ellipse(r.center(16., 13.), 1.35, c),
        Tool::SelectText => {
            for (dx, dy) in [(-1., -1.), (-1., 1.), (1., -1.), (1., 1.)] {
                line(&[(dx * 5., dy * 9.), (dx * 10., dy * 9.), (dx * 10., dy * 4.)]);
            }
            line(&[(-5., -2.5), (5., -2.5)]);
            line(&[(-5., 2.5), (2., 2.5)]);
        }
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
                    p.fill(rect(x - 2. + i as f32 * 5., y - 2. + j as f32 * 5., 4., 4.), 0.65, c.alpha(if (i + j) % 2 == 0 { 1. } else { 0.5 }));
                }
            }
        }
    }
}
pub(super) fn paper(p: &Painter, canvas: Rect, r: Rect, transparent: bool) {
    p.fill(r, 0., rgb(0xededf0));
    if transparent {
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
        paper(p, canvas, r, self.transparent);
        p.image(thumb, r, 0., 1.);
        if self.edit.is_some() {
            self.draw_edit(p, r);
        } else if self.tool == Tool::SelectText {
            self.draw_reading(p, r, canvas);
        } else if matches!(self.tool, Tool::Eraser | Tool::Move) {
            self.preview_objects(p, r, canvas);
        } else if !self.freehand() {
            // Freehand ink has its own transparent surface during the drag.
            self.draw_drag(p, r);
        }
        p.unclip();
        p.unclip();
    }
    pub(super) fn paint(&mut self, p: &mut Painter, scale: f32) {
        let a = p.area();
        let (w, h) = (a.w, a.h);
        let l = Layout::new(w, h, self.tool).editing(self.edit.is_some());
        let c = self.pal;
        p.liquid_icons(c.liquid);
        let top = c.solid.mix(c.tint.0, 0.45).alpha(1.);
        let bottom = c.solid.mix(c.tint.1, 0.45).alpha(1.);
        p.fill_gradient(a, 0., &[(0., top), (1., bottom)], false);
        brand(p, c, rect(21., 27., 20., 20.));
        text(p, smooth_core::APP, rect(52., 14., l.rail - 60., 46.), 15., c.text, Align::Left, 600);
        p.fill(rect(l.rail, 16., 1., h - 32.), 0., c.line);
        p.fill(rect(22., l.divider, l.rail - 44., 1.), 0., c.line);

        let x = l.card.x;
        text(p, tr("Image editor"), rect(x, 16., header(w)[0].1.x - x - 8., 42.), 20., c.text, Align::Left, 600);
        p.fill(rect(w - 68., 27., 1., 20.), 0., c.line);
        let pix = self.doc.pixels();
        let percent = self.frame(l.canvas).w * scale / pix.w as f32 * 100.;
        let info = format!("{} × {}", pix.w, pix.h);
        let info_w = p.measure(&info, 12.5, 400) + 4.;
        let name = self.name();
        let name_w = (p.measure(name, 13., 600) + 3.).min(l.zoom.x - x - info_w - 44.);
        text(p, name, rect(x + 4., TOP, name_w, 32.), 13., c.dim, Align::Left, 600);
        let mut after = x + name_w + 4.;
        if self.doc.dirty() {
            p.circle(after + 6., TOP + 16., 3., c.accent);
            after += 12.;
        }
        text(p, &info, rect(after + 10., TOP, info_w, 32.), 12.5, c.faint, Align::Left, 400);
        p.material(l.zoom, 12., c.card, &c);
        p.material(l.card, ROW_RADIUS, c.card, &c);
        self.paint_image(p, l.canvas);

        let width_label = if matches!(self.tool, Tool::Text | Tool::Mosaic | Tool::Eraser) { tr("Size") } else { tr("Thickness") };
        for (pair, label) in [(l.ink, tr("Colour")), (l.width, width_label)] {
            if let Some((r, well)) = pair {
                p.material(r, ROW_RADIUS, c.card, &c);
                if well.x - r.x > ROW_PAD + 42. {
                    text(p, label, rect(r.x + ROW_PAD, r.y, well.x - r.x - ROW_PAD - 4., r.h), 13.5, c.text, Align::Left, 400);
                }
                p.material(well, 12., c.well, &c);
            }
        }

        let selecting = self.tool == Tool::SelectText;
        if let Some(edit) = &self.edit {
            let (face, [b, g, r]) = edit.current();
            let rail = l.rail - 24.;
            for (y, label, value) in [(90., tr("Font"), face.family.to_string()), (158., tr("Size"), format!("{} px", face.size))] {
                let row = rect(12., y, rail, 36.);
                p.material(row, 11., c.card, &c);
                text(p, label, rect(17., y - 24., rail - 10., 22.), 12., c.dim, Align::Left, 600);
                let size = if p.measure(&value, 12.5, 600) > rail - 56. { 11. } else { 12.5 };
                text(p, &value, row.inset(25., 0.), size, c.text, Align::Center, 600);
            }
            let row = rect(12., 250., rail, 40.);
            p.material(row, 11., c.card, &c);
            let swatch = rect(24., 260., 20., 20.);
            p.fill(swatch, 6., rgb(u32::from_be_bytes([0, r, g, b])));
            p.stroke(swatch, 6., 1., c.line);
            text(p, &format!("#{r:02X}{g:02X}{b:02X}"), rect(54., row.y, rail - 46., row.h), 13., c.text, Align::Left, 500);
            let cancel = l.buttons.iter().find(|b| b.0 == Action::CancelText).unwrap().1;
            let area = rect(x + 4., cancel.y, cancel.x - x - 12., cancel.h);
            let guide = tr("Click the text on the image to type. Drag to select.");
            if p.measure(guide, 12.5, 400) <= area.w {
                text(p, guide, area, 12.5, c.dim, Align::Left, 400);
            } else {
                let size = if p.height(guide, 12.5, 400, area.w) > area.h { 11.5 } else { 12.5 };
                p.text(guide, area.inset(0., 3.), TextStyle { size, weight: 400, align: Align::Left, color: c.dim, wrap: true });
            }
        } else if selecting && l.card.w >= 558. && self.reading.selection.active() {
            let sample = self.reading.selected().chars().take(140).collect::<String>().replace("\r\n", "  ·  ");
            let line = rect(x, h - 62., l.card.w - 435., 44.);
            p.material(line, ROW_RADIUS, c.card, &c);
            text(p, &sample, line.inset(14., 0.), 13.5, c.text, Align::Left, 400);
        }

        for &(button, r) in &l.buttons {
            let selected = button == Action::Tool(self.tool);
            let hot = self.hover == Some(button) && self.enabled(button);
            let save = button == Action::Save;
            let fg = if save {
                c.on_accent
            } else if !self.enabled(button) {
                c.dim.alpha(0.28)
            } else {
                c.text
            };
            if save {
                p.material(r, 12., if hot { c.accent.mix(c.text, 0.14) } else { c.accent }, &c);
            } else if button == Action::Width(if self.tool == Tool::Eraser { self.eraser } else { self.width }) || button == Action::Smooth(self.smoothing) {
                p.material(r, 9.5, c.raised, &c);
            } else if hot {
                p.material(r, 10., c.glow, &c);
            } else if c.liquid && selected {
                p.material(r, 12., c.card, &c);
            } else if c.liquid && matches!(button, Action::Undo | Action::Redo | Action::Rotate | Action::Close) {
                p.icon_plate(r.center(28., 28.), &c, if self.enabled(button) { 1. } else { 0.4 });
            }
            if selected {
                p.stroke(r.inset(1., 1.), 12., 2., c.accent);
            }
            if self.keyboard == Some(button) {
                p.stroke(r.inset(3., 3.), 8., 1.5, fg);
            }
            match button {
                Action::Tool(_) | Action::Save | Action::Open | Action::Copy => {
                    let mut q = r.inset(11., 0.);
                    let glyph = q.cut_left(18.);
                    if c.liquid && !save && !selected && !hot {
                        p.icon_plate(glyph.center(26., 26.), &c, 1.);
                    }
                    match button {
                        Action::Tool(t) => tool_icon(p, t, glyph, if selected { c.accent } else { c.dim }),
                        Action::Open => p.icon(g::FOLDER, glyph, 15., c.dim),
                        Action::Copy => p.icon(g::COPY, glyph, 15., c.dim),
                        _ => p.icon('\u{e74e}', glyph, 15., fg),
                    }
                    q.cut_left(11.);
                    let weight = if selected || save { 600 } else { 400 };
                    let label = if save && self.saved_copy.is_some() {
                        tr("Save")
                    } else if selecting && button == Action::Copy {
                        tr("Copy image")
                    } else {
                        button.label()
                    };
                    let size = if p.measure(label, 13., weight) > q.w { 12. } else { 13. };
                    text(p, label, q, size, fg, Align::Left, weight);
                }
                Action::Style(style) => {
                    let face = self.edit.as_ref().unwrap().current().0;
                    let active = matches!(style, Style::Bold) && face.weight >= 600 || matches!(style, Style::Italic) && face.italic;
                    let symbol = matches!(style, Style::Prev | Style::Next | Style::Smaller | Style::Larger);
                    if !symbol {
                        p.material(
                            r,
                            11.,
                            if active {
                                c.accent
                            } else if hot {
                                c.raised
                            } else {
                                c.card
                            },
                            &c,
                        );
                    }
                    text(p, button.label(), r, if symbol { 19. } else { 12.5 }, if active { c.on_accent } else { fg }, Align::Center, 600);
                }
                Action::SelectAll | Action::CopyText | Action::EditText | Action::ApplyText | Action::CancelText => {
                    let primary = matches!(button, Action::CopyText | Action::ApplyText) && self.enabled(button);
                    let bg = if primary { c.accent } else { c.card };
                    p.material(r, ROW_RADIUS, if hot { bg.mix(c.text, 0.13) } else { bg }, &c);
                    let col = if primary { c.on_accent } else { fg };
                    text(p, button.label(), r, 13., col, Align::Center, 600);
                    if self.keyboard == Some(button) {
                        p.stroke(r.inset(3., 3.), 9., 1.5, col);
                    }
                }
                Action::Ink(i) => {
                    let radius = (r.w * 0.5 - 4.).clamp(5., 9.);
                    p.circle(r.cx(), r.cy(), radius, rgb(COLOURS[i]));
                    p.outline_ellipse(r.center(2. * radius, 2. * radius), 1., fg.alpha(0.19));
                    if self.ink == i {
                        p.outline_ellipse(r.center(2. * radius + 5., 2. * radius + 5.), 1.6, c.accent);
                    }
                }
                Action::Smooth(i) => text(p, button.label(), r, 12., if self.smoothing == i { c.text } else { c.dim }, Align::Center, if self.smoothing == i { 600 } else { 400 }),
                Action::Width(i) if self.tool == Tool::Eraser => text(p, &super::ERASERS[i].to_string(), r, 12., fg, Align::Center, 600),
                Action::Width(i) => {
                    if self.tool == Tool::Text {
                        text(p, &[18, 28, 44, 68][i].to_string(), r, 12., fg, Align::Center, 600);
                    } else {
                        p.circle(r.cx(), r.cy(), SIZES[i] as f32 * 0.45 + 1., fg);
                    }
                }
                Action::Fit => text(p, &format!("{percent:.0}%"), r, 12.5, c.text, Align::Center, 600),
                _ => {
                    let glyph = match button {
                        Action::Close => g::CLOSE,
                        Action::Undo => '\u{e7a7}',
                        Action::Redo => '\u{e7a6}',
                        Action::Rotate => '\u{e7ad}',
                        Action::ZoomIn => g::ADD,
                        _ => '\u{e738}',
                    };
                    p.icon(glyph, r, 14., if self.enabled(button) { c.dim } else { fg });
                }
            }
        }
        let hint = if let Some(edit) = &self.edit {
            if let Some(note) = edit.error {
                note.to_owned()
            } else if edit.multiline() {
                format!("{}    {}", tr("Enter to apply, Esc to cancel."), tr("Shift+Enter for a new line."))
            } else {
                tr("Enter to apply, Esc to cancel.").into()
            }
        } else if let Some(note) = self.notice {
            note.into()
        } else if selecting && self.reading.busy() {
            tr("Recognising text…").into()
        } else if let Some(issue) = self.reading.issue.filter(|_| selecting) {
            issue.into()
        } else if let Some(b) = self.keyboard.or(self.hover) {
            if selecting && b == Action::Copy {
                tr("Copy image").into()
            } else {
                b.hint()
            }
        } else {
            match self.tool {
                Tool::Pen => tr("Smoothing").into(),
                Tool::Eraser => tr("Erase marks without changing the photo.").into(),
                Tool::Move => tr("Drag a mark or text to move it.").into(),
                Tool::SelectText if self.reading.selection.active() => tr("F2 to edit. Ctrl + C to copy. Esc to clear.").into(),
                Tool::SelectText => tr("Double-click a word to edit it. Drag to select text.").into(),
                Tool::Text => tr("Click the image to type. Enter applies the text.").into(),
                Tool::Crop => tr("Drag to crop. Esc cancels the selection.").into(),
                Tool::Mosaic => tr("Drag over the area to pixelate.").into(),
                _ => tr("Scroll to zoom. Hold Space and drag to pan.").into(),
            }
        };
        let status = rect(x + 4., l.card.bottom() + 2., l.card.w - if self.tool == Tool::Pen { 236. } else { 8. }, 30.);
        text(p, &hint, status, 12.5, if self.notice.is_some() { c.accent } else { c.dim }, Align::Left, 400);
    }
}
