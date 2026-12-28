//! Lookup by stem and paradigm, without expanding millions of word forms in memory.
//! Each code describes a noun/adjective (class, gender or plural, case, animacy)
//! or a verb (infinitive, past gender/number or person and number).
#[cfg(opal_packed)]
use crate::packed::text as dictionary;
use std::borrow::Cow;
use std::collections::HashMap;
#[cfg(not(opal_packed))]
use std::include_str as dictionary;
use std::sync::OnceLock;

#[derive(Clone, Copy)]
struct Form {
    code: &'static [u8],
    suffix: &'static str,
    key: &'static str,
}

struct Stem {
    base: &'static str,
    paradigm: u16,
    previous: Option<u32>,
}

struct Index {
    by_stem: HashMap<Cow<'static, str>, u32>,
    stems: Vec<Stem>,
    patterns: Vec<Vec<Form>>,
    irregular: HashMap<String, Vec<(u32, u16)>>,
}

#[derive(Clone, Copy)]
struct Reading {
    stem: u32,
    form: Form,
}

fn fold(s: &str) -> Cow<'_, str> {
    if s.contains('ё') {
        Cow::Owned(s.replace('ё', "е"))
    } else {
        Cow::Borrowed(s)
    }
}

fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut lines = dictionary!("forms.txt").lines();
        let mut patterns: Vec<Vec<Form>> = Vec::new();
        for line in lines.by_ref().take_while(|s| !s.is_empty()) {
            let pattern = line
                .split_whitespace()
                .map(|part| {
                    let (code, suffix) = part.split_once(':').expect("invalid form");
                    let key = match fold(suffix) {
                        Cow::Borrowed(s) => s,
                        Cow::Owned(s) => s.leak(),
                    };
                    Form { code: code.as_bytes(), suffix, key }
                })
                .collect();
            patterns.push(pattern);
        }
        let mut stems = Vec::with_capacity(150_000);
        let mut by_stem = HashMap::with_capacity(150_000);
        let mut irregular: HashMap<String, Vec<(u32, u16)>> = HashMap::new();
        for line in lines {
            let (base, class) = line.split_once(' ').expect("invalid stem");
            let paradigm = class.parse::<u16>().expect("invalid class");
            let id = stems.len() as u32;
            let previous = if base.len() < 4 {
                for (j, f) in patterns[paradigm as usize].iter().enumerate() {
                    irregular.entry(format!("{}{}", fold(base), f.key)).or_default().push((id, j as u16));
                }
                None
            } else {
                by_stem.insert(fold(base), id)
            };
            stems.push(Stem { base, paradigm, previous });
        }
        Index { by_stem, stems, patterns, irregular }
    })
}

fn readings(word: &str) -> Vec<Reading> {
    let mut out = Vec::new();
    if word.len() < 4 || word.len() > 70 || !word.chars().all(|c| matches!(c, 'а'..='я' | 'ё')) {
        return out;
    }
    let ix = index();
    let w = fold(word);
    if let Some(items) = ix.irregular.get(w.as_ref()) {
        for &(stem, j) in items {
            let node = &ix.stems[stem as usize];
            out.push(Reading { stem, form: ix.patterns[node.paradigm as usize][j as usize] });
        }
    }
    // Only Russian letters (two UTF-8 bytes each) can reach this point.
    for n in (4..w.len() + 1).step_by(2).rev() {
        let (head, tail) = w.split_at(n);
        let mut link = ix.by_stem.get(head).copied();
        while let Some(stem) = link {
            let node = &ix.stems[stem as usize];
            for &form in &ix.patterns[node.paradigm as usize] {
                if form.key == tail {
                    out.push(Reading { stem, form });
                }
            }
            link = node.previous;
        }
    }
    out
}

impl Reading {
    fn pos(self) -> u8 {
        self.form.code[0]
    }
    fn sex(self) -> u8 {
        self.form.code[1]
    }
    fn case(self) -> u8 {
        self.form.code.get(2).copied().unwrap_or(0)
    }
    fn anim(self) -> u8 {
        self.form.code.get(3).copied().unwrap_or(b'x')
    }
    fn change(self, accept: impl Fn(&[u8]) -> bool) -> Option<String> {
        let ix = index();
        let node = &ix.stems[self.stem as usize];
        let form = ix.patterns[node.paradigm as usize].iter().find(|f| accept(f.code))?;
        Some(format!("{}{}", node.base, form.suffix))
    }
}

