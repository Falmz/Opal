//! Replace text in image coordinates. Only the patch under the edited lines
//! and any displaced words enters the document's undo stack.
mod inline;
use super::{
    restore::{self, Ink},
    selection::Selection,
    typeface::{Glyphs, Typeface},
    Editor, Tool,
};
use smooth_compose::{Bitmap, Painter};
use smooth_core::{color::rgb, i18n::tr, rect, Rect};
use smooth_platform::{
    image::Pixels,
    screen::{words_text, TextWord},
};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Style {
    Prev,
    Next,
    Smaller,
    Larger,
    Bold,
    Italic,
    Reset,
}
struct Line {
    old: String,
    word_offsets: Vec<usize>,
    original: Vec<Ink>,
    suffix: Vec<Ink>,
    face: Typeface,
    matched: Typeface,
    color: [u8; 3],
    x: i32,
    baseline: i32,
    edge_scale: f32,
    right: u32,
    stop: u32,
    ceiling: u32,
    floor: u32,
}

pub(super) struct Edit {
    pub value: String,
    pub original: String,
    inline: inline::Inline,
    pub error: Option<&'static str>,
    pub patch: Option<Patch>,
    lines: Vec<Line>,
    before: String,
    after: String,
}

pub(super) struct Patch {
    pub x: u32,
    pub y: u32,
    pub pixels: Pixels,
    bitmap: Option<Rc<Bitmap>>,
}

fn sample(src: &Pixels, words: &[TextWord], index: usize) -> Option<Ink> {
    let w = &words[index];
    let pad = (w.h * 0.16).clamp(2., 4.);
    let mut left = w.x - pad;
    let mut right = w.x + w.w + pad;
    if index > 0 && w.separator != "\r\n" {
        let prev = &words[index - 1];
        left = left.max(((w.x + prev.x + prev.w) * 0.5).round().min(w.x));
    }
    if let Some(next) = words.get(index + 1).filter(|n| n.separator != "\r\n") {
        right = right.min(((w.x + w.w + next.x) * 0.5).round().max(w.x + w.w));
    }
    let x = left.floor().max(0.);
    let y = (w.y - pad).floor().max(0.);
    let bounds = rect(x, y, right.ceil().min(src.w as f32) - x, (w.y + w.h + pad).ceil().min(src.h as f32) - y);
    restore::analyse(src, bounds)
}

// Small words and punctuation alone do not carry much evidence of the
// font. Compare the match against nearby text of similar size and colour.
fn match_font(src: &Pixels, words: &[TextWord], index: usize, ink: &Ink) -> Option<Typeface> {
    let word = &words[index];
    let face = Typeface::estimate(&word.text, &ink.alpha, ink.w, ink.h)?;
    let own = |f: Typeface| f.error(&word.text, &ink.alpha, ink.w, ink.h);
    let primary = own(face);
    let short = word.text.chars().count() < 3;
    if primary < 0.015 && !short {
        return Some(face);
    }
    let left = words[..=index].iter().rposition(|w| w.separator == "\r\n").unwrap_or(0);
    let mut others =
        (left..words.len()).take_while(|&i| i <= index || words[i].separator != "\r\n").filter(|&i| i != index && words[i].text.chars().count() >= 3 && index.abs_diff(i) <= 4).collect::<Vec<_>>();
    others.sort_by_key(|&i| index.abs_diff(i));
    let mut examples = Vec::new();
    for i in others.into_iter().take(2) {
        let Some(other) = sample(src, words, i) else { continue };
        if other.color.iter().zip(ink.color).any(|(&a, b)| a.abs_diff(b) > 20) || other.h > ink.h * 2 + 4 || ink.h > other.h * 2 + 4 {
            continue;
        }
        let t = &words[i].text;
        let Some(ty) = Typeface::estimate(t, &other.alpha, other.w, other.h) else {
            continue;
        };
        if ty.size.abs_diff(face.size) > 4 && !short {
            continue;
        }
        let reference = ty.error(t, &other.alpha, other.w, other.h);
        // A heading, link or bold emphasis can share its neighbour's colour.
        // Ignore neighbours whose outlines do not suit the selected word.
        if !short && own(ty) > primary + 0.12 && face.error(t, &other.alpha, other.w, other.h) > reference + 0.12 {
            continue;
        }
        examples.push((ty, t, other, reference));
    }
    if examples.is_empty() {
        return Some(face);
    }
    // Hinting can make two sizes look identical for just one word. Compare
    // neighbouring sizes on the whole group, bounding mixed-style influence.
    let mut candidates = Vec::new();
    for f in std::iter::once(face).chain(examples.iter().map(|x| x.0)) {
        for offset in [0, -1, 1] {
            let size = f.size.saturating_add_signed(offset);
            if (4..=512).contains(&size) {
                let mut candidate = f;
                candidate.size = size;
                if !candidates.contains(&candidate) {
                    candidates.push(candidate);
                }
            }
        }
    }
    let mut best = face;
    let mut best_loss = f32::INFINITY;
    for candidate in candidates {
        let loss = own(candidate);
        if !short && loss > primary + 0.08 {
            continue;
        }
        let mut cost = loss * if short { 0.35 } else { 1.5 };
        for (_, text, c, reference) in &examples {
            cost += (candidate.error(text, &c.alpha, c.w, c.h) - reference).min(0.12);
        }
        if cost < best_loss {
            best_loss = cost;
            best = candidate;
        }
    }
    Some(best)
}

