//! Removable annotations, in stacking order. An annotation stores only its
//! nonzero alpha runs and colour. Moving it shares the mask with Undo/Redo.
//! The raster underneath is never derived by sampling nearby pixels.
use super::{stroke, Area, Change, Document, Pixels, Point, Tool};
use std::{collections::HashSet, rc::Rc};

struct Run {
    x: u32,
    y: u32,
    alpha: Box<[u8]>,
}

#[derive(Clone)]
pub(super) struct Mark {
    area: Area,
    color: [u8; 4],
    runs: Rc<Vec<Run>>,
}

impl Area {
    pub(super) fn intersection(self, b: Self) -> Option<Self> {
        let (x, y) = (self.x.max(b.x), self.y.max(b.y));
        let (right, bottom) = ((self.x + self.w).min(b.x + b.w), (self.y + self.h).min(b.y + b.h));
        (right > x && bottom > y).then(|| Self { x, y, w: right - x, h: bottom - y })
    }
    fn union(self, b: Self) -> Self {
        let (x, y) = (self.x.min(b.x), self.y.min(b.y));
        Self { x, y, w: (self.x + self.w).max(b.x + b.w) - x, h: (self.y + self.h).max(b.y + b.h) - y }
    }
    fn index(self, x: u32, y: u32) -> usize {
        (y - self.y) as usize * self.w as usize + (x - self.x) as usize
    }
}