fn unique<T: PartialEq>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.all(|v| v == first).then_some(first)
}

fn ambiguous_subject(word: &str) -> bool {
    let r = readings(word);
    r.iter().any(|s| s.pos() == b's' && matches!(s.case(), b'g' | b'd' | b'i' | b'l')) || r.iter().any(|s| s.pos() == b'v')
}
pub(super) fn subject(word: &str) -> Option<bool> {
    if function_word(word) || ambiguous_subject(word) || matches!(word, "лет" | "раз" | "времени" | "время" | "дома" | "уж") {
        return None;
    }
    unique(readings(word).into_iter().filter(|a| a.pos() == b's' && a.case() == b'n').map(|a| a.sex() == b'p'))
}

pub(super) fn is_verb(word: &str) -> bool {
    readings(word).iter().any(|a| a.pos() == b'v')
}

pub(super) fn known(word: &str) -> bool {
    static OTHER: OnceLock<Vec<&str>> = OnceLock::new();
    !word.is_ascii() && (!readings(word).is_empty() || OTHER.get_or_init(|| dictionary!("protected.txt").lines().collect()).binary_search(&fold(word).as_ref()).is_ok())
}

fn verb_form(word: &str, target: u8) -> Option<String> {
    let v = readings(word);
    if v.iter().any(|a| a.form.code == [b'v', target]) {
        return None;
    }
    let wanted = unique(v.iter().filter(|a| a.pos() == b'v' && (target == b'i' || a.sex() == b'i' || a.sex().is_ascii_digit())).filter_map(|a| a.change(|code| code == [b'v', target])))?;
    (fold(&wanted) != fold(word)).then_some(wanted)
}

pub(super) fn person(word: &str, person: u8, plural: bool) -> Option<String> {
    if !(1..=3).contains(&person) {
        return None;
    }
    verb_form(word, b'0' + person + if plural { 3 } else { 0 })
}
pub(super) fn infinitive(word: &str) -> Option<String> {
    verb_form(word, b'i')
}

fn nominal(word: &str) -> Option<u8> {
    match word {
        "он" | "который" | "этот" | "тот" => Some(b'm'),
        "она" | "которая" | "эта" | "та" => Some(b'f'),
        "оно" | "которое" => Some(b'n'),
        "они" | "вы" | "мы" | "которые" | "эти" | "те" => Some(b'p'),
        "это" | "то" | "время" | "времени" | "вообще" | "лет" | "я" | "ты" | "что" | "как" | "где" | "когда" | "кто" | "его" | "ее" | "её" | "им" | "их" | "бы" | "было" => {
            None
        }
        _ => unique(readings(word).into_iter().filter(|a| a.pos() == b's' && a.case() == b'n').map(Reading::sex)),
    }
}

fn past(prev: &[&str], forms: &[Reading]) -> Option<String> {
    if !forms.iter().any(|a| a.pos() == b'v' && b"mfnp".contains(&a.sex())) || forms.iter().any(|a| a.pos() != b'v') {
        return None;
    }
    let i = prev.iter().take(4).position(|w| {
        !matches!(
            *w,
            "уже"
                | "тоже"
                | "часто"
                | "сразу"
                | "сегодня"
                | "всё"
                | "вчера"
                | "вновь"
                | "не"
                | "снова"
                | "наконец"
                | "ещё"
                | "еще"
                | "вдруг"
                | "всегда"
                | "обычно"
                | "просто"
                | "давно"
                | "только"
                | "опять"
                | "тогда"
                | "очень"
                | "сейчас"
                | "быстро"
        )
    })?;
    let subject = prev[i];
    let gender = nominal(subject)?;
    if subject != "он" && subject != "она" && subject != "они" && subject != "оно" && subject != "мы" && subject != "вы" && (function_word(subject) || ambiguous_subject(subject)) {
        return None;
    }
    if !b"mfnp".contains(&gender) || forms.iter().any(|a| a.sex() == gender) {
        return None;
    }
    let left = &prev[i + 1..];
    if left.first().is_some_and(|w| {
        matches!(*w, "и" | "или" | "либо" | "с" | "со" | "это" | "как" | "ни" | "два" | "три" | "четыре" | "много" | "мало" | "несколько" | "сколько" | "пять" | "нет") || preposition(w).is_some()
    }) {
        return None;
    }
    // Avoid mistaking a fronted object for the subject of an inverted sentence.
    if !matches!(subject, "она" | "он" | "они" | "мы" | "вы" | "оно")
        && left.iter().take(3).any(|w| matches!(*w, "я" | "мы" | "ты" | "вы" | "он" | "она" | "они" | "и" | "в" | "на" | "за" | "по" | "с" | "со"))
    {
        return None;
    }
    unique(forms.iter().filter_map(|a| a.change(|c| c == [b'v', gender])))
}