impl Line {
    fn new(src: &Pixels, words: &[TextWord], start: usize, end: usize) -> Option<Self> {
        let original = (start..end).map(|i| sample(src, words, i)).collect::<Option<Vec<_>>>()?;
        let best = (start..end).max_by_key(|&i| words[i].text.chars().filter(|c| c.is_alphabetic()).count())?;
        let ink = &original[best - start];
        let face = match_font(src, words, best, ink)?;
        let reference = face.render(&words[best].text)?;
        let (dx, dy, edge_scale) = reference.calibrate(&ink.alpha, ink.w, ink.h);
        let x = if best == start {
            ink.x as i32 - reference.left + dx
        } else {
            let first = face.render(&words[start].text)?;
            let ink = &original[0];
            ink.x as i32 - first.left + first.calibrate(&ink.alpha, ink.w, ink.h).0
        };
        let baseline = ink.y as i32 - reference.top + dy;
        let color = ink.color;
        let last = original.last()?;
        let right = last.x + last.w;
        // Only a contiguous run of neighbouring words may be moved. Preserve
        // columns, adjacent controls and any region we cannot reconstruct.
        let mut stop = src.w;
        let mut suffix = Vec::new();
        for i in end..words.len() {
            let w = &words[i];
            if w.separator == "\r\n" {
                break;
            }
            let prev = &words[i - 1];
            let room = w.x - prev.x - prev.w;
            if room <= prev.h.max(w.h) * 1.35 {
                if let Some(next) = sample(src, words, i) {
                    suffix.push(next);
                    continue;
                }
            }
            stop = (w.x - 1.).max(0.) as u32;
            break;
        }
        // Do not let a taller replacement overwrite another recognised line.
        let line_start = words[..=start].iter().rposition(|w| w.separator == "\r\n").unwrap_or(0);
        let line_end = words.iter().enumerate().skip(end).find(|(_, w)| w.separator == "\r\n").map_or(words.len(), |(i, _)| i);
        let mut ceiling = 0;
        let mut floor = src.h;
        for (i, w) in words.iter().enumerate() {
            if w.x + w.w <= original[0].x as f32 || w.x >= stop as f32 {
                continue;
            }
            if i < line_start {
                ceiling = ceiling.max((w.y + w.h).floor() as u32);
            }
            if i >= line_end {
                floor = floor.min(w.y.ceil() as u32);
            }
        }
        ceiling = ceiling.min(original.iter().map(|i| i.y).min()?);
        floor = floor.max(original.iter().map(|i| i.y + i.h).max()?);
        let mut offset = 0;
        let mut word_offsets = Vec::new();
        for (i, word) in words[start..end].iter().enumerate() {
            if i > 0 {
                offset += word.separator.encode_utf16().count();
            }
            word_offsets.push(offset);
            offset += word.text.encode_utf16().count();
        }
        Some(Self { old: words_text(&words[start..end]), word_offsets, original, suffix, face, matched: face, color, x, baseline, edge_scale, right, stop, ceiling, floor })
    }
}

struct Placement {
    x: u32,
    y: u32,
    glyphs: Option<Glyphs>,
    shift: u32,
}

