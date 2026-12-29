//! Show a gesture over the cached image without changing the document.
use super::{model, Editor, Tool, COLOURS};
use smooth_compose::{Align, Painter, TextStyle};
use smooth_core::{
    color::{rgb, Color},
    rect, Rect,
};

impl Editor {
    pub(super) fn freehand(&self) -> bool {
        matches!(self.tool, Tool::Pen | Tool::Marker) && self.drag.as_ref().is_some_and(|drag| drag.pan.is_none())
    }
    /// One mouse move adds one segment. Include both round caps, the
    /// previous join and a margin for antialiasing, in the same DIPs as draw_drag.
    pub(super) fn stroke_damage(&self, frame: Rect) -> Option<Rect> {
        let [.., a, b] = self.drag.as_ref()?.points.as_slice() else { return None };
        let k = frame.w / self.doc.pixels().w as f32;
        let pad = self.thickness() as f32 * k * 0.5 + 2.;
        let x = frame.x + (a.0.min(b.0) as f32 + 0.5) * k;
        let y = frame.y + (a.1.min(b.1) as f32 + 0.5) * k;
        Some(rect(x, y, a.0.abs_diff(b.0) as f32 * k, a.1.abs_diff(b.1) as f32 * k).inset(-pad, -pad))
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
                    let col = if self.tool == Tool::Marker { ink.alpha(96. / 255.) } else { ink };
                    p.polyline(&path, stroke, col);
                }
            }
        }
    }
}