fn preposition(w: &str) -> Option<u8> {
    Some(match w {
        "для"
        | "у"
        | "из"
        | "изо"
        | "от"
        | "ото"
        | "без"
        | "до"
        | "после"
        | "возле"
        | "около"
        | "против"
        | "вместо"
        | "кроме"
        | "вокруг"
        | "среди"
        | "вдоль"
        | "ради"
        | "посреди"
        | "из-за"
        | "из-под"
        | "мимо"
        | "внутри"
        | "вне"
        | "напротив"
        | "вблизи"
        | "насчёт"
        | "насчет"
        | "вследствие"
        | "помимо"
        | "ввиду"
        | "накануне"
        | "путём"
        | "путем"
        | "посредством" => b'g',
        "к" | "ко" | "благодаря" | "вопреки" | "согласно" | "навстречу" => b'd',
        "про" | "через" | "сквозь" => b'a',
        "за" | "под" | "подо" | "с" | "со" | "между" | "над" | "надо" | "перед" | "передо" => b'i',
        "в" | "во" | "на" | "о" | "об" | "обо" => b'l',
        "по" => b'd',
        _ => return None,
    })
}

fn case_ok(pre: &str, c: u8) -> bool {
    preposition(pre) == Some(c)
        || match pre {
            "в" | "во" | "на" | "за" | "под" | "подо" => c == b'a',
            "с" | "со" => c == b'g' || c == b'a',
            "между" => c == b'g',
            "по" => c == b'a' || c == b'l',
            _ => false,
        }
}

pub(super) fn noun_cases(w: &str) -> Vec<u8> {
    readings(w).iter().filter(|a| a.pos() == b's').map(|a| a.case()).collect()
}
pub(super) fn is_noun(word: &str) -> bool {
    readings(word).iter().any(|a| a.pos() == b's')
}
fn deictic(w: &str) -> bool {
    matches!(
        w,
        "одно"
            | "одним"
            | "одной"
            | "одного"
            | "одних"
            | "один"
            | "одна"
            | "при"
            | "этом"
            | "этого"
            | "этим"
            | "этой"
            | "том"
            | "таком"
            | "того"
            | "которой"
            | "которого"
            | "котором"
            | "этими"
            | "этих"
            | "таких"
            | "ранее"
            | "данным"
            | "тем"
            | "своём"
            | "своем"
            | "всем"
            | "настоящем"
            | "люди"
            | "время"
            | "остальное"
            | "всё"
    )
}

fn function_word(w: &str) -> bool {
    matches!(
        w,
        "из" | "на"
            | "от"
            | "об"
            | "изо"
            | "не"
            | "нет"
            | "бы"
            | "чтобы"
            | "чтоб"
            | "что"
            | "да"
            | "как"
            | "если"
            | "или"
            | "но"
            | "где"
            | "всё"
            | "все"
            | "со"
            | "уж"
            | "за"
            | "по"
            | "то"
            | "же"
            | "перед"
            | "при"
            | "до"
            | "под"
            | "даже"
            | "там"
            | "во"
            | "про"
            | "без"
            | "для"
            | "наверное"
            | "это"
            | "так"
            | "только"
            | "были"
            | "уже"
            | "ли"
            | "о"
            | "лишь"
            | "оно"
            | "мы"
            | "их"
            | "вы"
            | "они"
            | "вот"
            | "кто"
            | "ему"
            | "ей"
            | "её"
            | "мне"
            | "ещё"
            | "его"
            | "ну"
    )
}