impl Mark {
    pub(super) fn new(area: Area, mut mask: Vec<u8>, rgb: u32, marker: bool) -> Option<Self> {
        if marker {
            for a in &mut mask {
                *a = ((u32::from(*a) * 96 + 127) / 255) as u8;
            }
        }
        Self::pack(area, &mask, [rgb as u8, (rgb >> 8) as u8, (rgb >> 16) as u8, 255])
    }
    fn pack(area: Area, mask: &[u8], color: [u8; 4]) -> Option<Self> {
        let mut runs = Vec::new();
        let mut left = area.w;
        let mut right = 0;
        for (y, row) in mask.chunks_exact(area.w as usize).enumerate() {
            let mut x = 0;
            while x < row.len() {
                if row[x] == 0 {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < row.len() && row[x] != 0 {
                    x += 1;
                }
                runs.push(Run { x: start as u32, y: y as u32, alpha: row[start..x].into() });
                left = left.min(start as u32);
                right = right.max(x as u32);
            }
        }
        // Clamp moves to visible ink, not the padding used by the rasterizer.
        let top = runs.first()?.y;
        let bottom = runs.last()?.y + 1;
        for run in &mut runs {
            run.x -= left;
            run.y -= top;
        }
        Some(Self { area: Area { x: area.x + left, y: area.y + top, w: right - left, h: bottom - top }, color, runs: Rc::new(runs) })
    }
    fn bytes(&self) -> usize {
        self.runs.capacity() * size_of::<Run>() + self.runs.iter().map(|r| r.alpha.len()).sum::<usize>()
    }
    pub(super) fn intersects(&self, area: Area) -> bool {
        self.area.intersection(area).is_some()
    }
    // Iterate only over painted pixels in the requested part of the photo.
    fn visit(&self, clip: Area, mut f: impl FnMut(u32, u32, u8)) {
        let Some(clip) = self.area.intersection(clip) else { return };
        let from = self.runs.partition_point(|run| self.area.y + run.y < clip.y);
        for run in &self.runs[from..] {
            let y = self.area.y + run.y;
            if y >= clip.y + clip.h {
                break;
            }
            let x = self.area.x + run.x;
            let left = x.max(clip.x);
            let right = (x + run.alpha.len() as u32).min(clip.x + clip.w);
            for px in left..right {
                f(px, y, run.alpha[(px - x) as usize]);
            }
        }
    }
    fn paint(&self, patch: &mut Pixels, area: Area, eraser: Option<(Area, &[u8])>) {
        let pixels = patch.bgra.as_chunks_mut::<4>().0;
        self.visit(area, |x, y, alpha| {
            let i = area.index(x, y);
            let a = match eraser {
                None => u32::from(alpha),
                Some((bounds, mask)) => u32::from(fade(alpha, mask[bounds.index(x, y)])),
            };
            for (v, c) in pixels[i].iter_mut().zip(self.color) {
                *v = ((u32::from(c) * a + u32::from(*v) * (255 - a) + 127) / 255) as u8;
            }
        });
    }
    pub(super) fn rotate(&self, height: u32) -> Self {
        let a = self.area;
        let rotated = Area { x: height - a.y - a.h, y: a.x, w: a.h, h: a.w };
        let mut mask = vec![0; a.w as usize * a.h as usize];
        self.visit(a, |x, y, alpha| mask[rotated.index(height - y - 1, x)] = alpha);
        Self::pack(rotated, &mask, self.color).expect("rotation preserves nonempty ink")
    }
    pub(super) fn crop(&self, crop: Area) -> Option<Self> {
        let cut = self.area.intersection(crop)?;
        let mut mark = if (cut.w, cut.h) == (self.area.w, self.area.h) {
            self.clone()
        } else {
            let mut mask = vec![0; cut.w as usize * cut.h as usize];
            self.visit(cut, |x, y, alpha| mask[cut.index(x, y)] = alpha);
            Self::pack(cut, &mask, self.color)?
        };
        mark.area.x -= crop.x;
        mark.area.y -= crop.y;
        Some(mark)
    }
    fn erase(&self, area: Area, eraser: Option<&[u8]>) -> Option<Self> {
        let Some(cut) = self.area.intersection(area) else { return Some(self.clone()) };
        let mut updated = None;
        self.visit(cut, |x, y, alpha| {
            let next = eraser.map_or(0, |mask| fade(alpha, mask[area.index(x, y)]));
            if next != alpha {
                let mask = updated.get_or_insert_with(|| {
                    let mut data = vec![0; self.area.w as usize * self.area.h as usize];
                    self.visit(self.area, |x, y, value| data[self.area.index(x, y)] = value);
                    data
                });
                mask[self.area.index(x, y)] = next;
            }
        });
        match updated {
            Some(mask) => Self::pack(self.area, &mask, self.color),
            None => Some(self.clone()),
        }
    }
}

fn fade(alpha: u8, erase: u8) -> u8 {
    ((u32::from(alpha) * (255 - u32::from(erase)) + 127) / 255) as u8
}

impl Document {
    // Unchanged masks are shared. Charge history for changed masks in both
    // directions, including the masks retained only by the redo stack.
    pub(super) fn history_cost(&self, marks: &[Mark]) -> usize {
        let old: HashSet<_> = self.marks.iter().map(|m| Rc::as_ptr(&m.runs)).collect();
        let new: HashSet<_> = marks.iter().map(|m| Rc::as_ptr(&m.runs)).collect();
        let removed = self.marks.iter().filter(|m| !new.contains(&Rc::as_ptr(&m.runs)));
        let added = marks.iter().filter(|m| !old.contains(&Rc::as_ptr(&m.runs)));
        (marks.len() + self.marks.len()) * size_of::<Mark>() + removed.chain(added).map(Mark::bytes).sum::<usize>()
    }
    pub(super) fn recompose(&mut self, changed: Option<Area>) {
        if self.marks.is_empty() {
            self.composite = None;
            return;
        }
        if let (Some(area), Some(out)) = (changed, self.composite.as_mut()) {
            let mut patch = area.copy(&self.pixels);
            for mark in &self.marks {
                mark.paint(&mut patch, area, None);
            }
            for (row, source) in area.rows(out).zip(patch.bgra.chunks_exact(area.w as usize * 4)) {
                row.copy_from_slice(source);
            }
        } else {
            let mut out = self.pixels.clone();
            let area = Area { x: 0, y: 0, w: out.w, h: out.h };
            for mark in &self.marks {
                mark.paint(&mut out, area, None);
            }
            self.composite = Some(out);
        }
    }
    pub(super) fn paint_base(&mut self, area: Area, patch: Pixels) {
        // A mosaic or OCR edit becomes part of the photo. Remove any old
        // annotation pixels inside the patch so a move cannot unmask them.
        let marks = self.marks.iter().filter_map(|mark| mark.erase(area, None)).collect();
        self.commit(Change::Paint(area, patch), marks);
    }
    pub(in crate::photo) fn hit_test(&self, at: Point, tolerance: u32) -> Option<usize> {
        let t = tolerance.min(i32::MAX as u32) as i32;
        let area = Area::between(&self.pixels, (at.0.saturating_sub(t), at.1.saturating_sub(t)), (at.0.saturating_add(t), at.1.saturating_add(t)))?;
        let mut best = None;
        let mut distance = i64::from(t).pow(2) + 1;
        // Prefer exact hits, then the closest stroke. Ties go to the top.
        for (index, mark) in self.marks.iter().enumerate().rev() {
            mark.visit(area, |x, y, _| {
                let d = (i64::from(x) - i64::from(at.0)).pow(2) + (i64::from(y) - i64::from(at.1)).pow(2);
                if d < distance {
                    distance = d;
                    best = Some(index);
                }
            });
            if distance == 0 {
                break;
            }
        }
        best
    }
    pub(in crate::photo) fn object_bounds(&self, index: usize) -> Option<(i32, i32, u32, u32)> {
        let a = self.marks.get(index)?.area;
        Some((a.x as i32, a.y as i32, a.w, a.h))
    }
    fn moved(&self, index: usize, delta: Point) -> Option<(Area, Mark)> {
        let mut mark = self.marks.get(index)?.clone();
        let old = mark.area;
        mark.area.x = old.x.saturating_add_signed(delta.0).min(self.pixels.w - old.w);
        mark.area.y = old.y.saturating_add_signed(delta.1).min(self.pixels.h - old.h);
        ((mark.area.x, mark.area.y) != (old.x, old.y)).then(|| (old.union(mark.area), mark))
    }
    pub(in crate::photo) fn move_object(&mut self, index: usize, delta: Point) -> bool {
        let Some((area, mark)) = self.moved(index, delta) else { return false };
        let mut marks = self.marks.clone();
        marks[index] = mark;
        self.commit(Change::Ink(area), marks);
        true
    }
    pub(in crate::photo) fn preview_move(&self, index: usize, delta: Point) -> Option<(i32, i32, Pixels)> {
        let (area, moved) = self.moved(index, delta)?;
        let mut patch = area.copy(&self.pixels);
        for (i, mark) in self.marks.iter().enumerate() {
            let mark = if i == index { &moved } else { mark };
            mark.paint(&mut patch, area, None);
        }
        Some((area.x as i32, area.y as i32, patch))
    }
    fn eraser(&self, points: &[Point], width: u32) -> Option<(Area, Vec<u8>)> {
        let bounds = self.marks.iter().map(|m| m.area).reduce(Area::union)?;
        stroke(&self.pixels, Tool::Eraser, points, width.clamp(1, 1024) as f32, Some(bounds))
    }
    pub(in crate::photo) fn preview_erase(&self, points: &[Point], width: u32) -> Option<(i32, i32, Pixels)> {
        let (area, mask) = self.eraser(points, width)?;
        // A long drag over the empty parts of a 4K image must not upload the
        // whole photo for every move. Include all touched ink since mouse-down.
        let mut touched: Option<Area> = None;
        for mark in &self.marks {
            mark.visit(area, |x, y, alpha| {
                if fade(alpha, mask[area.index(x, y)]) != alpha {
                    let dot = Area { x, y, w: 1, h: 1 };
                    touched = Some(touched.map_or(dot, |r| r.union(dot)));
                }
            });
        }
        let touched = touched?;
        let mut patch = touched.copy(&self.pixels);
        for mark in &self.marks {
            mark.paint(&mut patch, touched, Some((area, &mask)));
        }
        Some((touched.x as i32, touched.y as i32, patch))
    }
    pub(super) fn erase(&mut self, points: &[Point], width: u32) -> bool {
        let Some((area, mask)) = self.eraser(points, width) else { return false };
        let marks: Vec<_> = self.marks.iter().filter_map(|m| m.erase(area, Some(&mask))).collect();
        if marks.len() == self.marks.len() && marks.iter().zip(&self.marks).all(|(a, b)| Rc::ptr_eq(&a.runs, &b.runs)) {
            return false;
        }
        self.commit(Change::Ink(area), marks);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photo::model::BREAK;

    fn image(w: u32, h: u32) -> Pixels {
        Pixels { w, h, bgra: vec![0; (w * h * 4) as usize] }
    }
    fn pixel(doc: &Document, x: usize, y: usize) -> [u8; 4] {
        doc.pixels().bgra.as_chunks::<4>().0[y * doc.pixels().w as usize + x]
    }
    fn check_preview(doc: &Document, (x, y, patch): (i32, i32, Pixels)) {
        let area = Area { x: x as u32, y: y as u32, w: patch.w, h: patch.h };
        assert_eq!(area.copy(doc.pixels()), patch);
    }
    #[test]
    fn moving_under_a_marker_leaves_the_marker_and_restores_the_photo() {
        let mut d = Document::new(image(22, 18));
        assert!(d.apply(Tool::Pen, &[(2, 4), (17, 4)], 0xff0000, 1, ""));
        assert!(d.apply(Tool::Marker, &[(7, 1), (7, 15)], 0x0000ff, 3, ""));
        assert_eq!(d.hit_test((7, 4), 0), Some(1));
        assert_eq!(d.hit_test((3, 4), 6), Some(0));
        assert_eq!(d.hit_test((3, 2), 1), None);
        assert_eq!(d.hit_test((3, 2), 2), Some(0));
        assert_eq!(pixel(&d, 7, 4), [96, 0, 159, 255]);
        let before = d.pixels().clone();
        d.mark_saved();
        let preview = d.preview_move(0, (0, 5)).unwrap();
        assert_eq!(d.pixels(), &before);
        assert!(!d.dirty());
        assert!(d.move_object(0, (0, 5)));
        check_preview(&d, preview);
        assert_eq!(pixel(&d, 2, 4), [0; 4]);
        assert_eq!(pixel(&d, 7, 4), [96, 0, 0, 96]);
        assert_eq!(pixel(&d, 7, 9), [96, 0, 159, 255]);
        d.undo();
        assert_eq!(d.pixels(), &before);
        assert!(!d.dirty());
        d.redo();
        assert!(d.dirty());
        assert_eq!(d.object_bounds(0), Some((2, 9, 16, 1)));
        assert!(d.move_object(0, (i32::MAX, i32::MIN)));
        assert_eq!(d.object_bounds(0), Some((6, 0, 16, 1)));
        assert!(!d.move_object(0, (1, -1)));
        assert!(!d.move_object(2, (1, 1)));
    }
    #[test]
    fn eraser_is_local_and_undoable_and_gaps_do_not_connect() {
        let mut d = Document::new(image(36, 16));
        assert!(!d.apply(Tool::Eraser, &[(6, 5)], 0, 4, ""));
        let split = [(1, 5), (9, 5), BREAK, (21, 5), BREAK, (29, 5), (33, 5)];
        assert!(d.apply(Tool::Marker, &split, 0x00ff00, 1, ""));
        assert_eq!(pixel(&d, 13, 5), [0; 4]);
        assert_eq!(pixel(&d, 21, 5), [0, 96, 0, 96]);
        let original = d.pixels().clone();
        let points = [(5, 5), BREAK, (30, 5)];
        let preview = d.preview_erase(&points, 3).unwrap();
        assert_eq!(d.pixels(), &original);
        assert!(d.apply(Tool::Eraser, &points, 0, 3, ""));
        check_preview(&d, preview);
        assert_eq!(pixel(&d, 5, 5), [0; 4]);
        assert_eq!(pixel(&d, 30, 5), [0; 4]);
        assert_eq!(pixel(&d, 21, 5), [0, 96, 0, 96]);
        assert_eq!(d.hit_test((5, 5), 0), None);
        d.undo();
        assert_eq!(d.pixels(), &original);
        d.redo();
        assert!(d.move_object(0, (0, 4)));
        assert_eq!(pixel(&d, 5, 9), [0; 4]);
        assert_eq!(pixel(&d, 21, 9), [0, 96, 0, 96]);
        assert!(d.apply(Tool::Eraser, &[(0, 9), (35, 9)], 0, 4, ""));
        assert_eq!(d.pixels(), &image(36, 16));
        assert!(d.object_bounds(0).is_none());
        d.undo();
        assert_eq!(d.hit_test((21, 9), 0), Some(0));
    }
    #[test]
    fn raster_edits_are_not_revealed_when_annotations_move_or_disappear() {
        let mut src = image(26, 12);
        for (i, px) in src.bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *px = [(i % 256) as u8, 0, 0, 255];
        }
        let mut d = Document::new(src.clone());
        assert!(d.apply(Tool::Pen, &[(1, 4), (23, 4)], 0xff0000, 1, ""));
        assert!(d.apply(Tool::Mosaic, &[(2, 2), (9, 9)], 0, 4, ""));
        d.replace_patch(16, 4, Pixels { w: 2, h: 1, bgra: vec![255; 8] });
        let blurred = pixel(&d, 4, 4);
        assert_eq!(blurred, pixel(&d, 5, 5));
        assert_eq!(d.hit_test((4, 4), 0), None);
        assert!(d.move_object(0, (0, 6)));
        assert_eq!(pixel(&d, 4, 4), blurred);
        assert_eq!(pixel(&d, 16, 4), [255; 4]);
        assert_eq!(d.hit_test((16, 10), 0), None);
        assert!(d.apply(Tool::Pen, &[(0, 4), (25, 4)], 0x00ff00, 4, ""));
        assert!(d.apply(Tool::Eraser, &[(0, 4), (25, 4)], 0, 12, ""));
        assert_eq!(pixel(&d, 4, 4), blurred);
        assert_eq!(pixel(&d, 16, 4), [255; 4]);
        while d.can_undo() {
            d.undo();
        }
        assert_eq!(d.pixels(), &src);
    }
    #[test]
    fn cropped_and_rotated_strokes_stay_editable() {
        let mut d = Document::new(image(30, 24));
        assert!(d.apply(Tool::Pen, &[(0, 9), (25, 9)], 0xffffff, 1, ""));
        assert!(d.apply(Tool::Crop, &[(4, 5), (17, 19)], 0, 1, ""));
        assert_eq!(d.object_bounds(0), Some((0, 4, 14, 1)));
        d.rotate();
        assert_eq!(d.object_bounds(0), Some((10, 0, 1, 14)));
        assert!(d.move_object(0, (-3, 0)));
        assert_eq!(pixel(&d, 10, 0), [0; 4]);
        assert_eq!(pixel(&d, 7, 13), [255; 4]);
        d.undo();
        d.undo();
        d.undo();
        assert_eq!(d.object_bounds(0), Some((0, 9, 26, 1)));
    }
    #[test]
    fn long_drag_previews_only_the_ink_it_touches() {
        let mut d = Document::new(image(720, 400));
        assert!(d.apply(Tool::Pen, &[(2, 2), (2, 3)], 0xff0000, 1, ""));
        assert!(d.apply(Tool::Pen, &[(692, 3)], 0xff0000, 1, ""));
        let points = [(0, 0), (399, 399), (718, 399)];
        let preview = d.preview_erase(&points, 8).unwrap();
        assert_eq!((preview.0, preview.1, preview.2.w, preview.2.h), (2, 2, 1, 2));
        assert!(d.apply(Tool::Eraser, &points, 0, 8, ""));
        check_preview(&d, preview);
        assert!(d.preview_erase(&points, 8).is_none());
        assert_eq!(d.hit_test((692, 3), 0), Some(0));
    }
    #[test]
    fn labels_and_vector_shapes_can_be_picked_and_moved() {
        for tool in [Tool::Text, Tool::Arrow, Tool::Rect, Tool::Ellipse] {
            let mut d = Document::new(image(240, 160));
            assert!(d.apply(tool, &[(30, 17), (175, 100)], 0xa0a0a0, 6, "Opal"));
            let (x, y, w, h) = d.object_bounds(0).unwrap();
            let i = d.pixels().bgra.as_chunks::<4>().0.iter().position(|px| px[3] > 0).unwrap() as i32;
            let point = (i % 240, i / 240);
            assert_eq!(d.hit_test(point, 0), Some(0));
            assert!(d.move_object(0, (7, 8)));
            assert_eq!(d.object_bounds(0), Some((x + 7, y + 8, w, h)));
            assert_eq!(d.hit_test((point.0 + 7, point.1 + 8), 0), Some(0));
        }
    }
}