impl Line {
    fn place(&self, src: &Pixels, text: &str) -> Result<Placement, &'static str> {
        if text.trim().is_empty() {
            return Ok(Placement { x: 0, y: 0, glyphs: None, shift: 0 });
        }
        let fail = tr("The text does not fit. Shorten it or select more words.");
        let mut g = self.face.render(text).ok_or(fail)?;
        g.adjust_edges(self.edge_scale);
        let x = (self.x + g.left).max(0) as u32;
        let y = (self.baseline + g.top).max(0) as u32;
        let right = x + g.w;
        let pen = (self.x + g.advance).max(0) as u32;
        let shift = self.suffix.first().map_or(0, |i| right.saturating_sub(self.right).max(pen.saturating_sub(i.x)));
        let end = self.suffix.last().map_or(right, |i| (i.x + i.w + shift).max(right));
        if end > self.stop || end > src.w || y + g.h > src.h || y < self.ceiling || y + g.h > self.floor {
            return Err(fail);
        }
        Ok(Placement { x, y, glyphs: Some(g), shift })
    }
}

impl Patch {
    fn blend(&mut self, x: u32, y: u32, w: u32, alpha: &[u8], bgr: [u8; 3]) {
        let stride = self.pixels.w as usize * 4;
        let offset = (y - self.y) as usize * stride + (x - self.x) as usize * 4;
        for (row, mask) in self.pixels.bgra[offset..].chunks_mut(stride).zip(alpha.chunks_exact(w as usize)) {
            for (px, &a) in row.as_chunks_mut::<4>().0.iter_mut().zip(mask) {
                if a == 0 {
                    continue;
                }
                for (v, src) in px.iter_mut().zip([bgr[0], bgr[1], bgr[2], 255]) {
                    *v = ((u32::from(src) * u32::from(a) + u32::from(*v) * u32::from(255 - a) + 127) / 255) as u8;
                }
            }
        }
    }
}

impl Edit {
    pub(super) fn new(src: &Pixels, words: &[TextWord], selection: &Selection) -> Option<Self> {
        let ((a, skip), (b, take)) = selection.edges()?;
        let mut lines = Vec::new();
        let mut start = a;
        for end in a + 1..=b + 1 {
            if end == b + 1 || words[end].separator == "\r\n" {
                lines.push(Line::new(src, words, start, end)?);
                start = end;
            }
        }
        let original = selection.text(words);
        let before = words[a].text.chars().take(skip).collect();
        let after = words[b].text.chars().skip(take).collect();
        let mut edit = Self { value: original.clone(), inline: inline::Inline::default(), original, lines, before, after, error: None, patch: None };
        edit.select(0, edit.original.encode_utf16().count());
        edit.layout_text();
        Some(edit)
    }
    pub(super) fn current(&self) -> (Typeface, [u8; 3]) {
        (self.lines[0].face, self.lines[0].color)
    }
    pub(super) fn adjust(&mut self, src: &Pixels, change: Style) {
        use super::typeface::FAMILIES;
        let first = self.lines[0].face;
        let index = FAMILIES.iter().position(|&f| f == first.family).unwrap_or_default();
        for line in &mut self.lines {
            let f = &mut line.face;
            match change {
                Style::Prev => f.family = FAMILIES[(index + FAMILIES.len() - 1) % FAMILIES.len()],
                Style::Next => f.family = FAMILIES[(index + 1) % FAMILIES.len()],
                Style::Smaller => f.size = f.size.saturating_sub(1).max(4),
                Style::Larger => f.size = (f.size + 1).min(512),
                Style::Bold => f.weight = if first.weight >= 600 { 400 } else { 700 },
                Style::Italic => f.italic = !first.italic,
                Style::Reset => *f = line.matched,
            }
        }
        self.rebuild(src);
    }
    pub(super) fn style(&self) -> String {
        let line = &self.lines[0];
        let f = &line.face;
        let [b, g, r] = line.color;
        format!("{}{}{}  ·  {} px  ·  #{r:02X}{g:02X}{b:02X}", f.family, if f.weight >= 600 { " Bold" } else { "" }, if f.italic { " Italic" } else { "" }, f.size)
    }
    pub(super) fn multiline(&self) -> bool {
        self.lines.len() > 1
    }
    pub(super) fn update(&mut self, src: &Pixels, value: String) {
        if self.value == value {
            return;
        }
        let end = value.encode_utf16().count();
        self.select(end, end);
        self.value = value;
        self.rebuild(src);
    }
    fn rebuild(&mut self, src: &Pixels) {
        self.error = None;
        self.patch = None;
        if self.value != self.original || self.lines.iter().any(|l| l.face != l.matched) {
            match self.compose(src) {
                Ok(patch) => self.patch = patch,
                Err(msg) => self.error = Some(msg),
            }
        }
        self.layout_text();
    }
    fn compose(&self, src: &Pixels) -> Result<Option<Patch>, &'static str> {
        let normalized = self.value.replace("\r\n", "\n");
        let mut rows: Vec<_> = normalized.split('\n').map(str::to_owned).collect();
        if rows.len() > self.lines.len() {
            return Err(tr("Use at most as many lines as the selection."));
        }
        rows.resize(self.lines.len(), String::new());
        rows[0].insert_str(0, &self.before);
        rows.last_mut().unwrap().push_str(&self.after);
        let (mut x, mut y, mut right, mut bottom) = (src.w, src.h, 0, 0);
        let mut include = |left: u32, top: u32, w: u32, h: u32| {
            x = x.min(left);
            y = y.min(top);
            right = right.max(left + w);
            bottom = bottom.max(top + h);
        };
        let mut changes = Vec::new();
        for (line, text) in self.lines.iter().zip(rows) {
            if text == line.old && line.face == line.matched {
                continue;
            }
            let place = line.place(src, &text)?;
            for i in &line.original {
                include(i.x, i.y, i.w, i.h);
            }
            if place.shift > 0 {
                for i in &line.suffix {
                    include(i.x, i.y, i.w + place.shift, i.h);
                }
            }
            if let Some(g) = &place.glyphs {
                include(place.x, place.y, g.w, g.h);
            }
            changes.push((line, place));
        }
        if changes.is_empty() {
            return Ok(None);
        }
        let (w, h) = (right - x, bottom - y);
        let mut bgra = Vec::with_capacity(w as usize * h as usize * 4);
        for row in y..bottom {
            let start = (row as usize * src.w as usize + x as usize) * 4;
            bgra.extend_from_slice(&src.bgra[start..start + w as usize * 4]);
        }
        let mut patch = Patch { x, y, pixels: Pixels { w, h, bgra }, bitmap: None };
        for (line, p) in &changes {
            for i in &line.original {
                i.erase(&mut patch.pixels, (x, y));
            }
            if p.shift > 0 {
                for i in &line.suffix {
                    i.erase(&mut patch.pixels, (x, y));
                }
            }
        }
        for (line, p) in changes {
            if p.shift > 0 {
                for i in &line.suffix {
                    patch.blend(i.x + p.shift, i.y, i.w, &i.alpha, i.color);
                }
            }
            if let Some(g) = p.glyphs {
                patch.blend(p.x, p.y, g.w, &g.alpha, line.color);
            }
        }
        Ok(Some(patch))
    }
}

