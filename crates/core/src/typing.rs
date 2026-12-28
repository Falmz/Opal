//! Opal Typing. A bounded, offline word engine. No keyboard access or I/O.
//! The caller owns the editing session and must re-check the suffix before applying a fix.
use crate::config::Typing;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

mod approximate;
mod morph;
mod punctuation;
mod spelling;
#[cfg(test)]
mod tests;
mod verbs;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Ru,
    En,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fix {
    pub original: String,
    pub replacement: String,
    pub layout: Option<Language>,
}

#[derive(Clone, Debug, Default)]
pub struct Prediction {
    pub rest: String,
    /// Relative likelihood of each next character, including a space for a completed word.
    pub keys: Vec<(char, f32)>,
}

#[derive(Debug, Default)]
struct Lexicon {
    search: [Vec<approximate::Entry>; 2],
    words: HashMap<&'static str, f32>,
    sorted: Vec<&'static str>,
    phrases: HashMap<&'static str, Vec<&'static str>>,
    joins: HashMap<String, String>,
}

impl Lexicon {
    fn new() -> Self {
        let mut lex = Self::default();
        for list in [include_str!("typing/ru.txt"), include_str!("typing/en.txt")] {
            // Rank avoids giving the larger English corpus more influence in mixed text.
            for (rank, line) in list.lines().enumerate() {
                if let Some((word, _)) = line.split_once(' ') {
                    if word == "потомучто" {
                        continue;
                    }
                    lex.words.insert(word, (256.0 / (256.0 + rank as f32)).sqrt());
                }
            }
        }
        for word in include_str!("typing/extra.txt").split_whitespace() {
            lex.words.entry(word).or_insert(0.23);
        }
        for line in include_str!("typing/phrases.txt").lines() {
            if let Some((lead, tail)) = line.split_once('|') {
                lex.phrases.entry(lead).or_default().push(tail);
                let phrase = format!("{lead} {tail}");
                for w in lead.split_whitespace().chain(tail.split_whitespace()) {
                    lex.words.entry(w).or_insert(0.25);
                }
                let joined = phrase.replace(' ', "");
                if !lex.words.contains_key(joined.as_str()) && joined.chars().count() >= 6 {
                    lex.joins.insert(joined, phrase);
                }
            }
        }
        lex.sorted.extend(lex.words.keys().copied());
        lex.sorted.sort_unstable();
        for &w in &lex.sorted {
            if (4..=19).contains(&w.chars().count()) && w.chars().all(letter) {
                lex.search[usize::from(w.is_ascii())].push(approximate::Entry::new(w, lex.words[w]));
            }
        }
        lex
    }

    fn after(&self, before: &str) -> &[&'static str] {
        let sentence = before.rsplit(['.', '!', '?', '\n', '\r', '…']).next().unwrap_or_default();
        let mut lead = String::new();
        for w in sentence.split_whitespace().rev().take(4) {
            let w = w.trim_matches([',', '"', '«', '»', '(', ')', ':']).to_lowercase();
            if !w.chars().all(letter) {
                break;
            }
            if !lead.is_empty() {
                lead.insert(0, ' ');
            }
            lead.insert_str(0, &w);
        }
        loop {
            if let Some(c) = self.phrases.get(lead.as_str()) {
                return c;
            }
            let Some((_, rest)) = lead.split_once(' ') else { return &[] };
            lead = rest.into();
        }
    }

    fn matching(&self, prefix: &str) -> &[&'static str] {
        let start = self.sorted.partition_point(|w| *w < prefix);
        let rest = &self.sorted[start..];
        &rest[..rest.partition_point(|w| w.starts_with(prefix))]
    }
}

#[derive(Clone, Debug)]
pub struct Engine {
    lex: Arc<Lexicon>,
}

impl Default for Engine {
    fn default() -> Self {
        static BASE: OnceLock<Arc<Lexicon>> = OnceLock::new();
        Self { lex: BASE.get_or_init(|| Arc::new(Lexicon::new())).clone() }
    }
}

fn letter(c: char) -> bool {
    c.is_ascii_alphabetic() || matches!(c, 'А'..='я' | 'ё' | 'Ё')
}

fn personal(w: &str) -> bool {
    w.len() <= 100 && w.starts_with(letter) && w.ends_with(letter) && w.chars().all(|c| letter(c) || matches!(c, '-' | '\'' | '’'))
}

