//! Source-resolution edits. All coordinates are image pixels, independent of
//! the window scale. The bitmap, including its alpha, stays premultiplied BGRA.
use smooth_platform::image::Pixels;
use std::collections::VecDeque;
mod objects;
use objects::Mark;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Tool {
    Pen,
    Marker,
    Arrow,
    Rect,
    Ellipse,
    Mosaic,
    Crop,
    Text,
    SelectText,
    Move,
    Eraser,
}

pub(super) type Point = (i32, i32);
/// A gap between two runs of the same gesture outside the photo.
pub(super) const BREAK: Point = (i32::MIN, i32::MIN);
type Pos = (f32, f32);

/// Bounds are inclusive, so the user can select the last row and column.
#[derive(Clone, Copy)]
struct Area {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}
impl Area {
    fn between(p: &Pixels, a: Point, b: Point) -> Option<Self> {
        let x = a.0.min(b.0).max(0) as u32;
        let y = a.1.min(b.1).max(0) as u32;
        let last_x = a.0.max(b.0).min(p.w as i32 - 1);
        let last_y = a.1.max(b.1).min(p.h as i32 - 1);
        if last_x < x as i32 || last_y < y as i32 {
            return None;
        }
        Some(Self { x, y, w: last_x as u32 - x + 1, h: last_y as u32 - y + 1 })
    }
    fn rows(self, p: &mut Pixels) -> impl Iterator<Item = &mut [u8]> {
        p.bgra.chunks_exact_mut(p.w as usize * 4).skip(self.y as usize).take(self.h as usize).map(move |row| &mut row[self.x as usize * 4..(self.x + self.w) as usize * 4])
    }
    fn read_rows(self, p: &Pixels) -> impl Iterator<Item = &[u8]> {
        p.bgra.chunks_exact(p.w as usize * 4).skip(self.y as usize).take(self.h as usize).map(move |row| &row[self.x as usize * 4..(self.x + self.w) as usize * 4])
    }
    fn copy(self, p: &Pixels) -> Pixels {
        let mut bgra = Vec::with_capacity(self.w as usize * self.h as usize * 4);
        for row in self.read_rows(p) {
            bgra.extend_from_slice(row);
        }
        Pixels { w: self.w, h: self.h, bgra }
    }
}

// A patch swaps bytes with the document on undo and redo. No second copy is
// kept for redo. Rotation needs no stored pixels, even on a multi-monitor shot.
enum Change {
    Ink(Area),
    Paint(Area, Pixels),
    Crop(Pixels, usize),
    Rotate,
}
impl Change {
    fn bytes(&self) -> usize {
        match self {
            Self::Paint(_, p) => p.bgra.len(),
            Self::Crop(_, cost) => *cost,
            Self::Rotate | Self::Ink(_) => 0,
        }
    }
    fn swap(&mut self, p: &mut Pixels, forward: bool) {
        match self {
            Self::Ink(_) => {}
            Self::Paint(area, patch) => {
                for (row, other) in area.rows(p).zip(patch.bgra.chunks_exact_mut(patch.w as usize * 4)) {
                    row.swap_with_slice(other);
                }
            }
            Self::Crop(image, _) => std::mem::swap(image, p),
            Self::Rotate => {
                let (w, h) = (p.w as usize, p.h as usize);
                let mut rotated = vec![0u8; p.bgra.len()];
                for (i, src) in p.bgra.as_chunks::<4>().0.iter().enumerate() {
                    let (x, y) = (i % w, i / w);
                    let j = if forward { x * h + h - 1 - y } else { (w - 1 - x) * h + y };
                    rotated[j * 4..j * 4 + 4].copy_from_slice(src);
                }
                std::mem::swap(&mut p.w, &mut p.h);
                p.bgra = rotated;
            }
        }
    }
}
struct Step {
    op: Change,
    revision: u64,
    marks: Vec<Mark>,
    bytes: usize,
}