impl Editor {
    pub(super) fn start_edit(&mut self) -> bool {
        if self.tool != Tool::SelectText || !self.reading.selection.active() {
            return false;
        }
        self.edit = Edit::new(self.doc.pixels(), &self.reading.words, &self.reading.selection);
        if self.edit.is_none() {
            self.notice = Some(tr("Could not match this text. Try a shorter selection."));
            return false;
        }
        self.keyboard = None;
        self.hover = None;
        self.notice = None;
        true
    }
    pub(super) fn commit_edit(&mut self) -> bool {
        if self.edit.as_ref().is_some_and(|e| e.error.is_some()) {
            return false;
        }
        if let Some(patch) = self.edit.take().and_then(|e| e.patch) {
            self.doc.replace_patch(patch.x, patch.y, patch.pixels);
            self.changed();
        }
        true
    }
    pub(super) fn draw_edit(&mut self, p: &Painter, frame: Rect) {
        let Some(edit) = &mut self.edit else { return };
        let k = frame.w / self.doc.pixels().w as f32;
        if let Some(patch) = &mut edit.patch {
            let src = &patch.pixels;
            let target = rect(frame.x + patch.x as f32 * k, frame.y + patch.y as f32 * k, src.w as f32 * k, src.h as f32 * k);
            let b = patch.bitmap.get_or_insert_with(|| {
                let factor = (6144.0 / src.w.max(src.h) as f32).min(1.);
                let px = if factor < 1. { src.shrink((src.w as f32 * factor).max(1.) as u32, (src.h as f32 * factor).max(1.) as u32) } else { src.clone() };
                Bitmap::new(px.w, px.h, px.bgra)
            });
            if self.transparent {
                p.fill(target, 0., rgb(0xededf0));
            }
            p.image(b, target, 0., 1.);
        }
        edit.draw_inline(p, frame, k);
    }
}
