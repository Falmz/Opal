use super::{letter, personal, protected, split, Engine, Fix, Language, Lexicon, Typing};

const EN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.";
const RU: &str = "йцукенгшщзхъфывапролджэячсмитьбю";

fn script(c: char) -> Language {
    if c.is_ascii() {
        Language::En
    } else {
        Language::Ru
    }
}

fn convert(c: char, to: Language) -> Option<char> {
    if script(c) == to {
        return Some(c);
    }
    let (from, into) = if to == Language::Ru { (EN, RU) } else { (RU, EN) };
    into.chars().nth(from.chars().position(|k| k == c)?)
}

// Adjacent keys, taking the two staggered rows into account.
pub(super) fn nearby(a: char, b: char) -> bool {
    fn position(c: char) -> Option<(i32, i32)> {
        let map = if c.is_ascii() { EN } else { RU };
        let idx = map.chars().position(|k| k == c)? as i32;
        Some(match idx {
            0..=11 => (idx * 4, 0),
            12..=22 => ((idx - 12) * 4 + 1, 1),
            _ => ((idx - 23) * 4 + 3, 2),
        })
    }
    matches!((position(a),position(b)),(Some((x,y)),Some((u,v))) if (x-u).abs()<=4 && (y-v).abs()<=1)
}

fn starts_sentence(before: &str) -> bool {
    let prev = before.trim_end_matches([' ', '\t', '«', '"', '“', '(']);
    prev.is_empty() || prev.ends_with(['.', '!', '?', '…', '\r', '\n'])
}

fn fix(before: &str, original: &str, value: &str, layout: Option<Language>, cfg: &Typing) -> Option<Fix> {
    let capitalize = original.starts_with(char::is_uppercase) || (cfg.capitals && starts_sentence(before));
    let mut replacement = value.to_owned();
    if capitalize && value.starts_with(char::is_lowercase) {
        let first = value.chars().next()?;
        replacement.replace_range(..first.len_utf8(), &first.to_uppercase().to_string());
    }
    (original != replacement).then(|| Fix { original: original.into(), replacement, layout })
}

fn mixed(word: &str) -> bool {
    !word.is_ascii() && word.chars().any(|c| c.is_ascii())
}

impl Lexicon {
    /// Ask for a layout switch only when the end was typed in the wrong layout.
    fn remap(&self, word: &str, cfg: &Typing) -> Option<(String, Option<Language>)> {
        let is_mixed = mixed(word);
        if !(if is_mixed { cfg.mixed_layout } else { cfg.layout }) || word.chars().count() < 3 {
            return None;
        }
        if is_mixed && word.chars().all(letter) {
            for (from, to) in [("aceopxykmtbh", "асеорхукмтвн"), ("асеорхукмтвн", "aceopxykmtbh")] {
                let fixed: String = word.chars().map(|c| from.chars().position(|v| v == c).and_then(|i| to.chars().nth(i)).unwrap_or(c)).collect();
                if !mixed(&fixed) && self.words.contains_key(fixed.as_str()) {
                    return Some((fixed, None));
                }
            }
        }
        let mut result = None;
        let mut best = 0.0;
        for to in [Language::Ru, Language::En] {
            if !is_mixed && word.starts_with(|c| script(c) == to) {
                continue;
            }
            let Some(mut target) = word.chars().map(|c| convert(c, to)).collect::<Option<String>>() else { continue };
            if !target.chars().all(letter) {
                continue;
            }
            let score = if let Some(personal) = cfg.dictionary.iter().find(|w| personal(w) && w.to_lowercase() == target) {
                target = personal.clone();
                1.5
            } else {
                self.words.get(target.as_str()).copied().unwrap_or_default()
            };
            // Three arbitrary letters often map to abbreviations in the other language.
            if target.chars().count() == 3 && score < 0.32 - 0.002 * cfg.sensitivity as f32 {
                continue;
            }
            if score > best {
                let wrong_end = word.chars().rev().take(2).all(|c| script(c) != to);
                result = Some((target, (cfg.layout && wrong_end).then_some(to)));
                best = score;
            }
        }
        result
    }