/// Ignore URLs, mixed identifiers and commands, even when the last part looks like a word.
fn split(text: &str) -> Option<(&str, &str)> {
    let n = text.trim_end_matches(|c: char| !c.is_whitespace()).len();
    let head = text[n..].trim_start_matches(['«', '“', '"', '(']);
    if head.len() > 96 || head.chars().count() > 48 || head.chars().any(|c| !letter(c) && !"[];',-’".contains(c)) {
        return None;
    }
    let before = &text[..text.len() - head.len()];
    let prev = before.split_whitespace().next_back().unwrap_or_default();
    if matches!(prev.to_lowercase().trim_end_matches([':', '=']), "password" | "пароль" | "token" | "токен" | "pin" | "пин" | "secret") {
        return None;
    }
    Some((before, head))
}

fn protected(word: &str, cfg: &Typing) -> bool {
    cfg.dictionary.iter().any(|s| s.to_lowercase() == word)
}

fn common_completion(word: &str) -> f32 {
    // Words disproportionately useful when typing in a messenger.
    match word {
        "привет" | "спасибо" | "пожалуйста" | "здравствуйте" | "сегодня" | "завтра" | "сейчас" | "клавиатура" | "автоисправление" | "hello" | "please" | "thanks" | "tomorrow" => {
            12.0
        }
        "добрый" | "программа" | "настройки" | "программирование" | "встретимся" | "отлично" | "конечно" | "вечером" | "computer" | "morning" | "keyboard" | "settings" => {
            3.0
        }
        _ => 1.0,
    }
}

#[derive(Default)]
struct Votes {
    by_key: HashMap<char, f32>,
    total: f32,
    best: String,
    top: f32,
}

impl Votes {
    fn add(&mut self, rest: &str, weight: f32) {
        let key = rest.chars().next().unwrap_or(' ').to_lowercase().next().unwrap_or(' ');
        *self.by_key.entry(key).or_default() += weight;
        self.total += weight;
        if weight > self.top {
            self.best = rest.into();
            self.top = weight;
        }
    }
    fn finish(self, prefix_len: usize, in_context: bool, cfg: &Typing) -> Prediction {
        if self.total <= 0.0 {
            return Prediction::default();
        }
        let mut keys: Vec<_> = self.by_key.into_iter().map(|(c, weight)| (c, weight / self.total)).collect();
        keys.sort_by(|(a, x), (b, y)| y.total_cmp(x).then(a.cmp(b)));
        let enough = in_context || prefix_len >= 3;
        let threshold = (0.53 - cfg.sensitivity as f32 * 0.003).clamp(0.23, 0.53);
        let offer = enough && cfg.suggestions && self.best.chars().count() >= 2 && self.top / self.total >= threshold;
        Prediction { rest: if offer { self.best } else { String::new() }, keys }
    }
}

impl Engine {
    /// Tests only the built-in dictionary, without consulting the personal one.
    pub fn known(&self, word: &str) -> bool {
        self.lex.words.contains_key(word.to_lowercase().as_str())
    }

    /// The text includes all separators already typed. The returned tail has no trailing space.
    pub fn predict(&mut self, text: &str, cfg: &Typing) -> Prediction {
        let Some((before, typed)) = split(text) else { return Prediction::default() };
        if (typed.is_empty() && !cfg.phrases) || (!typed.is_empty() && !personal(typed)) || typed.chars().skip(1).any(char::is_uppercase) || text.trim().is_empty() {
            return Prediction::default();
        }
        let prefix = typed.to_lowercase();
        let len = prefix.chars().count();
        let mut votes = Votes::default();
        let mut has_context = false;
        for &phrase in self.lex.after(before) {
            let head = phrase.split_whitespace().next().unwrap_or_default();
            if !head.starts_with(&prefix) || head == prefix {
                continue;
            }
            has_context = true;
            let completion = if cfg.phrases { phrase } else { head };
            votes.add(&completion[prefix.len()..], 64.0);
        }
        if !prefix.is_empty() {
            for &w in self.lex.matching(&prefix) {
                let quality = self.lex.words[w];
                let weight = quality * quality * common_completion(w);
                votes.add(&w[prefix.len()..], weight);
            }
            // A custom spelling can have internal capitals, e.g. BatteryHub.
            if len >= 2 {
                for w in cfg.dictionary.iter().filter(|w| personal(w)) {
                    if w.to_lowercase().starts_with(&prefix) {
                        votes.add(&w[prefix.len()..], 18.0);
                        has_context = true;
                    }
                }
            }
        }
        votes.finish(len, has_context, cfg)
    }
}
