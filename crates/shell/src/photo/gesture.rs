//! Show a gesture over the cached image without changing the document.
use super::{freehand::curve, model, Editor, Tool, COLOURS};
use smooth_compose::{Align, Bitmap, Painter, TextStyle};
use smooth_core::{
    color::{rgb, Color},
    rect, Rect,
};

impl Editor {
    pub(super) fn freehand(&self) -> bool {
        matches!(self.tool, Tool::Pen | Tool::Marker) && self.drag.as_ref().is_some_and(|drag| drag.pan.is_none())
    }
    // Repaint the filter's tail too. The last two samples may change as
    // the tip advances, but earlier joins remain on the composition layer.
    pub(super) fn stroke_damage(&self, frame: Rect) -> Option<Rect> {
        let points = &self.drag.as_ref()?.points;
        let &last = points.last()?;
        let mut lo = last;
        let mut hi = last;
        let n = if self.tool == Tool::Pen { 2 + self.smoothing * 2 } else { 2 };
        for &(x, y) in points.iter().rev().take(n).take_while(|p| **p != model::BREAK) {
            lo = (lo.0.min(x), lo.1.min(y));
            hi = (hi.0.max(x), hi.1.max(y));
        }
        let k = frame.w / self.doc.pixels().w as f32;
        let pad = self.thickness() as f32 * k * 0.5 + 2.;
        let x = frame.x + (lo.0 as f32 + 0.5) * k;
        let y = frame.y + (lo.1 as f32 + 0.5) * k;
        Some(rect(x, y, (hi.0 - lo.0) as f32 * k, (hi.1 - lo.1) as f32 * k).inset(-pad, -pad))
    }

    pub(super) fn preview_objects(&self, p: &mut Painter, frame: Rect, canvas: Rect) {
        let Some(d) = self.drag.as_ref().filter(|d| d.pan.is_none()) else { return };
        let image = self.doc.pixels();
        let k = frame.w / image.w as f32;
        let place = |x: i32, y: i32, w: u32, h: u32| rect(frame.x + x as f32 * k, frame.y + y as f32 * k, w as f32 * k, h as f32 * k);
        let patch = if let Some(index) = d.object { self.doc.preview_move(index, d.delta()) } else { self.doc.preview_erase(&d.points, self.thickness()) };
        if let Some((x, y, pixels)) = patch {
            let r = place(x, y, pixels.w, pixels.h);
            let scale = (6144. / pixels.w.max(pixels.h) as f32).min(1.);
            let pixels = if scale < 1. { pixels.shrink((pixels.w as f32 * scale).max(1.) as u32, (pixels.h as f32 * scale).max(1.) as u32) } else { pixels };
            let patch = Bitmap::new(pixels.w, pixels.h, pixels.bgra);
            p.clip(r);
            if self.transparent {
                super::view::paper(p, canvas, r, true);
            }
            p.image(&patch, r, 0., 1.);
            p.unclip();
        }
        if let Some((x, y, w, h)) = d.object.and_then(|i| self.doc.object_bounds(i)) {
            let (dx, dy) = d.delta();
            let r = place((x + dx).clamp(0, (image.w - w) as i32), (y + dy).clamp(0, (image.h - h) as i32), w, h).inset(-3., -3.);
            p.stroke(r, 4., 2.5, Color::BLACK.alpha(0.6));
            p.stroke(r, 4., 1., Color::WHITE);
        } else if let Some(&(x, y)) = d.points.last().filter(|_| d.outside.is_none()) {
            let size = (self.thickness() as f32 * k).max(3.);
            let r = rect(frame.x + (x as f32 + 0.5) * k - size / 2., frame.y + (y as f32 + 0.5) * k - size / 2., size, size);
            p.outline_ellipse(r, 2.5, Color::BLACK.alpha(0.65));
            p.outline_ellipse(r, 1., Color::WHITE);
        }
    }

