//! Conservative exceptions for grammatically valid words that look like typos.
//! Run spelling checks on lowercase tokens. Grammatical replacements are checked
//! separately, so a valid word can still be inflected in an unambiguous context.

use super::morph;

fn clause(before: &str) -> &str {
    before.rsplit(['.', '!', '?', ';', ':', '…', '\n', '\r']).next().unwrap_or_default()
}

// Imperatives are absent from the indicative-only verb index. Check that the
// same stem has a real finite form, including spelling alternations such as
// "принеси" / "принесёшь". Do not classify a token by its suffix alone.
fn command(word: &str) -> bool {
    let base = word.strip_suffix("сь").or_else(|| word.strip_suffix("ся")).unwrap_or(word);
    let base = base.strip_suffix("те").unwrap_or(base);
    let Some(stem) = base.strip_suffix(['й', 'и', 'ь']) else { return false };
    if stem.chars().count() < 3 {
        return false;
    }
    let reflexive = if word.ends_with("сь") || word.ends_with("ся") { "ся" } else { "" };
    // A velar may alternate in the second person (береги, бережёшь, берегут).
    if stem.ends_with(['г', 'к']) && morph::is_verb(&format!("{stem}ут{reflexive}")) {
        return true;
    }
    if base.ends_with('й') && morph::is_verb(&format!("{stem}ю{reflexive}")) {
        return true;
    }
    if let Some(s) = base.strip_suffix("ей") {
        if morph::is_verb(&format!("{s}ью{reflexive}")) {
            return true;
        }
    }
    // The dictionary already folds ё into е for lookup.
    ["ешь", "ишь"].iter().any(|s| morph::is_verb(&format!("{stem}{s}{reflexive}")))
}

pub(super) fn keep_spelling(before: &str, word: &str) -> bool {
    if word.is_ascii() || !word.chars().all(|c| matches!(c, 'а'..='я' | 'ё')) {
        return false;
    }
    let context = clause(before).to_lowercase();
    // Nearby Ukrainian or Belarusian spelling is evidence that Russian-only
    // dictionary searches would change a word in another language.
    if context.split_whitespace().rev().take(3).any(|w| w.contains(['і', 'І', 'ї', 'Ї', 'є', 'Є', 'ґ', 'Ґ', 'ў', 'Ў'])) {
        return true;
    }
    if context
        .split_whitespace()
        .rev()
        .take(6)
        .filter(|w| matches!(*w, "де" | "це" | "ти" | "чи" | "що" | "вже" | "зараз" | "тоді" | "вони" | "також" | "дуже" | "але" | "тут" | "ще" | "чому" | "проте"))
        .count()
        >= 2
    {
        return true;
    }
    // Borrowed stems are productive in chats, especially in Russian
    // imperatives and verbs formed with colloquial suffixes.
    let chat_verb = word.chars().count() >= 5
        && [
            "нул",
            "нули",
            "нула",
            "анул",
            "нись",
            "рись",
            "ни",
            "ай",
            "айте",
            "уйте",
            "ьюй",
            "шей",
            "лей",
            "бей",
            "пей",
            "вей",
            "грей",
            "пой",
            "строй",
            "лись",
            "нулось",
            "улся",
            "имся",
            "шься",
            "ируй",
            "ануло",
            "анули",
        ]
        .iter()
        .any(|s| word.ends_with(s))
        && (before.trim().is_empty() || context.split_whitespace().next_back().is_some_and(|s| matches!(s, "не" | "ну" | "да" | "и" | "или" | "а" | "только")));
    command(word)
        || ["пере", "до", "за", "по", "под", "раз", "от", "при", "с"].iter().any(|p| word.strip_prefix(p).is_some_and(command))
        || chat_verb
        || (word.chars().count() >= 7
            && [
                "ист",
                "исты",
                "щик",
                "щики",
                "изм",
                "инг",
                "ика",
                "олог",
                "логия",
                "атор",
                "изация",
                "юзер",
                "ологи",
                "лер",
                "еры",
                "ологов",
                "истам",
                "щику",
                "юрист",
                "граф",
                "фил",
                "мейкер",
                "плеер",
                "фон",
            ]
            .iter()
            .any(|s| word.ends_with(s)))
}

