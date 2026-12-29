//! All positions are in bitmap pixels until paint time. The native Windows
//! input buffer uses UTF-16 offsets, including two units for each CRLF.
use super::{Edit, Line};
use smooth_compose::{Bitmap, Painter};
use smooth_core::{color::rgb, rect, Rect};
use std::{ops::Range, rc::Rc};

#[derive(Default)]
pub(super) struct Inline {
    pub range: Range<usize>,
    rows: Vec<Row>,
}

struct Row {
    start: usize,
    stops: Vec<f32>,
    top: f32,
    height: f32,
    // In an invalid draft the original pixels must stay intact. Show the
    // draft on the line in a warning box, never in the exported patch.
    warning: Option<(Rc<Bitmap>, Rect)>,
}

impl Row {
    fn end(&self) -> usize {
        self.start + self.stops.len() - 1
    }
    fn x(&self, offset: usize) -> f32 {
        self.stops[offset.clamp(self.start, self.end()) - self.start]
    }
    fn bounds(&self) -> Rect {
        rect(self.stops[0], self.top, (self.x(self.end()) - self.stops[0]).max(2.), self.height)
    }
    fn nearest(&self, x: f32) -> usize {
        // Coincident positions include the boundary inside a surrogate pair.
        let mut index = 0;
        for (i, &stop) in self.stops.iter().enumerate().skip(1) {
            let last = self.stops[index];
            if stop > last {
                if x < (stop + last) * 0.5 {
                    break;
                }
                index = i;
            }
        }
        self.start + index
    }
}

impl Line {
    fn row(&self, start: usize, prefix: &str, text: &str, suffix: &str, error: bool) -> Row {
        let mut height = self.face.size as f32;
        let mut top = self.baseline as f32 - height * 0.81;
        let content = format!("{prefix}{text}{suffix}");
        let skip = prefix.encode_utf16().count();
        let len = text.encode_utf16().count();
        let mut stops = self.face.caret_positions(&content);
        // The original screenshot can have different spacing between words.
        // Use the actual ink of each OCR word until this line is re-rendered.
        if !error && content == self.old && self.face == self.matched {
            for (n, (&i, ink)) in self.word_offsets.iter().zip(&self.original).enumerate().skip(1) {
                if i > 0 && i < stops.len() {
                    let target = (ink.x as i32 - self.original[0].x as i32) as f32;
                    let delta = target.max(stops[i - 1]) - stops[i];
                    let end = self.word_offsets.get(n + 1).copied().unwrap_or(stops.len());
                    for stop in &mut stops[i..end] {
                        *stop += delta;
                    }
                }
            }
        }
        let mut stops = stops[skip..=skip + len].to_vec();
        let mut left = self.x as f32;
        let mut scale = 1.;
        let mut warning = None;
        if error {
            height = height.min(self.matched.size as f32);
            top = self.baseline as f32 - height * 0.81;
            left += stops[0];
            let offset = stops[0];
            scale = (height / self.face.size as f32).min((self.stop as f32 - left).max(1.) / (stops[len] - offset).max(1.));
            for stop in &mut stops {
                *stop -= offset;
            }
            if let Some(g) = self.face.render(text) {
                let pixels = g.alpha.into_iter().flat_map(|a| [a; 4]).collect();
                let bounds = rect(left + g.left as f32 * scale, self.baseline as f32 + g.top as f32 * scale, g.w as f32 * scale, g.h as f32 * scale);
                warning = Some((Bitmap::new(g.w, g.h, pixels), bounds));
            }
        }
        for x in &mut stops {
            *x = left + *x * scale;
        }
        Row { start, stops, top, height, warning }
    }
}

impl Edit {
    pub(super) fn layout_text(&mut self) {
        let mut start = 0;
        let mut rows = Vec::new();
        let mut parts = self.value.splitn(self.lines.len(), '\n').peekable();
        for (i, line) in self.lines.iter().enumerate() {
            let Some(part) = parts.next() else { break };
            let text = if parts.peek().is_some() { part.strip_suffix('\r').unwrap_or(part) } else { part };
            let before = if i == 0 { self.before.as_str() } else { "" };
            let after = if i + 1 == self.lines.len() { self.after.as_str() } else { "" };
            // Extra pasted rows stay selectable while the user fixes overflow.
            let single = text.replace(['\r', '\n'], " ");
            rows.push(line.row(start, before, &single, after, self.error.is_some()));
            start += part.encode_utf16().count() + 1;
        }
        self.inline.rows = rows;
    }
    pub(in crate::photo) fn select(&mut self, from: usize, to: usize) {
        self.inline.range = from.min(to)..from.max(to);
    }
    pub(in crate::photo) fn selection(&self) -> Range<usize> {
        self.inline.range.clone()
    }
    pub(in crate::photo) fn offset_at(&self, (x, y): (f32, f32), dragging: bool) -> Option<usize> {
        self.inline
            .rows
            .iter()
            .filter(|r| dragging || r.bounds().inset(-r.height.max(8.) * 0.45, -4.).contains(x, y))
            .min_by(|a, b| (a.bounds().cy() - y).abs().total_cmp(&(b.bounds().cy() - y).abs()))
            .map(|row| row.nearest(x))
    }
    pub(in crate::photo) fn caret(&self) -> Option<Rect> {
        let pos = self.inline.range.start;
        let row = self.inline.rows.iter().find(|row| row.end() >= pos)?;
        Some(rect(row.x(pos), row.top, 0., row.height))
    }

    pub(super) fn draw_inline(&self, p: &Painter, frame: Rect, k: f32) {
        let screen = |r: Rect| rect(frame.x + r.x * k, frame.y + r.y * k, r.w * k, r.h * k);
        let blue = rgb(0x287df6);
        let range = &self.inline.range;
        for row in &self.inline.rows {
            let bounds = screen(row.bounds());
            if self.error.is_some() {
                p.fill(bounds.inset(-2., -1.), 3., rgb(0x612634));
                if let Some((bitmap, ink)) = &row.warning {
                    p.image(bitmap, screen(*ink), 0., 1.);
                }
            }
            if range.start < row.end() && range.end > row.start {
                let x = row.x(range.start);
                let w = row.x(range.end) - x;
                p.fill(screen(rect(x, row.top, w, row.height)), 1., blue.alpha(0.32));
            }
            let tint = if self.error.is_some() { rgb(0xff7868) } else { blue };
            p.stroke(bounds.inset(-2.5, -1.5), 3., 1., tint.alpha(0.75));
        }
        if let Some(c) = self.caret().filter(|_| range.is_empty()) {
            let r = screen(c);
            let x = r.x.clamp(frame.x, frame.right());
            let bar = rect(x - 0.9, r.y, 1.8, r.h.max(5.));
            p.fill(bar.inset(-0.8, -0.5), 0., rgb(0xffffff).alpha(0.85));
            p.fill(bar, 0., rgb(0x1365e5));
        }
    }
}