    pub(super) fn draw_drag(&self, p: &Painter, frame: Rect) {
        let Some(drag) = self.drag.as_ref().filter(|d| d.pan.is_none()) else { return };
        let (Some(&a), Some(&b)) = (drag.points.first(), drag.points.last()) else { return };
        let image = self.doc.pixels();
        let k = frame.w / image.w as f32;
        let (x, y) = (frame.x + a.0.min(b.0) as f32 * k, frame.y + a.1.min(b.1) as f32 * k);
        let (w, h) = (a.0.abs_diff(b.0) + 1, a.1.abs_diff(b.1) + 1);
        let area = rect(x, y, w as f32 * k, h as f32 * k);
        let ink = rgb(COLOURS[self.ink]);
        let thickness = self.thickness() as f32;
        let stroke = thickness * k;
        match self.tool {
            Tool::Text => {}
            Tool::Pen | Tool::Marker => {
                let col = if self.tool == Tool::Marker { ink.alpha(96. / 255.) } else { ink };
                let path = curve(&drag.points, if self.tool == Tool::Pen { self.smoothing } else { 0 });
                for run in path.split(|p| *p == model::BREAK) {
                    let mapped: Vec<_> = run.iter().map(|&(x, y)| (frame.x + (x as f32 + 0.5) * k, frame.y + (y as f32 + 0.5) * k)).collect();
                    p.polyline(&mapped, stroke, col);
                }
            }
            Tool::Crop | Tool::Mosaic => {
                if self.tool == Tool::Crop {
                    let shade = Color::BLACK.alpha(0.54);
                    p.fill(rect(frame.x, frame.y, frame.w, y - frame.y), 0., shade);
                    p.fill(rect(frame.x, area.bottom(), frame.w, frame.bottom() - area.bottom()), 0., shade);
                    p.fill(rect(frame.x, y, x - frame.x, area.h), 0., shade);
                    p.fill(rect(area.right(), y, frame.right() - area.right(), area.h), 0., shade);
                } else {
                    // Limit the preview grid cost, even for a whole desktop.
                    let cell = (thickness * 3.).max(8.) * k;
                    let cols = (area.w / cell).floor().clamp(1., 16.) as usize;
                    let rows = (area.h / cell).floor().clamp(1., 12.) as usize;
                    let (cw, ch) = (area.w / cols as f32, area.h / rows as f32);
                    for row in 0..rows {
                        for col in 0..cols {
                            let c = if (row + col).is_multiple_of(2) { Color::WHITE } else { Color::BLACK };
                            p.fill(rect(x + cw * col as f32, y + ch * row as f32, cw, ch), 0., c.alpha(0.34));
                        }
                    }
                }
                if area.w >= 2. && area.h >= 2. {
                    p.stroke(area.inset(-1., -1.), 0., 1., Color::BLACK.alpha(0.72));
                    p.stroke(area, 0., 1., Color::WHITE);
                }
                let label = format!("{w} × {h}");
                let width = p.measure(&label, 12., 600) + 18.;
                if frame.w >= width && frame.h >= 25. {
                    let top = if y - frame.y >= 31. { y - 31. } else { y + 6. };
                    let badge = rect((area.cx() - width / 2.).clamp(frame.x, (frame.right() - width).max(frame.x)), top.min(frame.bottom() - 25.), width, 25.);
                    p.fill(badge, 8., rgb(0x12131b).alpha(0.9));
                    p.text(&label, badge, TextStyle { size: 12., weight: 600, align: Align::Center, color: Color::WHITE, wrap: false });
                }
            }
            Tool::Ellipse if w > 1 && h > 1 => p.outline_ellipse(area.inset(k * 0.5, k * 0.5), stroke, ink),
            _ => {
                if let Some(mut path) = model::path(self.tool, &drag.points, thickness) {
                    for (x, y) in &mut path {
                        *x = frame.x + (*x + 0.5) * k;
                        *y = frame.y + (*y + 0.5) * k;
                    }
                    p.polyline(&path, stroke, ink);
                }
            }
        }
    }
}