    fn separate(&self, word: &str) -> Option<String> {
        if let Some(phrase) = self.joins.get(word) {
            return Some(phrase.clone());
        }
        if word.chars().count() < 7 {
            return None;
        }
        let mut result = None;
        for (i, _) in word.char_indices().skip(3) {
            let (left, right) = word.split_at(i);
            if right.chars().count() < 3 {
                break;
            }
            if let (Some(a), Some(b)) = (self.words.get(left), self.words.get(right)) {
                if a.min(*b) > 0.20 && *a * *b > 0.18 {
                    if result.is_some() {
                        return None;
                    }
                    result = Some(format!("{left} {right}"));
                }
            }
        }
        result
    }
}

// A few frequent mistakes are also found in the raw corpus as independent words.
fn common_error(word: &str) -> Option<&'static str> {
    Some(match word {
        "здраствуйте" | "здравтвуйте" => "здравствуйте",
        "пожалуйсто" | "пожалуста" | "пожалустаа" => "пожалуйста",
        "превет" | "превед" => "привет",
        "спосибо" | "спасиба" => "спасибо",
        "хочю" => "хочу",
        "helo" | "helllo" => "hello",
        "teh" => "the",
        "adn" => "and",
        "recieve" => "receive",
        "definately" => "definitely",
        "thier" => "their",
        _ => return None,
    })
}

struct Candidates<'a> {
    lex: &'a Lexicon,
    context: &'a [&'static str],
    best: (&'static str, f32),
    runner_up: (&'static str, f32),
}

impl Candidates<'_> {
    fn consider(&mut self, letters: &[char], prior: f32, buf: &mut String) {
        buf.clear();
        buf.extend(letters);
        let Some((&word, quality)) = self.lex.words.get_key_value(buf.as_str()) else { return };
        let fits = self.context.iter().any(|p| p.split_whitespace().next() == Some(word));
        let score = prior + 0.24 * quality + if fits { 0.52 } else { 0.0 };
        if word == self.best.0 {
            self.best.1 = self.best.1.max(score);
        } else if score > self.best.1 {
            self.runner_up = self.best;
            self.best = (word, score);
        } else if score > self.runner_up.1 {
            self.runner_up = (word, score);
        }
    }
}

impl Lexicon {
    /// Search only edits of this token. Work is bounded independently of corpus size.
    fn typo(&self, before: &str, word: &str, cfg: &Typing, title: bool) -> Option<&'static str> {
        let mut letters: Vec<_> = word.chars().collect();
        let n = letters.len();
        if !(3..=24).contains(&n) || letters.windows(3).any(|s| s[0] == s[1] && s[1] == s[2]) {
            return None;
        }
        let alphabet = if word.is_ascii() { "abcdefghijklmnopqrstuvwxyz" } else { "абвгдеёжзийклмнопрстуфхцчшщъыьэюя" };
        let mut choices = Candidates { lex: self, context: self.after(before), best: ("", 0.0), runner_up: ("", 0.0) };
        let mut buf = String::with_capacity(word.len() + 2);

        for i in 0..n {
            let ch = letters.remove(i);
            let duplicate = letters.get(i) == Some(&ch) || i > 0 && letters[i - 1] == ch;
            choices.consider(&letters, if duplicate { 1.10 } else { 0.92 }, &mut buf);
            letters.insert(i, ch);
            for c in alphabet.chars().filter(|&c| c != ch) {
                letters[i] = c;
                choices.consider(&letters, if nearby(ch, c) { 1.0 } else { 0.82 }, &mut buf);
            }
            letters[i] = ch;
        }

        for i in 0..=n {
            letters.insert(i, ' ');
            for c in alphabet.chars() {
                let doubled = i > 0 && letters[i - 1] == c;
                letters[i] = c;
                choices.consider(&letters, if doubled { 1.08 } else { 0.96 }, &mut buf);
            }
            letters.remove(i);
        }

        for i in 1..n {
            if letters[i - 1] == letters[i] {
                continue;
            }
            letters.swap(i - 1, i);
            choices.consider(&letters, 1.14, &mut buf);
            // Common in rapid typing: one nearby miss plus a transposition.
            if (6..=12).contains(&n) && choices.best.1 < 1.0 && cfg.sensitivity >= 40 {
                for j in 0..n {
                    let old = letters[j];
                    for c in alphabet.chars().filter(|&c| c != old && nearby(old, c)) {
                        letters[j] = c;
                        choices.consider(&letters, 0.89, &mut buf);
                    }
                    letters[j] = old;
                }
            }
            letters.swap(i - 1, i);
        }
        let threshold = match n {
            3 => 1.23,
            4 => 1.10,
            5..=6 => 0.97,
            _ => 0.96,
        } + (50.0 - cfg.sensitivity as f32) * 0.003
            + if title { 0.13 } else { 0.0 };
        (choices.best.1 >= threshold && choices.best.1 - choices.runner_up.1 > 0.034).then_some(choices.best.0)
    }
}