fn governor(w: &str) -> Option<u8> {
    preposition(w).or(match w {
        "несколько" | "столько" | "немало" | "сколько" | "мало" | "много" | "хватило" | "хватает" | "достиг" | "достигли" | "нет" | "требует" | "избежать" | "лишился" => {
            Some(b'g')
        }
        "помог" | "помогла" | "помочь" | "помогает" | "помогли" | "позвонил" | "позвонить" | "благодарен" | "рад" | "доверяю" | "доверять" | "верен" => {
            Some(b'd')
        }
        "горжусь" | "гордиться" | "гордится" | "восхищаюсь" | "любуюсь" | "интересуюсь" | "интересуется" | "управляет" | "занимаюсь" | "занимается" => {
            Some(b'i')
        }
        _ => None,
    })
}

fn word_is_month(forms: &[Reading]) -> bool {
    forms.iter().any(|a| {
        matches!(
            a.change(|c| c[0] == b's' && c[2] == b'n').as_deref(),
            Some("январь" | "февраль" | "март" | "апрель" | "май" | "июнь" | "июль" | "август" | "сентябрь" | "октябрь" | "ноябрь" | "декабрь")
        )
    })
}

fn noun_case(prev: &[&str], forms: &[Reading], lex: &super::Lexicon) -> Option<String> {
    let first = *prev.first()?;
    if forms.iter().any(|a| a.pos() != b's') {
        return None;
    }
    // A matching modifier is stronger evidence than an ambiguous preposition.
    let modifier = readings(first);
    if deictic(first) || first.ends_with("ому") && matches!(prev.get(1), Some(&"к")) && word_is_month(forms) {
        return None;
    }
    let has_adj = modifier.iter().any(|a| a.pos() == b'a') && !function_word(first);
    let prep = if has_adj { *prev.get(1)? } else { first };
    let target = governor(prep)?;
    let quantity = matches!(prep, "сколько" | "столько" | "несколько");
    if matches!(prep, "надо" | "путём" | "путем" | "за" | "под" | "подо" | "навстречу" | "между") {
        return None;
    }
    if !has_adj && matches!(prep, "с" | "со") {
        return None;
    }
    if has_adj && (target == b'l' && matches!(prep, "на" | "в" | "во") && !prev.get(2).is_some_and(|w| is_verb(w))) {
        return None;
    }
    if has_adj && !modifier.iter().any(|a| a.pos() == b'a' && a.case() == target) {
        return None;
    }
    if forms.iter().any(|a| case_ok(prep, a.case()) || a.case() == target) {
        return None;
    }
    if matches!(prep, "в" | "на" | "во")
        && !has_adj
        && !prev.get(1).is_some_and(|w| {
            matches!(
                *w,
                "жил"
                    | "жила"
                    | "живу"
                    | "живёт"
                    | "живет"
                    | "работал"
                    | "работала"
                    | "работает"
                    | "стоял"
                    | "лежал"
                    | "были"
                    | "был"
                    | "была"
                    | "было"
                    | "сидел"
                    | "остался"
                    | "осталась"
            )
        })
    {
        return None;
    }
    if prep == "по" && prev.get(1).is_some_and(|w| matches!(*w, "одному" | "два" | "три" | "четыре")) {
        return None;
    }
    if matches!(prep, "о" | "об" | "обо") && prev.iter().skip(1).take(2).any(|w| w.starts_with("удар") || w.starts_with("опер") || w.starts_with("разби") || w.starts_with("спотк"))
    {
        return None;
    }
    let mut best = 0.0f32;
    let mut options = Vec::new();
    for a in forms {
        let sex = if quantity { b'p' } else { a.sex() };
        if has_adj && !modifier.iter().any(|m| m.pos() == b'a' && m.case() == target && m.sex() == sex) {
            continue;
        }
        let Some(value) = a.change(|c| c[0] == b's' && c[1] == sex && c[2] == target) else { continue };
        let base = a.change(|c| c[0] == b's' && c[2] == b'n' && c[1] != b'p').unwrap_or_default();
        let mut weight = lex.words.get(base.as_str()).copied().unwrap_or_default() + lex.words.get(value.as_str()).copied().unwrap_or_default() * 0.4;
        if matches!(sex, b'm' | b'f' | b'n') && base.ends_with("ие") {
            weight += 0.4
        }
        if weight > best + 0.03 {
            best = weight;
            options.clear()
        }
        if weight + 0.03 >= best {
            options.push(value)
        }
    }
    unique(options.into_iter())
}

