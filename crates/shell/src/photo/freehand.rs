//! Keep pointer samples for hit testing and filter only committed and previewed ink.
use super::{model::BREAK, Drag, Editor, Point, Tool, XY};
use smooth_core::Rect;
use std::borrow::Cow;

// The first and last samples stay under the pointer. The short symmetric
// kernels suppress jitter without making the tip trail behind fast motion.
pub(super) fn curve(raw: &[Point], level: usize) -> Cow<'_, [Point]> {
    if level == 0 || raw.len() < 3 {
        return Cow::Borrowed(raw);
    }
    let mut result = raw.to_vec();
    for (source, out) in raw.split(|p| *p == BREAK).zip(result.split_mut(|p| *p == BREAK)) {
        for (i, point) in out.iter_mut().enumerate().take(source.len().saturating_sub(1)).skip(1) {
            let filter = |axis: fn(Point) -> i32| {
                let x = |idx: usize| i64::from(axis(source[idx.min(source.len() - 1)]));
                let middle = x(i);
                let sum = if level == 1 { 4 * (x(i - 1) + 2 * middle + x(i + 1)) } else { x(i.saturating_sub(2)) + 4 * x(i - 1) + 6 * middle + 4 * x(i + 1) + x(i + 2) };
                // Avoid cutting large corners when the OS coalesces sparse samples.
                ((sum + 8) / 16).clamp(middle - 12, middle + 12) as i32
            };
            *point = (filter(|p| p.0), filter(|p| p.1));
        }
    }
    Cow::Owned(result)
}

impl Drag {
    pub(super) fn delta(&self) -> Point {
        match (self.points.first(), self.points.last()) {
            (Some(a), Some(b)) => (b.0 - a.0, b.1 - a.1),
            _ => (0, 0),
        }
    }
}

// Intersect the line from an inside point to an outside point with the
// visible image. Ignore motion along the outside until the pointer re-enters.
fn edge(frame: Rect, canvas: Rect, (x, y): XY, (a, b): XY) -> XY {
    let mut t = 1.0_f32;
    for (v, end, lo, hi) in [(x, a, frame.x.max(canvas.x), frame.right().min(canvas.right())), (y, b, frame.y.max(canvas.y), frame.bottom().min(canvas.bottom()))] {
        if end < lo && end < v {
            t = t.min((lo - v) / (end - v));
        }
        if end >= hi && end > v {
            t = t.min((hi - v) / (end - v));
        }
    }
    (x + (a - x) * t.max(0.), y + (b - y) * t.max(0.))
}

impl Editor {
    pub(super) fn extend_stroke(&mut self, frame: Rect, canvas: Rect, pos: XY) -> bool {
        let Some(d) = &self.drag else { return false };
        let Some(&last) = d.points.last() else { return false };
        let outside = !frame.contains(pos.0, pos.1) || !canvas.contains(pos.0, pos.1);
        let start = d.outside;
        let boundary = if let Some(prev) = start {
            self.image_point(frame, edge(frame, canvas, pos, prev))
        } else if outside {
            let k = frame.w / self.doc.pixels().w as f32;
            let from = (frame.x + (last.0 as f32 + 0.5) * k, frame.y + (last.1 as f32 + 0.5) * k);
            self.image_point(frame, edge(frame, canvas, from, pos))
        } else {
            last
        };
        let at = self.image_point(frame, pos);
        let d = self.drag.as_mut().unwrap();
        d.outside = outside.then_some(pos);
        if outside {
            if start.is_some() || boundary == last {
                return false;
            }
            d.points.push(boundary);
        } else if start.is_some() {
            d.points.extend([BREAK, boundary]);
            if boundary != at {
                d.points.push(at);
            }
        } else if last != at {
            d.points.push(at);
        } else {
            return false;
        }
        true
    }

    pub(super) fn finish_drag(&mut self, drag: Drag) {
        if drag.pan.is_some() || self.tool == Tool::SelectText {
            return;
        }
        if let Some(index) = drag.object {
            if self.doc.move_object(index, drag.delta()) {
                self.changed();
            }
        } else if self.tool == Tool::Pen {
            self.apply(&curve(&drag.points, self.smoothing), "");
        } else if drag.points.len() > 1 || matches!(self.tool, Tool::Marker | Tool::Eraser) {
            self.apply(&drag.points, "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn smoothing_preserves_endpoints_and_breaks() {
        let raw = [(0, 0), (5, 9), (10, 0), (15, 9), (20, 0), BREAK, (250, 200), (260, 210)];
        assert_eq!(&*curve(&raw, 0), &raw);
        for level in 1..=2 {
            let out = curve(&raw, level);
            assert_eq!(out[0], raw[0]);
            assert_eq!(out[4..], raw[4..]);
            assert!(out[1].1 < 9 && out[2].1 > 0);
        }
    }
}