/// A one-letter omission can be an abbreviation or a short word in its own right.
/// Require the words on both sides to agree before changing such a token.
fn missing_letter(written: &str, intended: &str) -> bool {
    intended.chars().count() == written.chars().count() + 1 && intended.char_indices().any(|(i, c)| written.strip_prefix(&intended[..i]) == Some(&intended[i + c.len_utf8()..]))
}

impl Lexicon {
    fn revise(&self, before: &str, prev: &str, current: &str) -> Option<&'static str> {
        let context = before.split_whitespace().next_back()?.to_lowercase();
        let mut found = None;
        for (&lead, tails) in &self.phrases {
            let Some((head, candidate)) = lead.split_once(' ') else { continue };
            if context == head && missing_letter(prev, candidate) && tails.iter().any(|s| s.split_whitespace().next() == Some(current)) {
                if found.is_some() {
                    return None;
                }
                found = Some(candidate);
            }
        }
        found
    }
}

impl Engine {
    fn repair(&self, before: &str, token: &str, cfg: &Typing) -> Option<Fix> {
        let word = token.to_lowercase();
        let title = token.starts_with(char::is_uppercase);
        if matches!(
            word.as_str(),
            "git"
                | "npm"
                | "cargo"
                | "pip"
                | "ssh"
                | "rustc"
                | "node"
                | "bash"
                | "pwsh"
                | "sudo"
                | "curl"
                | "struct"
                | "enum"
                | "const"
                | "var"
                | "args"
                | "async"
                | "await"
                | "impl"
                | "fn"
                | "pub"
                | "let"
                | "src"
                | "json"
                | "yaml"
                | "toml"
        ) {
            return None;
        }
        if cfg.spaces
            && matches!(
                word.as_str(),
                "незнаю"
                    | "немогу"
                    | "небуду"
                    | "нехочу"
                    | "непонимаю"
                    | "непомню"
                    | "ненадо"
                    | "неумею"
                    | "неполучается"
                    | "неможем"
                    | "несмогу"
                    | "несделал"
                    | "несчитаю"
                    | "недумаю"
            )
        {
            return fix(before, token, &format!("не {}", &word["не".len()..]), None, cfg);
        }
        if cfg.spaces && matches!(word.as_str(), "яхочу" | "язнаю" | "ядумаю" | "ямогу" | "ябуду" | "ятоже" | "ялюблю" | "японимаю" | "явижу") {
            return fix(before, token, &format!("я {}", &word["я".len()..]), None, cfg);
        }
        if cfg.typos && word.ends_with("юб") && word.len() > 8 && !super::morph::known(&word) {
            let form = format!("{}ю", &word[..word.len() - 2]);
            if super::morph::known(&form) {
                return fix(before, token, &form, None, cfg);
            }
        }
        if cfg.typos && matches!(word.as_str(), "вобщем" | "вообщем") {
            return fix(before, token, "в общем", None, cfg);
        }
        if cfg.grammar && word == "ихний" {
            return fix(before, token, "их", None, cfg);
        }
        if cfg.grammar && word == "кампания" && before.split_whitespace().next_back().is_some_and(|word| word.to_lowercase() == "управляющая") {
            return fix(before, token, "компания", None, cfg);
        }
        if cfg.grammar && word == "компания" && before.split_whitespace().next_back().is_some_and(|w| matches!(w.to_lowercase().as_str(), "предвыборная" | "избирательная" | "рекламная" | "посевная"))
        {
            return fix(before, token, "кампания", None, cfg);
        }
        if !self.lex.words.contains_key(word.as_str()) && !super::morph::known(&word) {
            if let Some((target, layout)) = self.lex.remap(&word, cfg) {
                return fix(before, token, &target, layout, cfg);
            }
        }
        if token.ends_with(',') {
            return None;
        }
        if !word.chars().all(letter) || mixed(&word) || title && !starts_sentence(before) {
            return None;
        }
        if cfg.typos {
            if let Some(known) = common_error(&word) {
                return fix(before, token, known, None, cfg);
            }
        }
        if self.lex.words.contains_key(word.as_str()) || super::morph::known(&word) {
            return fix(before, token, &word, None, cfg);
        }
        if cfg.grammar {
            if let Some(v) = super::verbs::verb(before, &word) {
                return fix(before, token, &v, None, cfg);
            }
            if cfg.typos {
                if let Some(v) = super::morph::finish(&self.lex, before, &word) {
                    return fix(before, token, &v, None, cfg);
                }
            }
        }
        // Participles and adverbial forms not present in the short frequency list.
        if word.len() >= 10
            && [
                "ящих",
                "ащих",
                "ущих",
                "ющих",
                "имые",
                "ыми",
                "аяся",
                "анная",
                "енно",
                "ена",
                "нут",
                "нуто",
                "ются",
                "авший",
                "анные",
                "енные",
                "анный",
                "енная",
                "енное",
                "енных",
                "анных",
                "ован",
                "ована",
                "ивая",
                "вляя",
                "уясь",
                "аясь",
                "вшие",
                "ющая",
                "емый",
                "ество",
                "ости",
                "изма",
                "изм",
                "шись",
                "ав",
                "ив",
                "ев",
                "ание",
                "ения",
                "нию",
                "вать",
                "ский",
                "нный",
                "нную",
                "нных",
                "нном",
                "вшей",
                "вшего",
                "ностью",
                "ительно",
                "анием",
                "иями",
                "ивших",
                "ившись",
                "ены",
                "ано",
                "аны",
                "ено",
                "ён",
                "нута",
                "нуты",
                "вшая",
                "нные",
                "вших",
            ]
            .iter()
            .any(|s| word.ends_with(s))
        {
            return None;
        }
        if cfg.spaces {
            if let Some(phrase) = self.lex.separate(&word) {
                return fix(before, token, &phrase, None, cfg);
            }
        }
        if cfg.typos {
            let suggested = self.lex.typo(before, &word, cfg, title);
            if let Some(spelling) = suggested {
                return fix(before, token, spelling, None, cfg);
            }
            if !title && cfg.layout && word.chars().count() >= 5 {
                let lang = if word.is_ascii() { Language::Ru } else { Language::En };
                if let Some(raw) = word.chars().map(|c| convert(c, lang)).collect::<Option<String>>() {
                    if raw.chars().all(letter) {
                        if let Some(to) = self.lex.typo(before, &raw, cfg, false) {
                            return fix(before, token, to, Some(lang), cfg);
                        }
                    }
                }
            }
            if !title && (!before.is_empty() || word.len() >= 7) && (cfg.sensitivity > 65 || (word.chars().count() >= 6 && !word.ends_with("ка") && !word.ends_with("ки") && !word.ends_with("ер")))
            {
                if let Some(spelling) = self.lex.approximate(&word, cfg) {
                    return fix(before, token, spelling, None, cfg);
                }
            }
        }
        None
    }

