//! Weighted edits with a language prior and bounded keyboard search.
use super::context::{self, Context};
use super::spelling::nearby;
use super::Typing;
use std::sync::OnceLock;

struct Entry {
    mask: u64,
    id: u32,
    len: u8,
}

fn mask(word: &str) -> u64 {
    word.chars().fold(0, |m, c| m | 1u64 << (c as usize % 64))
}

fn entries(en: bool) -> &'static [Entry] {
    static SEARCH: [OnceLock<Vec<Entry>>; 2] = [OnceLock::new(), OnceLock::new()];
    SEARCH[en as usize].get_or_init(|| {
        let mut v: Vec<_> = context::words(en)
            .iter()
            .enumerate()
            .filter_map(|(i, w)| {
                let len = w.text.chars().count();
                ((2..=20).contains(&len) && (w.count > 1 || (w.rank > 0 && w.rank <= 65000))).then(|| Entry { mask: mask(w.text), id: i as u32, len: len as u8 })
            })
            .collect();
        v.sort_unstable_by_key(|e| (e.len, e.id));
        v
    })
}

fn substitutions(a: char, b: char) -> u16 {
    if a == b {
        0
    } else if matches!((a, b), ('ё', 'е') | ('е', 'ё')) {
        1
    } else if nearby(a, b) {
        8
    } else {
        15
    }
}

fn pair_cost(a: char, b: char) -> u16 {
    static COST: OnceLock<[[u16; 64]; 64]> = OnceLock::new();
    let table = COST.get_or_init(|| {
        let mut table = [[15; 64]; 64];
        for lang in ["abcdefghijklmnopqrstuvwxyz", "абвгдеёжзийклмнопрстуфхцчшщъыьэюя"] {
            for source in lang.chars() {
                for target in lang.chars() {
                    table[index(source)][index(target)] = substitutions(source, target);
                }
            }
        }
        table
    });
    table[index(a)][index(b)]
}
fn index(c: char) -> usize {
    match c {
        'a'..='z' => c as usize - 'a' as usize,
        'ё' => 58,
        _ => 26 + (c as usize - 'а' as usize) % 32,
    }
}
fn distance(a: &[char], b: &[char], limit: u16) -> u16 {
    let mut old = [0u16; 22];
    let mut prev = std::array::from_fn::<_, 22, _>(|i| i as u16 * 11);
    let mut row = [0u16; 22];
    for (i, &ca) in a.iter().enumerate() {
        row[0] = (i + 1) as u16 * 11;
        let mut min = row[0];
        let del = if i > 0 && ca == a[i - 1] { 7 } else { 11 };
        for (j, &cb) in b.iter().enumerate() {
            let ins = if j > 0 && cb == b[j - 1] { 8 } else { 11 };
            let mut v = (prev[j] + pair_cost(ca, cb)).min(prev[j + 1] + del).min(row[j] + ins);
            if i > 0 && j > 0 && a[i - 1] == cb && b[j - 1] == ca {
                v = v.min(old[j - 1] + 7)
            }
            row[j + 1] = v;
            min = min.min(v);
        }
        if min > limit {
            return min;
        }
        old = prev;
        prev = row;
    }
    prev[b.len()]
}

