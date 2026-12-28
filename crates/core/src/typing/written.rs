//! Blend word pairs in written texts with the conversational model.
//! Rows use the same word IDs as context.rs. Each edge packs a target and count.
use super::context::{self, Word};
use std::sync::OnceLock;

struct Index {
    data: &'static [u8],
    usage: Vec<f32>,
}

impl Index {
    fn get(en: bool) -> &'static Self {
        static RU: OnceLock<Index> = OnceLock::new();
        static EN: OnceLock<Index> = OnceLock::new();
        let slot = if en { &EN } else { &RU };
        slot.get_or_init(|| {
            let data: &[u8] = if en { include_bytes!("en_written.bin") } else { include_bytes!("ru_written.bin") };
            let usage = context::words(en)
                .iter()
                .map(|w| {
                    let bin = context::usage(w.text).unwrap_or(1200);
                    10.0f32.powf((250. - bin as f32) / 165.)
                })
                .collect();
            Self { data, usage }
        })
    }
    fn read(&self, i: usize) -> u32 {
        u32::from_le_bytes(self.data[4 * i..4 * i + 4].try_into().unwrap())
    }
    fn pair(&self, first: usize, last: usize, id: usize) -> f32 {
        let mut lo = first;
        let mut hi = last;
        while lo < hi {
            let mid = (lo + hi) / 2;
            let item = self.read(mid);
            match (item & 0x3ffff).cmp(&(id as u32)) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return (item >> 18) as f32,
            }
        }
        0.
    }
}

pub(super) struct Ranking {
    index: &'static Index,
    first: usize,
    last: usize,
    count: f32,
    style: f32,
    singular: bool,
    top: f32,
    second: f32,
    squares: f32,
    best: &'static str,
    support: f32,
    written: f32,
}

impl Ranking {
    pub fn new(before: &str, en: bool) -> Self {
        let index = Index::get(en);
        let words = context::words(en);
        let base = 2 * (words.len() + 1);
        let mut first = 0;
        let mut last = 0;
        let mut count = 0.;
        // Compare the recent words' rates in the two sources, accounting for
        // their different sizes. A single technical term can mark a change of topic.
        let mut sum = 0.;
        let mut peak = f32::NEG_INFINITY;
        let mut length = 0;
        let mut singular = false;
        let sentence = before.rsplit(['.', '!', '?', '…', '\n', '\r']).next().unwrap_or_default();
        for word in sentence.split_whitespace().rev().take(6) {
            let w = word.trim_matches(|c: char| !c.is_alphabetic()).to_lowercase();
            if en && length < 2 && matches!(w.as_str(), "a" | "an" | "each" | "one" | "this") {
                singular = true;
            }
            if let Ok(id) = words.binary_search_by_key(&w.as_str(), |x| x.text) {
                let prev = words[id];
                let n = index.read(id * 2) as f32;
                if length == 0 {
                    first = base + index.read(id * 2 + 1) as usize;
                    last = base + index.read(id * 2 + 3) as usize;
                    count = n;
                }
                let speech = prev.count as f32 + if prev.rank > 0 { 3000. / (500. + prev.rank as f32) } else { 0. };
                let ratio = ((1. + n / if en { 8. } else { 4. }) / (1. + speech)).ln();
                sum += ratio;
                peak = peak.max(ratio);
            } else {
                peak = peak.max(0.);
            }
            length += 1;
        }
        let style = if length >= 2 { (sum / length as f32 + peak) * 0.5 } else { -10. };
        Self { index, first, last, count, style, singular, top: 0., second: 0., squares: 0., best: "", support: 0., written: 0. }
    }

    pub fn add(&mut self, id: usize, word: Word, prior: f32, local: f32, pair: f32, standalone: bool) {
        // Keep short function words in the original model. The second pass is for longer completions.
        let len = word.text.chars().count();
        if len < 5 {
            return;
        }
        let f = self.index.usage[id];
        let n = self.index.read(2 * id) as f32;
        let z = self.index.pair(self.first, self.last, id);
        let printed = z * 0.024 * (17000. / (10000. + self.count)).sqrt() / (1. + self.count * n / 250000000.).sqrt() / (1. + n * 0.000009);
        let score = if standalone {
            if word.text.is_ascii() {
                (f * prior).sqrt()
            } else {
                f.powf(0.75) * (prior + 0.0005).powf(0.25)
            }
        } else {
            (local + printed + 0.0015 + 0.025 * (f * prior).sqrt()) * f.powf(0.18)
        };
        if score > self.top {
            self.second = self.top;
            self.top = score;
            self.best = word.text;
            self.support = pair;
            self.written = z;
        } else {
            self.second = self.second.max(score);
        }
        self.squares += score * score;
    }

    /// Compare the leading word with the entire candidate list. A flat distribution
    /// should be less convincing than a single likely word, even with the same raw count.
    pub fn refine(&self, prefix: &str, standalone: bool, original: &mut String, sensitivity: u8) {
        if self.top == 0.0 {
            return;
        }
        let Some(tail) = self.best.strip_prefix(prefix) else { return };
        // A written pair may favour a regular plural over a singular completion
        // supplied by a longer phrase, e.g. “a credit card”.
        if self.singular && !original.is_empty() && matches!(tail.strip_prefix(original.as_str()), Some("s" | "es")) {
            return;
        }
        let letters = prefix.chars().count();
        let support = self.top / self.squares.sqrt();
        let bias = (sensitivity as f32 - 50.) * 0.003;
        let confidence = support + bias;
        if letters >= 4 {
            if confidence >= 0.75 && (!standalone || letters >= 6 || tail.chars().count() > 1) {
                tail.clone_into(original);
            }
            return;
        }
        if standalone {
            if original.is_empty() && confidence >= 0.35 {
                tail.clone_into(original);
            }
            return;
        }

        // Require more evidence to introduce a new suggestion than to complete
        // an existing one. For conversational text favour shared stems.
        let threshold = if original.is_empty() { 0.75 - (self.style * 0.5).clamp(0., 0.4) } else { 0.45 };
        if self.style >= -0.45 && confidence >= threshold {
            tail.clone_into(original);
        } else if !original.is_empty() {
            if tail.starts_with(original.as_str()) {
                if confidence >= 0.95 && (self.written >= 3. || self.support >= 5.) {
                    tail.clone_into(original);
                }
            } else {
                let n = original.chars().count();
                let tied = self.second > 0.65 * self.top;
                let weak_pair = confidence < 0.72 && self.support >= 3. && self.written == 0.;
                if n == 1 || weak_pair || (n == 2 && tied) {
                    original.clear();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_pair_tables_match_context_vocabulary() {
        for en in [false, true] {
            let table = Index::get(en);
            let words = context::words(en);
            let base = (words.len() + 1) * 2;
            assert_eq!(table.read(1), 0);
            assert_eq!((base + table.read(base - 1) as usize) * 4, table.data.len());
            for i in 0..words.len() {
                let start = base + table.read(2 * i + 1) as usize;
                let end = base + table.read(2 * i + 3) as usize;
                assert!(start <= end);
                let mut lower = 0;
                for j in start..end {
                    let item = table.read(j);
                    let id = (item & 0x3ffff) as usize;
                    assert!((lower..words.len()).contains(&id));
                    assert!(item >> 18 >= 2);
                    lower = id + 1;
                }
            }
        }
    }

    #[test]
    fn sentence_boundary_clears_written_context() {
        for (before, en) in [("История города. ", false), ("The history of the city! ", true)] {
            let rank = Ranking::new(before, en);
            assert_eq!(rank.first, rank.last);
            assert_eq!(rank.count, 0.);
        }
    }
}