fn agrees(a: Reading, n: Reading) -> bool {
    a.sex() == n.sex() && a.case() == n.case() && (a.anim() == b'x' || n.anim() == b'x' || a.anim() == n.anim())
}

fn adjective(prev: &[&str], target: &[Reading]) -> Option<String> {
    let word = prev.first()?;
    if deictic(word)
        || matches!(prev.get(1).copied().unwrap_or_default(), "при" | "из-за")
        || function_word(word)
        || word.len() < 6
        || matches!(
            *word,
            "его"
                | "её"
                | "ее"
                | "их"
                | "это"
                | "так"
                | "того"
                | "всего"
                | "более"
                | "многие"
                | "двух"
                | "трёх"
                | "четырёх"
                | "всех"
                | "то"
                | "как"
                | "себе"
                | "тем"
                | "чем"
        )
    {
        return None;
    }
    let left = prev.get(1).copied().unwrap_or_default();
    if left == "всё"
        || left == "все"
        || matches!(
            left,
            "два"
                | "две"
                | "три"
                | "четыре"
                | "обе"
                | "оба"
                | "много"
                | "несколько"
                | "сколько"
                | "пять"
                | "немного"
                | "нет"
                | "или"
                | "и"
                | "ни"
                | "слишком"
        )
    {
        return None;
    }
    let adj = readings(word);
    if !adj.iter().any(|a| a.pos() == b'a') || adj.iter().any(|a| a.pos() != b'a') && !left.is_empty() && governor(left).is_none() && !is_verb(left) {
        return None;
    }
    if target.iter().any(|n| n.pos() != b's') {
        return None;
    }
    let nouns: Vec<_> = target.iter().copied().filter(|n| n.pos() == b's' && (governor(left).is_none() || case_ok(left, n.case()) || governor(left) == Some(n.case()))).collect();
    if nouns.is_empty() || nouns.iter().any(|n| adj.iter().any(|a| agrees(*a, *n))) {
        return None;
    }
    let mut best = 0;
    let mut choices = Vec::new();
    for n in nouns {
        for a in adj.iter().filter(|a| a.pos() == b'a') {
            let score = 1
                + 4 * u8::from(a.case() == n.case())
                + 3 * u8::from(matches!(left, "с" | "со") && n.case() == b'g')
                + 2 * u8::from(a.sex() == n.sex())
                + u8::from(n.case() == b'n' && preposition(left).is_none());
            if score < best {
                continue;
            }
            if let Some(s) = a.change(|c| c.len() == 4 && c[0] == b'a' && c[1] == n.sex() && c[2] == n.case() && (c[3] == b'x' || n.anim() == b'x' || n.anim() == c[3])) {
                if score > best {
                    best = score;
                    choices.clear()
                }
                choices.push(s);
            }
        }
    }
    unique(choices.into_iter()).filter(|s| fold(s) != fold(word))
}

/// Return the number of trailing words to replace and the new, lower-case inflection.
pub(super) fn inflect(before: &str, word: &str, lex: &super::Lexicon) -> Option<(usize, String)> {
    let context = before.trim_end_matches([' ', '\u{a0}', '\u{202f}']).rsplit(['.', ',', '!', '?', ':', ';', '\n', '\r', '…']).next()?.to_lowercase();
    let prev: Vec<_> = context.split_whitespace().rev().take(8).collect();
    let p = *prev.first()?;
    if !p.chars().all(|c| matches!(c, 'а'..='я' | 'ё' | '-')) {
        return None;
    }
    if function_word(word) || matches!(word, "всего" | "всем" | "всех" | "всей") {
        return None;
    }
    if p == "для" && matches!(word, "двоим" | "троим" | "четверым" | "пятерым" | "шестерым" | "семерым") {
        return Some((1, format!("{}х", word.strip_suffix('м')?)));
    }
    let forms = readings(word);
    if forms.iter().any(|a| a.pos() == b'v') {
        if let Some(s) = past(&prev, &forms) {
            return Some((1, s));
        }
    }
    if forms.iter().all(|a| a.pos() == b's') && !forms.is_empty() {
        if matches!(p, "к" | "ко" | "для" | "про" | "без" | "со" | "о" | "об" | "при") && forms.iter().any(|a| case_ok(p, a.case())) {
            return None;
        }
        if prev.get(1).is_some_and(|w| matches!(*w, "угостил" | "угостила" | "угостили" | "угостить" | "снабдил" | "наградил" | "наградили" | "обеспечил"))
            && noun_cases(p).contains(&b'a')
            && forms.iter().all(|a| a.case() != b'i')
        {
            if let Some(s) = forms
                .iter()
                .filter_map(|a| a.change(|code| code[0] == b's' && code[1] == a.sex() && code[2] == b'i'))
                .max_by(|a, b| lex.words.get(a.as_str()).partial_cmp(&lex.words.get(b.as_str())).unwrap_or(std::cmp::Ordering::Equal))
            {
                return Some((1, s));
            }
        }
        if let Some(s) = noun_case(&prev, &forms, lex) {
            return Some((1, s));
        }
        if let Some(s) = adjective(&prev, &forms) {
            return Some((2, s));
        }
    }
    None
}