pub(super) fn preserve(before: &str, word: &str, proposed: &str) -> bool {
    if word == proposed || word.is_ascii() {
        return false;
    }
    let context = clause(before).rsplit(',').next().unwrap_or_default().to_lowercase();
    let mut parts = context.split_whitespace().rev();
    let Some(prev) = parts.next() else { return false };

    // Repeated noun pairs often have fixed case ("слово в слово").
    if matches!(prev, "в" | "на" | "о" | "за" | "об" | "под") && parts.next() == Some(word) {
        return true;
    }
    // A third-person pronoun is unambiguous. An inanimate noun may instead
    // be the fronted direct object, as in "Доклад подготовлю завтра" or
    // "Билет купили вчера". Don't impose third-person singular in that case.
    if !morph::is_verb(word) || !morph::is_verb(proposed) {
        return false;
    }
    if word.ends_with("лось") && !matches!(prev, "он" | "она" | "они" | "мы" | "вы" | "я" | "ты") && parts.next().is_some_and(|w| !morph::known(w)) {
        return true;
    }
    let cases = morph::noun_cases(prev);
    if !cases.contains(&b'n') || !cases.contains(&b'a') {
        return false;
    }
    if word.ends_with("ли") && morph::follows_subject("они", word) {
        return true;
    }
    // Only non-reflexive forms can take an accusative object here.
    !word.ends_with("сь") && !word.ends_with("ся") && ["я", "ты", "мы", "вы"].iter().any(|p| morph::follows_subject(p, word))
}

// Avoid rewriting unfamiliar names in lists, titles or medication names.
// A rare token following a conjunction is weak evidence for an automatic edit.
pub(super) fn unusual_context(before: &str, word: &str, usage: Option<u16>) -> bool {
    let mut prior = before.split_whitespace().rev();
    let Some(prev) = prior.next() else { return false };
    let prev = prev.to_lowercase();
    if matches!(
        prev.as_str(),
        "выписал"
            | "выписали"
            | "выписала"
            | "прописал"
            | "прописали"
            | "прописала"
            | "принимаю"
            | "принимает"
            | "лекарство"
            | "таблетки"
            | "дозировка"
            | "препарат"
            | "назначил"
            | "назначила"
            | "назначили"
            | "prescribed"
            | "medication"
            | "dosage"
            | "called"
            | "named"
            | "названием"
            | "именем"
            | "имени"
            | "фамилия"
            | "фамилии"
    ) && usage.is_none_or(|n| n > 600)
    {
        return true;
    }
    let list = matches!(prev.as_str(), "и" | "или" | "and" | "or") || prev.ends_with(',');
    let article = matches!(prev.as_str(), "a" | "an" | "the");
    if usage.is_some_and(|u| u > 560) && word.chars().count() >= 4 && (list || article) && prior.clone().any(|w| w.ends_with(',') || matches!(w, "and" | "or" | "или" | "и")) {
        return true;
    }
    list && usage.is_none_or(|u| u > 600)
        && prior.next().is_some_and(|w| {
            let noun = w.trim_end_matches(',').to_lowercase();
            noun.chars().count() >= 5 && super::context::lookup(&noun).is_none_or(|n| n.count < 5)
        })
}

#[cfg(test)]
mod tests {
    use super::{keep_spelling, preserve};

    #[test]
    fn commands_require_a_real_verb_stem() {
        for word in ["скажи", "открывай", "проверь", "оглянитесь", "принесите", "берегите"] {
            assert!(keep_spelling("Пожалуйста, ", word), "{word}");
        }
        for word in ["чсчсчь", "хлкби", "привт", "напишеш", "wrold"] {
            assert!(!keep_spelling("", word), "{word}");
        }
        assert!(keep_spelling("Він ", "любить"));
        assert!(!keep_spelling("Він уже тут. ", "любить"));
    }

    #[test]
    fn fronted_objects_do_not_override_the_true_subject() {
        assert!(preserve("Билет ", "купили", "купил"));
        assert!(preserve("Доклад ", "подготовлю", "подготовит"));
        assert!(preserve("Письмо ", "отправим", "отправит"));
        assert!(!preserve("Он ", "подготовлю", "подготовит"));
        assert!(!preserve("Моя подруга ", "пришли", "пришла"));
        assert!(!preserve("Соседи ", "уехал", "уехали"));
        assert!(!preserve("Здание ", "разрушилась", "разрушилось"));
        assert!(!preserve("Дорога ", "закончится", "закончатся"));
        assert!(preserve("Слово в ", "слово", "слове"));
        assert!(!preserve("Мы живём в ", "городом", "городе"));
    }
}
