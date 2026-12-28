//! Russian present/future agreement and reflexive infinitives.
//! Only the last token is editable here. Earlier words supply evidence, not edits.

use super::morph;

#[derive(Clone, Copy)]
struct Subject {
    person: u8,
    plural: bool,
}

fn adverb(w: &str) -> bool {
    matches!(
        w,
        "не" | "уже"
            | "ещё"
            | "еще"
            | "тоже"
            | "также"
            | "же"
            | "снова"
            | "опять"
            | "теперь"
            | "часто"
            | "иногда"
            | "редко"
            | "всегда"
            | "никогда"
            | "обычно"
            | "скоро"
            | "завтра"
            | "сегодня"
            | "сейчас"
            | "вместе"
            | "потом"
            | "сразу"
            | "просто"
            | "очень"
            | "быстро"
            | "хорошо"
            | "плохо"
            | "успешно"
            | "сами"
            | "сам"
            | "сама"
            | "здесь"
            | "там"
            | "больше"
            | "меньше"
            | "сначала"
            | "заранее"
            | "вовремя"
            | "наконец"
            | "обязательно"
            | "точно"
            | "действительно"
    )
}

/// Words are ordered from the cursor backwards. Don't scan through arbitrary
/// intervening words or try to join clauses across a comma.
fn skip_adverbs<'a>(mut words: &'a [&'a str]) -> &'a [&'a str] {
    for _ in 0..3 {
        if !words.first().is_some_and(|w| adverb(w)) {
            break;
        }
        words = &words[1..];
    }
    words
}

fn expects_infinitive(word: &str) -> bool {
    if matches!(
        word,
        "надо"
            | "нужно"
            | "нельзя"
            | "можно"
            | "необходимо"
            | "пора"
            | "следует"
            | "удаётся"
            | "удается"
            | "удалось"
            | "придётся"
            | "придется"
            | "пришлось"
            | "важно"
            | "хочется"
            | "хотелось"
            | "должен"
            | "должна"
            | "должны"
            | "должно"
            | "вынужден"
            | "вынуждена"
            | "вынуждены"
            | "готов"
            | "готова"
            | "готовы"
            | "буду"
            | "будешь"
            | "будет"
            | "будем"
            | "будете"
            | "будут"
            | "чтобы"
            | "чтоб"
    ) {
        return true;
    }
    // With no punctuation "может" can also introduce uncertainty.
    if word == "может" {
        return false;
    }
    matches!(
        morph::infinitive(word).as_deref(),
        Some(
            "хотеть"
                | "захотеть"
                | "мочь"
                | "смочь"
                | "решить"
                | "решать"
                | "собираться"
                | "пытаться"
                | "попытаться"
                | "пробовать"
                | "попробовать"
                | "стараться"
                | "постараться"
                | "успеть"
                | "планировать"
                | "суметь"
                | "начать"
                | "начинать"
                | "продолжать"
                | "перестать"
                | "учиться"
                | "научиться"
                | "обещать"
                | "пообещать"
                | "намереваться"
                | "отказаться"
                | "бояться"
                | "любить"
                | "мечтать"
                | "предпочитать"
                | "предлагать"
                | "предложить"
        )
    )
}

fn simple_subject(words: &[&str]) -> Option<Subject> {
    let (&head, older) = skip_adverbs(words).split_first()?;
    // Two subjects or a prepositional group cannot be resolved locally.
    if matches!(older.first(), Some(&("и" | "или" | "либо" | "с" | "со" | "у" | "к" | "в" | "на" | "за" | "про" | "через" | "под" | "по" | "от" | "для" | "из" | "о")))
    {
        return None;
    }
    let (person, plural) = match head {
        "я" => (1, false),
        "мы" => (1, true),
        "ты" => (2, false),
        "вы" => (2, true),
        "он" | "она" | "оно" => (3, false),
        "они" => (3, true),
        // Short predicates and nouns that can license an infinitive on their own.
        "может"
        | "стоит"
        | "способен"
        | "способна"
        | "способны"
        | "рад"
        | "рада"
        | "рады"
        | "время"
        | "способ"
        | "шанс"
        | "цель"
        | "план"
        | "желание"
        | "привычка"
        | "возможность"
        | "решение"
        | "попытка"
        | "просьба"
        | "задача"
        | "повод"
        | "причина"
        | "право"
        | "намерение"
        | "стремление"
        | "обязанность"
        | "необходимость"
        | "смысл"
        | "любовь"
        | "мечта"
        | "охота"
        | "сила"
        | "силы"
        | "трудно"
        | "легко"
        | "пора"
        | "срок" => return None,
        noun => {
            // An object before an infinitive is not its subject ("учить детей плавать").
            if older.iter().take(2).any(|w| matches!(*w, "я" | "ты" | "он" | "они" | "мы" | "вы" | "она" | "оно") || morph::is_verb(w) || matches!(*w, "чтобы" | "надо" | "нужно"))
            {
                return None;
            }
            let explicit = older.first().filter(|w| matches!(**w, "наш" | "мой" | "его" | "её" | "ее" | "этот" | "ваш" | "эта" | "твоя" | "моя" | "наша" | "эти" | "наши" | "мои" | "ваши" | "твои"));
            let plural = if let Some(det) = explicit.filter(|_| morph::noun_cases(noun).contains(&b'n')) {
                matches!(*det, "эти" | "наши" | "мои" | "ваши" | "твои")
            } else {
                morph::subject(noun)?
            };
            (3, plural)
        }
    };
    Some(Subject { person, plural })
}

fn finite_shape(word: &str) -> bool {
    let stem = word.strip_suffix("ся").or_else(|| word.strip_suffix("сь")).unwrap_or(word);
    ["у", "ю", "ешь", "ёшь", "ишь", "ет", "ёт", "ит", "ем", "ём", "им", "ете", "ёте", "ите", "ут", "ют", "ат", "ят"].iter().any(|suffix| stem.ends_with(suffix))
}

fn subject(words: &[&str]) -> Option<Subject> {
    let words = skip_adverbs(words);
    let Some((&"и", previous)) = words.split_first() else { return simple_subject(words) };
    // A second predicate can share the subject. Verify that the first
    // predicate actually agrees before carrying it over a short complement.
    for (i, &predicate) in previous.iter().take(3).enumerate() {
        if predicate.ends_with("ть") || predicate.ends_with("ться") || predicate.ends_with("ти") && morph::is_verb(predicate) {
            return None;
        }
        if finite_shape(predicate) && morph::is_verb(predicate) {
            let subject = simple_subject(&previous[i + 1..])?;
            if morph::person(predicate, subject.person, subject.plural).is_some_and(|w| w.replace('ё', "е") != predicate.replace('ё', "е")) {
                return None;
            }
            return Some(subject);
        }
    }
    None
}

fn spelling(word: &str) -> Option<String> {
    if let Some(ending) = word.strip_prefix("прийд") {
        if matches!(ending, "у" | "ешь" | "ёшь" | "ет" | "ёт" | "ем" | "ём" | "ете" | "ёте" | "ут") {
            return Some(format!("прид{ending}"));
        }
    }
    let known = match word {
        "хочю" => "хочу",
        "хочат" => "хотят",
        "хочем" => "хотим",
        "хочете" => "хотите",
        "выйграть" => "выиграть",
        "придти" => "прийти",
        "ложить" => "класть",
        _ => {
            let stem = word.strip_suffix("ся").unwrap_or(word);
            if ["еш", "ёш", "иш"].iter().any(|suffix| stem.ends_with(suffix)) && !morph::is_verb(word) {
                let tail = &word[stem.len()..];
                let fixed = format!("{stem}ь{tail}");
                return morph::is_verb(&fixed).then_some(fixed);
            }
            return None;
        }
    };
    Some(known.into())
}

pub(super) fn verb(before: &str, word: &str) -> Option<String> {
    if word.len() < 4 || !word.chars().all(|c| matches!(c, 'а'..='я' | 'ё')) {
        return None;
    }
    let typo = spelling(word);
    let token = typo.as_deref().unwrap_or(word);
    let reflexive = token.ends_with("тся") || token.ends_with("ться");
    if !(reflexive || finite_shape(token) && morph::is_verb(token)) {
        return typo;
    }
    let clause = before.rsplit(['.', ',', ':', ';', '?', '!', '\n', '\r', '…', '—', '«', '»', '"', '(', ')']).next()?;
    let lower: Vec<_> = clause.split_whitespace().rev().take(8).map(str::to_lowercase).collect();
    let words: Vec<_> = lower.iter().map(String::as_str).collect();
    let nearby = skip_adverbs(&words);
    let nearby = if token == "нравиться" && nearby.first() == Some(&"это") { skip_adverbs(&nearby[1..]) } else { nearby };
    let Some(&prev) = nearby.first() else { return typo };
    if reflexive && (expects_infinitive(prev) || matches!(prev, "были" | "был" | "была" | "было") && nearby.get(1).is_some_and(|s| expects_infinitive(s))) {
        if token.ends_with("ться") {
            return typo;
        }
        return morph::infinitive(token).filter(|s| s.ends_with("ться") && s != word).or(typo);
    }
    let target = if matches!(prev, "мне" | "тебе" | "ей" | "ему" | "нам" | "вам" | "им") && matches!(token, "нравиться" | "хотеться" | "сниться") {
        // A dative can also be the object of an infinitive ("хочу ей нравиться").
        if skip_adverbs(&nearby[1..]).first().is_some_and(|w| expects_infinitive(w) || matches!(*w, "может" | "стоит" | "должны")) {
            return typo;
        }
        Subject { person: 3, plural: false }
    } else if let Some(subject) = subject(&words) {
        subject
    } else {
        return typo;
    };
    if !reflexive && !matches!(prev, "я" | "мы" | "ты" | "вы" | "он" | "она" | "оно" | "они" | "и") && (nearby.get(1).is_some_and(|w| morph::is_verb(w)) || !morph::noun_cases(token).is_empty())
    {
        return typo;
    }
    if !reflexive
        && matches!(prev, "ребята" | "друзья" | "коллеги" | "девочки" | "мальчики" | "товарищи" | "братья" | "господа")
        && (token.ends_with("ём") || token.ends_with("ем") || token.ends_with("им") || token.ends_with("те"))
    {
        return typo;
    }
    let mut fixed = morph::person(token, target.person, target.plural);
    // A soft sign may have been inserted into an already finite form.
    if fixed.is_none() && reflexive && !morph::is_verb(token) {
        if let Some(stem) = token.strip_suffix("ться") {
            let short = format!("{stem}тся");
            if morph::is_verb(&short) {
                fixed = morph::person(&short, target.person, target.plural).or(Some(short));
            }
        }
    }
    fixed.filter(|s| s.replace('ё', "е") != word.replace('ё', "е")).or(typo)
}

#[cfg(test)]
mod tests {
    use super::verb;

    #[test]
    fn distinguishes_predicate_and_infinitive_complement() {
        for (context, word, result) in [
            ("Участник ", "готовиться", "готовится"),
            ("Ей надо обязательно ", "торопится", "торопиться"),
            ("Ты ", "пишеш", "пишешь"),
            ("Она ", "прийдёт", "придёт"),
            ("Он ", "учиться", "учится"),
            ("Они ", "работает", "работают"),
            ("Нам ", "нравиться", "нравится"),
            ("Он работает и ", "отдыхают", "отдыхает"),
        ] {
            assert_eq!(verb(context, word).as_deref(), Some(result), "{context}{word}");
        }
    }

    #[test]
    fn leaves_ambiguous_or_already_valid_forms_alone() {
        for (context, word) in [
            ("Он хочет ", "учиться"),
            ("Он хочет ей ", "нравиться"),
            ("Я хочу вернуться и ", "учиться"),
            ("Она будет ", "заниматься"),
            ("Он и я ", "работаем"),
            ("Может ", "получиться"),
            ("Это отличная возможность ", "научиться"),
            ("Мои друзья ", "учатся"),
            ("Я думаю, ", "справится"),
            ("Мы ", "пришли"),
            ("Маша и Антон ", "встретятся"),
            ("Нужно ", "стараться"),
            ("Его мечта ", "научиться"),
            ("", "заниматься"),
        ] {
            assert_eq!(verb(context, word), None, "{context}{word}");
        }
    }
}