pub(super) struct Document {
    // Raster operations affect the base. Copy, OCR and export always read pixels().
    pixels: Pixels,
    composite: Option<Pixels>,
    marks: Vec<Mark>,
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    current: u64,
    saved: u64,
    next: u64,
}
impl Document {
    pub(super) fn new(p: Pixels) -> Self {
        Self { pixels: p, composite: None, marks: Vec::new(), undo: VecDeque::new(), redo: Vec::new(), current: 0, saved: 0, next: 1 }
    }
    pub(super) fn pixels(&self) -> &Pixels {
        self.composite.as_ref().unwrap_or(&self.pixels)
    }
    pub(super) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub(super) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub(super) fn dirty(&self) -> bool {
        self.current != self.saved
    }
    pub(super) fn mark_saved(&mut self) {
        self.saved = self.current;
    }
    pub(super) fn undo(&mut self) {
        if let Some(mut step) = self.undo.pop_back() {
            self.swap(&mut step, false);
            self.redo.push(step);
        }
    }
    pub(super) fn redo(&mut self) {
        if let Some(mut step) = self.redo.pop() {
            self.swap(&mut step, true);
            self.undo.push_back(step);
        }
    }
    fn swap(&mut self, step: &mut Step, forward: bool) {
        step.op.swap(&mut self.pixels, forward);
        std::mem::swap(&mut self.marks, &mut step.marks);
        std::mem::swap(&mut self.current, &mut step.revision);
        self.recompose(match step.op {
            Change::Ink(area) | Change::Paint(area, _) => Some(area),
            Change::Crop(..) | Change::Rotate => None,
        });
    }
    fn commit(&mut self, op: Change, marks: Vec<Mark>) {
        self.redo.clear();
        let cost = op.bytes() + self.history_cost(&marks);
        // Keep at least the latest edit reversible, even if one crop of a
        // very large desktop exceeds the normal history budget by itself.
        let mut bytes = cost + self.undo.iter().map(|s| s.bytes).sum::<usize>();
        while self.undo.len() >= 80 || bytes > 96 * 1024 * 1024 {
            let Some(entry) = self.undo.pop_front() else { break };
            bytes -= entry.bytes;
        }
        let mut step = Step { op, revision: self.next, marks, bytes: cost };
        self.swap(&mut step, true);
        self.undo.push_back(step);
        self.next += 1;
    }
    pub(super) fn replace_patch(&mut self, x: u32, y: u32, patch: Pixels) {
        let (w, h) = (patch.w, patch.h);
        if w > 0 && h > 0 && x.checked_add(w).is_some_and(|r| r <= self.pixels.w) && y.checked_add(h).is_some_and(|b| b <= self.pixels.h) && u64::from(w) * u64::from(h) * 4 == patch.bgra.len() as u64
        {
            self.paint_base(Area { x, y, w, h }, patch);
        }
    }
    pub(super) fn rotate(&mut self) {
        if self.valid() {
            let marks = self.marks.iter().map(|mark| mark.rotate(self.pixels.h)).collect();
            self.commit(Change::Rotate, marks);
        }
    }
    fn valid(&self) -> bool {
        let p = &self.pixels;
        p.w > 0 && p.h > 0 && p.w <= i32::MAX as u32 && p.h <= i32::MAX as u32 && p.w as u64 * p.h as u64 * 4 == p.bgra.len() as u64
    }
    pub(super) fn apply(&mut self, tool: Tool, points: &[Point], rgb: u32, width: u32, text: &str) -> bool {
        let (Some(&start), Some(&end)) = (points.first(), points.last()) else { return false };
        if !self.valid() {
            return false;
        }
        let p = &self.pixels;
        let width = width.clamp(1, 1024);
        let (area, mask) = match tool {
            Tool::Crop | Tool::Mosaic => {
                let Some(area) = Area::between(p, start, end) else { return false };
                if tool == Tool::Crop {
                    if area.w == p.w && area.h == p.h {
                        return false;
                    }
                    let op = Change::Crop(area.copy(p), p.bgra.len());
                    let marks = self.marks.iter().filter_map(|mark| mark.crop(area)).collect();
                    self.commit(op, marks);
                    return true;
                }
                let mut patch = area.copy(self.pixels());
                mosaic(&mut patch, (width * 3).max(8) as usize);
                if !self.marks.iter().any(|mark| mark.intersects(area)) && area.read_rows(p).eq(patch.bgra.chunks_exact(area.w as usize * 4)) {
                    return false;
                }
                self.paint_base(area, patch);
                return true;
            }
            Tool::SelectText | Tool::Move => return false,
            Tool::Eraser => return self.erase(points, width),
            Tool::Text => {
                let Some(label) = letter::mask(p, start, text, width) else { return false };
                label
            }
            _ => {
                let Some(lines) = stroke(p, tool, points, width as f32, None) else { return false };
                lines
            }
        };
        let Some(mark) = Mark::new(area, mask, rgb, tool == Tool::Marker) else { return false };
        let mut marks = self.marks.clone();
        marks.push(mark);
        self.commit(Change::Ink(area), marks);
        true
    }
}