    fn reconsider(&self, text: &str, before: &str, token: &str, cfg: &Typing, current: Option<&Fix>) -> Option<Fix> {
        // Never reconstruct whitespace: only touch two adjacent plain words.
        let (lead, prev) = split(before.strip_suffix(' ')?)?;
        if prev.is_empty() || prev.chars().skip(1).any(char::is_uppercase) || protected(&prev.to_lowercase(), cfg) {
            return None;
        }
        let left = prev.to_lowercase();
        let right = token.to_lowercase();
        let pair = &text[lead.len()..];
        if cfg.spaces
            && matches!(right.as_str(), "то" | "нибудь" | "либо")
            && matches!(left.as_str(), "кто" | "что" | "куда" | "когда" | "как" | "где" | "какой" | "почему" | "зачем" | "чем" | "кому" | "кто-нибудь" | "откуда")
        {
            return fix(lead, pair, &format!("{left}-{right}"), None, cfg);
        }
        if cfg.spaces && matches!((left.as_str(), right.as_str()), ("из", "за" | "под") | ("всё" | "все", "таки") | ("вот", "вот")) {
            return fix(lead, pair, &format!("{left}-{right}"), None, cfg);
        }
        if cfg.spaces && left == right && matches!(left.as_str(), "я" | "он" | "она" | "они" | "мы" | "вы" | "оно" | "это" | "был" | "была" | "было" | "были" | "the" | "i" | "is" | "and")
        {
            return fix(lead, pair, prev, None, cfg);
        }
        if cfg.spaces
            && token == right
            && !mixed(&left)
            && !mixed(&right)
            && left.chars().all(letter)
            && right.chars().all(letter)
            && (!self.lex.words.contains_key(left.as_str()) || !self.lex.words.contains_key(right.as_str()))
        {
            let joined = format!("{left}{right}");
            if joined.chars().count() >= 5 && self.lex.words.contains_key(joined.as_str()) && (!super::morph::known(&right) || self.lex.words[joined.as_str()] > 0.32) {
                return fix(lead, pair, &joined, None, cfg);
            }
        }
        if !cfg.second_look {
            return None;
        }
        if let Some(translation) = current.filter(|f| f.layout.is_some()) {
            if !self.lex.words.contains_key(left.as_str()) {
                if let Some((converted, target)) = self.lex.remap(&left, cfg) {
                    if target == translation.layout {
                        return fix(lead, pair, &format!("{converted} {}", translation.replacement), target, cfg);
                    }
                }
            }
        }
        if current.is_none() && cfg.typos && self.lex.words.contains_key(right.as_str()) && prev == left {
            if let Some(intended) = self.lex.revise(lead, &left, &right) {
                return fix(lead, pair, &format!("{intended} {token}"), None, cfg);
            }
        }
        None
    }