/// Reconstruct a lost final letter only when the local case or predicate
/// gives positive evidence. An alternative that is already a word is protected.
pub(super) fn finish(lex: &super::Lexicon, before: &str, word: &str) -> Option<String> {
    if !(8..=46).contains(&word.len()) || !word.chars().all(|c| matches!(c, 'а'..='я' | 'ё')) {
        return None;
    }
    let words: Vec<_> = before.split_whitespace().rev().take(3).map(str::to_lowercase).collect();
    let first = words.first()?.as_str();
    let modifier = readings(first);
    let adj = modifier.iter().any(|a| a.pos() == b'a') && !function_word(first);
    let prep = if adj { words.get(1).map_or("", String::as_str) } else { first };
    let expected = governor(prep);
    let past = unique(modifier.iter().filter(|a| a.pos() == b'v' && b"pmfn".contains(&a.sex())).map(|a| a.sex()));
    if expected.is_none() && past.is_none() && !adj {
        return None;
    }
    let mut options = Vec::new();
    for ch in "аеёийоуыьюя".chars() {
        let s = format!("{word}{ch}");
        for r in readings(&s) {
            if r.pos() != b's' {
                continue;
            }
            if adj && !modifier.iter().any(|m| m.pos() == b'a' && agrees(*m, r)) {
                continue;
            }
            let mut weight = lex.words.get(s.as_str()).copied().unwrap_or_default();
            if let Some(c) = expected {
                if c != r.case() {
                    continue;
                }
                if matches!(prep, "на" | "в" | "во")
                    && !adj
                    && !words.get(1).is_some_and(|p| ["игра", "жив", "леж", "сид", "оста", "работ", "наход", "учит", "стоя", "бы", "ходи", "был"].iter().any(|v| p.starts_with(v)))
                {
                    continue;
                }
            } else if let Some(g) = past {
                if r.case() != b'n' || g != r.sex() {
                    continue;
                }
            } else if adj {
                weight += 0.1
            }
            if !options.iter().any(|(w, _)| w == &s) {
                options.push((s.clone(), weight))
            }
        }
    }
    options.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (v, score) = options.first()?;
    (options.len() == 1 || *score > options[1].1 + 0.06).then(|| v.clone())
}

pub(super) fn follows_subject(pronoun: &str, word: &str) -> bool {
    let (person, gender) = match pronoun {
        "я" => (b'1', b'?'),
        "ты" => (b'2', b'?'),
        "он" => (b'3', b'm'),
        "она" => (b'3', b'f'),
        "мы" => (b'4', b'p'),
        "вы" => (b'5', b'p'),
        "они" => (b'6', b'p'),
        _ => return false,
    };
    let v = readings(word);
    !v.is_empty() && v.iter().all(|a| a.pos() == b'v' && (a.sex() == person || a.sex() == gender))
}

pub(super) fn follows_modifier(left: &str, right: &str) -> bool {
    if !matches!(left, "этот" | "эта" | "эти" | "тот" | "та" | "наш" | "наша" | "ваша" | "ваш" | "моя" | "мой" | "твоя" | "твой") {
        return false;
    }
    let adj = readings(left);
    readings(right).iter().any(|n| n.pos() == b's' && adj.iter().any(|a| a.pos() == b'a' && agrees(*a, *n)))
}