fn mosaic(p: &mut Pixels, side: usize) {
    let (w, h) = (p.w as usize, p.h as usize);
    // Distribute any remainder across the grid. A thin strip at the edge
    // must not turn into a row of nearly unchanged source pixels.
    let (cols, rows) = ((w / side).max(1), (h / side).max(1));
    for row in 0..rows {
        let (y, bottom) = (row * h / rows, (row + 1) * h / rows);
        for col in 0..cols {
            let (x, right) = (col * w / cols, (col + 1) * w / cols);
            let mut sum = [0u64; 4];
            for j in y..bottom {
                for pixel in p.bgra[4 * (j * w + x)..4 * (j * w + right)].as_chunks::<4>().0 {
                    for (s, &v) in sum.iter_mut().zip(pixel) {
                        *s += v as u64;
                    }
                }
            }
            let n = ((right - x) * (bottom - y)) as u64;
            let average = sum.map(|s| ((s + n / 2) / n) as u8);
            for j in y..bottom {
                p.bgra[4 * (j * w + x)..4 * (j * w + right)].as_chunks_mut::<4>().0.fill(average);
            }
        }
    }
}

/// The live preview and final bitmap share the stroke and arrow geometry.
pub(super) fn path(tool: Tool, points: &[Point], width: f32) -> Option<Vec<Pos>> {
    let first = *points.first()?;
    let last = *points.last()?;
    let a = (first.0 as f32, first.1 as f32);
    let b = (last.0 as f32, last.1 as f32);
    Some(match tool {
        Tool::Pen | Tool::Marker | Tool::Eraser => points.iter().map(|&(x, y)| (x as f32, y as f32)).collect(),
        Tool::Rect => vec![a, (a.0, b.1), b, (b.0, a.1), a],
        Tool::Arrow => {
            let (dx, dy) = (a.0 - b.0, a.1 - b.1);
            let d = dx.hypot(dy);
            if d < 1. {
                return None;
            }
            let k = (width * 4.).max(12.).min(d * 0.55) / d;
            let wing = |s: f32| (b.0 + k * (0.8660254 * dx - s * 0.5 * dy), b.1 + k * (0.8660254 * dy + s * 0.5 * dx));
            vec![a, b, wing(1.), b, wing(-1.)]
        }
        Tool::Ellipse => {
            let (x, y) = ((a.0 + b.0) / 2., (a.1 + b.1) / 2.);
            let (rx, ry) = ((a.0 - b.0).abs() / 2., (a.1 - b.1).abs() / 2.);
            // Chord error under a quarter pixel on normal screen-sized images.
            let steps = (5. * rx.max(ry).sqrt()).ceil().clamp(16., 4096.) as usize;
            (0..=steps)
                .map(|i| {
                    let (s, c) = (i as f32 * std::f32::consts::TAU / steps as f32).sin_cos();
                    (x + c * rx, y + s * ry)
                })
                .collect()
        }
        _ => return None,
    })
}

fn stroke(p: &Pixels, tool: Tool, points: &[Point], width: f32, clip: Option<Area>) -> Option<(Area, Vec<u8>)> {
    // Build one union mask for the whole gesture, including isolated dots.
    // Splitting before conversion keeps the sentinel out of coordinate math.
    let paths: Vec<_> = points.split(|&p| p == BREAK).filter_map(|run| path(tool, run, width)).collect();
    let a = paths.first()?[0];
    let (mut x0, mut y0, mut x1, mut y1) = (a.0, a.1, a.0, a.1);
    for &(x, y) in paths.iter().flatten() {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    let edge = (width + 1.) / 2.;
    let area = Area::between(p, ((x0 - edge).floor() as i32, (y0 - edge).floor() as i32), ((x1 + edge).ceil() as i32, (y1 + edge).ceil() as i32))?;
    let area = if let Some(bounds) = clip { area.intersection(bounds)? } else { area };
    let mut mask = vec![0; area.w as usize * area.h as usize];
    let local = |(x, y): Pos| (x - area.x as f32, y - area.y as f32);
    for run in paths {
        if run.len() == 1 {
            segment(&mut mask, area, local(run[0]), local(run[0]), edge);
        }
        for line in run.windows(2) {
            segment(&mut mask, area, local(line[0]), local(line[1]), edge);
        }
    }
    Some((area, mask))
}

// Rasterize a round-capped line. Each scanline only visits the part of the
// segment within the brush radius. The union mask avoids dark joins and
// self-intersections on a translucent highlighter stroke.
fn segment(mask: &mut [u8], area: Area, a: Pos, b: Pos, edge: f32) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = (dx * dx + dy * dy).max(f32::EPSILON);
    let y0 = (a.1.min(b.1) - edge).max(0.) as usize;
    let y1 = ((a.1.max(b.1) + edge) as usize).min(area.h as usize - 1);
    for j in y0..=y1 {
        let y = j as f32 - a.1;
        let (u, v) = if dy.abs() < f32::EPSILON { (0., 1.) } else { (((y - edge) / dy).clamp(0., 1.), ((y + edge) / dy).clamp(0., 1.)) };
        let x0 = (a.0 + (u * dx).min(v * dx) - edge).max(0.) as usize;
        let x1 = ((a.0 + (u * dx).max(v * dx) + edge) as usize).min(area.w as usize - 1);
        for i in x0..=x1 {
            let x = i as f32 - a.0;
            let t = ((x * dx + y * dy) / len2).clamp(0., 1.);
            let (ex, ey) = (x - t * dx, y - t * dy);
            let cov = ((edge - (ex * ex + ey * ey).sqrt()).clamp(0., 1.) * 255. + 0.5) as u8;
            let slot = &mut mask[j * area.w as usize + i];
            *slot = (*slot).max(cov);
        }
    }
}

