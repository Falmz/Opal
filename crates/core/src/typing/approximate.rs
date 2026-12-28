//! Bounded secondary search for two slips in a single unknown word.
//! Uses a cheap letter mask before scoring candidates with a keyboard-weighted
//! edit distance. Keeps a gap between first and second to avoid guessing.
use super::spelling::nearby;
use super::{Lexicon, Typing};

#[derive(Debug)]
pub(super) struct Entry {
    word: &'static str,
    mask: u64,
    freq: f32,
    len: u8,
}

fn mask(word: &str) -> u64 {
    word.chars().fold(0, |m, c| m | 1 << (c as usize % 64))
}

impl Entry {
    pub(super) fn new(word: &'static str, freq: f32) -> Self {
        Self { word, mask: mask(word), freq, len: word.chars().count() as u8 }
    }
}

fn distance(a: &[char], b: &[char]) -> u16 {
    let mut old = [0u16; 22];
    let mut prev = std::array::from_fn::<_, 22, _>(|i| i as u16 * 10);
    let mut row = [0u16; 22];
    for (i, &ca) in a.iter().enumerate() {
        row[0] = (i + 1) as u16 * 10;
        let mut min = 1000;
        for (j, &cb) in b.iter().enumerate() {
            let sub = if ca == cb {
                0
            } else if matches!((ca, cb), ('е', 'ё') | ('ё', 'е')) {
                1
            } else if nearby(ca, cb) {
                7
            } else {
                12
            };
            let mut v = (prev[j] + sub).min(prev[j + 1] + 10).min(row[j] + 10);
            if i > 0 && j > 0 && a[i - 1] == cb && b[j - 1] == ca {
                v = v.min(old[j - 1] + 7)
            }
            row[j + 1] = v;
            min = min.min(v);
        }
        if min > 29 {
            return min;
        }
        old = prev;
        prev = row;
    }
    prev[b.len()]
}

impl Lexicon {
    pub(super) fn approximate(&self, word: &str, cfg: &Typing) -> Option<&'static str> {
        let n = word.chars().count();
        if !(5..=17).contains(&n) || cfg.sensitivity < 30 || word.chars().any(|c| !super::letter(c)) {
            return None;
        }
        let a: Vec<_> = word.chars().collect();
        if a.windows(3).any(|w| w[0] == w[1] && w[1] == w[2]) {
            return None;
        }
        let mut best = ("", f32::MIN);
        let mut second = f32::MIN;
        let bits = mask(word);
        let mut count = 0;
        let bucket = &self.search[usize::from(word.is_ascii())];
        for entry in bucket {
            if (entry.len as usize).abs_diff(n) > 2 || (entry.mask ^ bits).count_ones() > 4 {
                continue;
            }
            if (entry.mask & bits).count_ones() < 3 || (entry.mask & !bits).count_ones() > 2 || (bits & !entry.mask).count_ones() > 2 {
                continue;
            }
            let mut buf = [' '; 20];
            for (i, c) in entry.word.chars().enumerate() {
                buf[i] = c
            }
            let b = &buf[..entry.len as usize];
            if n > 6 && !a.windows(2).any(|p| b.windows(2).any(|v| v == p)) {
                continue;
            }
            count += 1;
            if count > 650 {
                break;
            }
            let d = distance(&a, b);
            if d > if n >= 9 { 27 } else { 20 } {
                continue;
            }
            let score = entry.freq.sqrt() * 5.0 + u8::from(a.first() == b.first()) as f32 * 1.3 + u8::from(a.last() == b.last()) as f32 - d as f32;
            if score > best.1 {
                second = best.1;
                best = (entry.word, score)
            } else if score > second {
                second = score
            }
        }
        let limit = match n {
            5 => -9.8,
            6 => -13.0,
            7..=8 => -15.2,
            _ => -18.0,
        } - (cfg.sensitivity as f32 - 50.) * 0.04;
        (best.1 > limit && best.1 - second > if cfg.sensitivity > 65 { 1.4 } else { 2.6 }).then_some(best.0)
    }
}
