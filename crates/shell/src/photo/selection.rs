//! Selection is independent of the zoom and of the pixels being edited.
use smooth_core::{rect, Rect};
use smooth_platform::screen::TextWord;
use std::ops::Range;

#[derive(Clone, Copy)]
struct Hit {
    index: usize,
    // Windows gives us word boxes. Treat each Unicode scalar as an equal
    // fraction of its box, independently of its UTF-8 byte length.
    offset: f32,
    inside: bool,
}

fn hit(words: &[TextWord], (x, y): (f32, f32)) -> Option<Hit> {
    // Prefer the current line even in the margin beyond a short last word.
    let distance = |v: f32, start: f32, size: f32| (start - v).max(v - (start + size)).max(0.);
    let at = |index: usize, inside| {
        let w = &words[index];
        let offset = ((x - w.x) / w.w.max(f32::EPSILON)).clamp(0., 1.) * w.text.chars().count() as f32;
        Hit { index, offset, inside }
    };
    let mut nearest = None;
    let mut best = (f32::INFINITY, f32::INFINITY);
    let mut row_start = 0;
    while row_start < words.len() {
        let mut row_end = row_start + 1;
        while row_end < words.len() && words[row_end].separator != "\r\n" {
            row_end += 1;
        }
        let row = &words[row_start..row_end];
        let dy = row.iter().map(|w| distance(y, w.y, w.h)).fold(f32::INFINITY, f32::min);
        for (i, w) in row.iter().enumerate() {
            if rect(w.x, w.y, w.w, w.h).contains(x, y) {
                return Some(at(row_start + i, true));
            }
            let score = (dy, distance(x, w.x, w.w));
            if score < best {
                nearest = Some(row_start + i);
                best = score;
            }
        }
        row_start = row_end;
    }
    nearest.map(|index| at(index, false))
}

// (word index, character boundary). The upper endpoint is exclusive.
type Edge = (usize, usize);

#[derive(Default)]
pub(super) struct Selection {
    anchor: Option<Hit>,
    span: Option<(Edge, Edge)>,
}

impl Selection {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn edges(&self) -> Option<(Edge, Edge)> {
        self.span
    }
    pub(super) fn active(&self) -> bool {
        self.span.is_some()
    }

    pub(super) fn select_all(&mut self, words: &[TextWord]) {
        self.anchor = None;
        self.span = words.last().map(|w| ((0, 0), (words.len() - 1, w.text.chars().count())));
    }

    pub(super) fn start(&mut self, words: &[TextWord], pos: (f32, f32)) {
        self.anchor = hit(words, pos);
        self.span = self.anchor.filter(|p| p.inside).map(|p| ((p.index, 0), (p.index, words[p.index].text.chars().count())));
    }

    pub(super) fn extend(&mut self, words: &[TextWord], pos: (f32, f32)) {
        let (Some(mut a), Some(mut b)) = (self.anchor, hit(words, pos)) else { return };
        if a.index >= words.len() {
            self.clear();
            return;
        }
        if a.index == b.index && (a.offset - b.offset).abs() < 0.2 {
            // A click (including a little jitter) selects the whole word.
            self.span = a.inside.then(|| ((a.index, 0), (a.index, words[a.index].text.chars().count())));
            return;
        }
        if (a.index, a.offset) > (b.index, b.offset) {
            std::mem::swap(&mut a, &mut b);
        }
        let mut first = (a.index, a.offset.floor() as usize);
        let mut last = (b.index, b.offset.ceil() as usize);
        // Whitespace at either end must not introduce a leading or trailing separator.
        if first.1 >= words[a.index].text.chars().count() {
            first = (a.index + 1, 0);
        }
        if last.1 == 0 && b.index > 0 {
            last = (b.index - 1, words[b.index - 1].text.chars().count());
        }
        self.span = (first < last).then_some((first, last));
    }

    fn range(&self, index: usize, count: usize) -> Option<Range<usize>> {
        let (a, b) = self.span?;
        if index < a.0 || index > b.0 {
            return None;
        }
        let start = if index == a.0 { a.1 } else { 0 };
        let end = if index == b.0 { b.1.min(count) } else { count };
        (start < end).then_some(start..end)
    }

    pub(super) fn text(&self, words: &[TextWord]) -> String {
        let Some((a, b)) = self.span else { return String::new() };
        let mut s = String::new();
        for (i, w) in words.iter().enumerate().take(b.0 + 1).skip(a.0) {
            if let Some(range) = self.range(i, w.text.chars().count()) {
                if !s.is_empty() {
                    s.push_str(w.separator);
                }
                s.extend(w.text.chars().skip(range.start).take(range.len()));
            }
        }
        s
    }

    pub(super) fn highlight(&self, index: usize, word: &TextWord) -> Option<Rect> {
        let count = word.text.chars().count();
        let range = self.range(index, count)?;
        let step = word.w / count as f32;
        Some(rect(word.x + step * range.start as f32, word.y, step * range.len() as f32, word.h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> [TextWord; 4] {
        let word = |text: &str, x, y, separator| TextWord { text: text.into(), x, y, w: text.chars().count() as f32 * 10., h: 12., separator };
        [word("Файл", 10., 0., ""), word("Opal", 60., 0., " "), word("открыт", 10., 20., "\r\n"), word("!", 70., 20., "")]
    }

    #[test]
    fn click_a_word_or_clear_in_the_margin() {
        let words = sample();
        let mut s = Selection::default();
        s.start(&words, (35., 6.));
        s.extend(&words, (35., 6.));
        assert_eq!(s.text(&words), "Файл");
        assert_eq!(s.highlight(0, &words[0]), Some(rect(10., 0., 40., 12.)));
        assert_eq!(s.highlight(1, &words[1]), None);
        s.start(&words, (55., 6.));
        assert!(!s.active());
        s.extend(&words, (95., 6.));
        assert_eq!(s.text(&words), "Opal");
        s.start(&words, (70., 25.));
        assert_eq!(s.text(&words), "!");
    }

    #[test]
    fn forward_and_reverse_drag_share_text_and_geometry() {
        let words = sample();
        let (a, b) = ((25., 6.), (35., 25.));
        for (from, to) in [(a, b), (b, a)] {
            let mut s = Selection::default();
            s.start(&words, from);
            s.extend(&words, to);
            assert_eq!(s.text(&words), "айл Opal\r\nотк");
            assert_eq!(s.highlight(0, &words[0]), Some(rect(20., 0., 30., 12.)));
            assert_eq!(s.highlight(2, &words[2]), Some(rect(10., 20., 30., 12.)));
            assert_eq!(s.highlight(3, &words[3]), None);
        }
    }

    #[test]
    fn partial_word_and_select_all_preserve_unicode_and_punctuation() {
        let words = sample();
        let mut s = Selection::default();
        s.start(&words, (25., 21.));
        s.extend(&words, (43., 28.));
        assert_eq!(s.text(&words), "ткр");
        s.select_all(&words);
        assert_eq!(s.text(&words), "Файл Opal\r\nоткрыт!");
        s.clear();
        assert!(s.text(&words).is_empty());
        s.select_all(&[]);
        assert!(!s.active());
    }
}