mod letter {
    use super::{Area, Pixels, Point};
    use windows::core::w;
    use windows::Win32::{
        Foundation::{COLORREF, RECT},
        Graphics::Gdi::*,
    };

    #[derive(Default)]
    struct Canvas {
        dc: HDC,
        font: HFONT,
        bitmap: HBITMAP,
    }
    impl Drop for Canvas {
        fn drop(&mut self) {
            // Deleting the private memory DC releases both selections.
            unsafe {
                if !self.dc.is_invalid() {
                    let _ = DeleteDC(self.dc);
                }
                if !self.font.is_invalid() {
                    let _ = DeleteObject(self.font.into());
                }
                if !self.bitmap.is_invalid() {
                    let _ = DeleteObject(self.bitmap.into());
                }
            }
        }
    }

    /// Use Windows glyph layout, including fallback fonts. GDI's alpha
    /// channel is undefined, so read grayscale coverage instead.
    pub(super) fn mask(p: &Pixels, (x, y): Point, text: &str, size: u32) -> Option<(Area, Vec<u8>)> {
        if text.trim().is_empty() || text.len() > 32_768 || x < 0 || y < 0 || x >= p.w as i32 || y >= p.h as i32 {
            return None;
        }
        let mut units: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let mut c = Canvas {
                dc: CreateCompatibleDC(None),
                font: CreateFontW(-(size as i32), 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI")),
                ..Default::default()
            };
            if c.dc.is_invalid() || c.font.is_invalid() || SelectObject(c.dc, c.font.into()).is_invalid() {
                return None;
            }
            let mut bounds = RECT::default();
            if DrawTextW(c.dc, &mut units, &mut bounds, DT_CALCRECT | DT_NOPREFIX) == 0 {
                return None;
            }
            // Move the entire label inside the photo. A label that cannot
            // fit at all stays in the native input for correction.
            if bounds.right <= 0 || bounds.bottom <= 0 || bounds.right > p.w as i32 || bounds.bottom > p.h as i32 {
                return None;
            }
            let w = bounds.right.saturating_add(2).min(p.w as i32);
            let h = bounds.bottom;
            let (x, y) = (x.min(p.w as i32 - w), y.min(p.h as i32 - h));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            c.bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            if bits.is_null() || SelectObject(c.dc, c.bitmap.into()).is_invalid() {
                return None;
            }
            let n = w as usize * h as usize;
            std::ptr::write_bytes(bits.cast::<u8>(), 0, n * 4);
            SetTextColor(c.dc, COLORREF(0x00ffffff));
            SetBkMode(c.dc, TRANSPARENT);
            bounds.right = w;
            bounds.bottom = h;
            if DrawTextW(c.dc, &mut units, &mut bounds, DT_NOPREFIX) == 0 || !GdiFlush().as_bool() {
                return None;
            }
            let mask = std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), n).iter().map(|px| px[1]).collect();
            Some((Area { x: x as u32, y: y as u32, w: w as u32, h: h as u32 }, mask))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn blank(w: u32, h: u32) -> Document {
        Document::new(Pixels { w, h, bgra: vec![0; 4 * (w * h) as usize] })
    }
    fn pixel(d: &Document, x: usize, y: usize) -> [u8; 4] {
        d.pixels().bgra.as_chunks::<4>().0[y * d.pixels().w as usize + x]
    }
    #[test]
    fn history_survives_crop_rotation_and_branch() {
        let mut d = blank(6, 4);
        assert!(d.apply(Tool::Pen, &[(1, 2)], 0xff0011, 1, ""));
        d.mark_saved();
        assert!(d.apply(Tool::Crop, &[(4, 3), (1, 1)], 0, 1, ""));
        d.rotate();
        assert_eq!((d.pixels().w, d.pixels().h), (3, 4));
        assert_eq!(pixel(&d, 1, 0), [17, 0, 255, 255]);
        d.undo();
        d.undo();
        assert!(!d.dirty());
        assert_eq!(pixel(&d, 1, 2), [17, 0, 255, 255]);
        d.redo();
        d.redo();
        assert!(d.dirty());
        d.undo();
        d.undo();
        d.undo();
        assert!(!d.can_undo());
        assert!(d.can_redo());
        assert!(d.apply(Tool::Pen, &[(0, 0)], 0xff, 1, ""));
        assert!(!d.can_redo() && d.dirty());
    }
    #[test]
    fn marker_self_intersection_counts_once_and_keeps_premultiplication() {
        let mut d = blank(10, 10);
        assert!(d.apply(Tool::Marker, &[(0, 0), (8, 8), (0, 8), (8, 0)], 0xff0000, 3, ""));
        assert_eq!(pixel(&d, 4, 4), [0, 0, 96, 96]);
        assert_eq!(pixel(&d, 9, 4), [0; 4]);
        d.undo();
        assert!(d.pixels().bgra.iter().all(|&v| v == 0));
    }
    #[test]
    fn closed_shapes_do_not_fill_their_centres() {
        for tool in [Tool::Rect, Tool::Ellipse] {
            let mut d = blank(23, 23);
            assert!(d.apply(tool, &[(20, 20), (2, 2)], 0xffff00, 2, ""));
            assert_eq!(pixel(&d, 11, 11), [0; 4]);
            assert_eq!(pixel(&d, 11, 2), [0, 255, 255, 255]);
        }
    }
    #[test]
    fn mosaic_is_local_and_reversible() {
        let mut d = blank(20, 12);
        assert!(d.apply(Tool::Arrow, &[(1, 6), (18, 6)], 0xffffff, 1, ""));
        let prev = d.pixels().clone();
        assert!(d.apply(Tool::Mosaic, &[(3, 2), (10, 9)], 0, 1, ""));
        assert_eq!(pixel(&d, 3, 2), pixel(&d, 10, 9));
        assert_eq!(pixel(&d, 2, 6), [255; 4]);
        d.undo();
        assert_eq!(d.pixels(), &prev);
        assert!(!d.apply(Tool::Crop, &[(-1, -2), (30, 30)], 0, 2, ""));
        assert!(!d.apply(Tool::Arrow, &[], 0, 1, ""));
        assert!(d.can_redo());
    }
    #[test]
    fn labels_shift_inside_the_image_and_oversize_text_is_rejected_intact() {
        let mut d = blank(240, 56);
        assert!(!d.apply(Tool::Text, &[(12, 5)], 0, 24, " "));
        assert!(!d.apply(Tool::Text, &[(239, 55)], 0, 24, &"Привет".repeat(20)));
        assert!(!d.apply(Tool::Text, &[(239, 55)], 0, 90, "Я"));
        assert!(!d.can_undo());
        assert!(d.apply(Tool::Text, &[(12, 5)], 0x00ff00, 24, "Привет мир"));
        assert!(d.pixels().bgra.as_chunks::<4>().0.iter().any(|p| p[1] > 80 && p[3] == p[1]));
        assert_eq!(pixel(&d, 5, 12), [0; 4]);
        let ink = |doc: &Document| doc.pixels().bgra.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).copied().collect::<Vec<_>>();
        let whole = ink(&d);
        d.undo();
        assert!(d.apply(Tool::Text, &[(239, 55)], 0x00ff00, 24, "Привет мир"));
        assert_eq!(ink(&d), whole);
    }
    #[test]
    fn history_is_bounded() {
        let mut d = blank(2, 2);
        for _ in 0..120 {
            d.rotate();
        }
        assert_eq!(d.undo.len(), 80);
    }
}