pub(super) fn score(before: &str, word: &str, cfg: &Typing, layout: bool, mut review: Option<&mut Review>) -> Option<(&'static str, f32)> {
    let en = word.is_ascii();
    let a: Vec<char> = word.chars().collect();
    let n = a.len();
    if !(2..=19).contains(&n) || cfg.sensitivity < 20 || !a.iter().copied().all(super::letter) || n < 5 && a.windows(3).any(|w| w[0] == w[1] && w[1] == w[2]) {
        return None;
    }
    let context = Context::new(before, en);
    let words = context::words(en);
    let raw = entries(en);
    let limit = match n {
        2 => 11,
        3 => 15,
        4 => 19,
        5 => 26,
        6 => 32,
        _ => 40,
    };
    let span = if n < 5 {
        1
    } else if n < 6 {
        2
    } else {
        3
    };
    let start = raw.partition_point(|e| e.len as usize + span < n);
    let end = raw.partition_point(|e| e.len as usize <= n + span);
    let bits = mask(word);
    let mut best = ("", f32::NEG_INFINITY, 0u16);
    let mut second = f32::NEG_INFINITY;
    let mut buf = [' '; 20];
    for entry in &raw[start..end] {
        let diff = (entry.mask ^ bits).count_ones();
        if diff
            > if n < 5 {
                2
            } else if n < 6 {
                4
            } else {
                6
            }
            || (entry.mask & bits).count_ones() < if n < 6 { 2 } else { 3 }
        {
            continue;
        }
        let len = entry.len as usize;
        if diff + (n.abs_diff(len) as u32)
            > if n < 5 {
                2
            } else if n < 6 {
                4
            } else {
                6
            }
        {
            continue;
        }
        let w = words[entry.id as usize];
        for (x, c) in buf.iter_mut().zip(w.text.chars()) {
            *x = c
        }
        let b = &buf[..len];
        if n >= 7 && !a.windows(2).any(|p| b.windows(2).any(|q| p == q)) {
            continue;
        }
        let d = distance(&a, b, limit);
        if d == 0 || d > limit {
            continue;
        }
        let (pair, triple) = context.stats(entry.id as usize + 1);
        let prior = (1. + w.count as f32 + if w.rank > 0 { 180000. / (100. + w.rank as f32) } else { 0. }).ln();
        let contextual = (1. + pair + triple * 9.).ln();
        let usage = context::usage(w.text).map_or(-4., |u| (560. - u as f32) * 0.012);
        let value =
            prior * 0.72 + contextual * 2.65 + usage * 0.72 - d as f32 - (n.abs_diff(len) as f32 * 0.75) + if a.first() == b.first() { 1.25 } else { 0. } + if a.last() == b.last() { 0.9 } else { 0. };
        if value >= best.1 - 10. && cfg.second_look {
            if let Some(r) = &mut review {
                let i = r.options.partition_point(|(_, s)| *s >= value);
                if i < 10 {
                    r.options.insert(i, (w.text, value));
                    r.options.truncate(10);
                }
            }
        }
        if value > best.1 {
            second = best.1;
            best = (w.text, value, d)
        } else if value > second {
            second = value
        }
    }
    let floor = match n {
        2 => -4.,
        3 => -7.,
        4 => -10.5,
        5 => -16.,
        6 => -23.,
        7 => -30.,
        _ => -34.,
    };
    let margin = match n {
        2 => 1.5,
        3 => 0.6,
        4 => 0.4,
        _ => 0.15,
    };
    let boost = (cfg.sensitivity as f32 - 50.) * 0.07;
    if best.1 + boost < floor || best.1 - second < margin - boost * 0.1 || layout && best.2 > 15 {
        return None;
    }
    Some((best.0, best.1))
}

// Only dictionary alternatives and an ephemeral fingerprint of the expected
// edit survive until the next word. No text or alternatives are written to disk.
#[derive(Clone, Debug, Default)]
pub(super) struct Review {
    options: Vec<(&'static str, f32)>,
    expected: Option<u64>,
}

fn fingerprint(lead: &str, w: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    lead.hash(&mut h);
    w.hash(&mut h);
    h.finish()
}

impl Review {
    pub fn arm(&mut self, before: &str, word: &str) {
        if self.options.len() >= 2 && self.options[0].0 == word {
            self.expected = Some(fingerprint(before, word))
        }
    }
    pub fn alternative(&self, lead: &str, previous: &str, right: &str) -> Option<&'static str> {
        if self.expected != Some(fingerprint(lead, previous)) || previous.is_ascii() != right.is_ascii() || right.chars().count() < 2 {
            return None;
        }
        let mut best = ("", f32::NEG_INFINITY);
        let mut base = 0.;
        for &(w, prior) in &self.options {
            let c = Context::new(w, w.is_ascii());
            let pair = c.associations(right).0;
            let bonus = (1. + pair * 3000. / (c.prev_count + 500.)).ln() * 2.2;
            if w == previous {
                base = prior + bonus
            }
            if prior + bonus > best.1 {
                best = (w, prior + bonus)
            }
        }
        (best.0 != previous && best.1 > base + 1.4).then_some(best.0)
    }
}