    /// Apply word and sentence changes as one reversible edit. Keep the original
    /// suffix literal so the editor can reject it if the caret or text has moved.
    pub fn correct(&mut self, text: &str, cfg: &Typing) -> Option<Fix> {
        let (before, token) = split(text)?;
        if token.is_empty() || (token.ends_with(',') && !token.is_ascii()) || token.chars().skip(1).any(char::is_uppercase) || protected(&token.to_lowercase(), cfg) {
            return None;
        }
        let current = self.repair(before, token, cfg);
        let basic = if cfg.spaces || cfg.second_look { self.reconsider(text, before, token, cfg, current.as_ref()).or(current) } else { current };
        if !cfg.grammar && !cfg.commas {
            return basic;
        }
        let mut value = basic.as_ref().map_or_else(|| text.to_owned(), |f| format!("{}{}", &text[..text.len() - f.original.len()], f.replacement));
        let Some((head, tail)) = split(&value) else { return basic };
        if !tail.chars().all(|c| matches!(c,'а'..='я'|'А'..='Я'|'ё'|'Ё')) || tail.is_empty() {
            return basic;
        }
        let lower = tail.to_lowercase();
        let mut start = basic.as_ref().map_or(before.len(), |f| text.len() - f.original.len());
        let mut updated = None;
        if cfg.grammar && !head.is_empty() && !protected(&lower, cfg) && !tail.starts_with(char::is_uppercase) {
            if let Some((count, word)) = super::morph::inflect(head, &lower, &self.lex) {
                if count == 1 {
                    updated = Some(format!("{head}{word}"));
                } else if let Some(lead) = head.strip_suffix([' ', '\u{a0}', '\u{202f}']).and_then(split) {
                    let (prefix, a) = lead;
                    if a.chars().all(letter) && !a.chars().skip(1).any(char::is_uppercase) && !protected(&a.to_lowercase(), cfg) {
                        let mut adjective = word;
                        if a.starts_with(char::is_uppercase) {
                            let c = adjective.chars().next()?;
                            adjective.replace_range(..c.len_utf8(), &c.to_uppercase().to_string());
                        }
                        let gap = &head[prefix.len() + a.len()..];
                        updated = Some(format!("{prefix}{adjective}{gap}{tail}"));
                        start = start.min(prefix.len());
                    }
                }
            } else if let Some(v) = super::verbs::verb(head, &lower) {
                updated = Some(format!("{head}{v}"));
            }
        }
        if let Some(v) = updated {
            value = v
        }
        if cfg.commas && !before.ends_with(['\n', '\r']) {
            if let Some(v) = super::punctuation::punctuate(&value) {
                let first = v.char_indices().zip(value.chars()).find(|((_, a), b)| a != b).map_or(value.len(), |((i, _), _)| i);
                start = start.min(first);
                value = v;
            }
        }
        if text == value {
            return None;
        }
        if !value.starts_with(&text[..start]) || text[start..].chars().count() > 96 {
            return basic;
        }
        Some(Fix { original: text[start..].into(), replacement: value[start..].into(), layout: basic.and_then(|f| f.layout) })
    }
}
