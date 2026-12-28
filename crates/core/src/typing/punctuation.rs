//! Incremental Russian punctuation. Decide only when the word that supplies
//! evidence has just been completed, so an undo survives the next keystroke.
use super::morph::{is_noun, is_verb, noun_cases, subject};

fn pronoun(s: &str) -> bool {
    matches!(s, "я" | "мы" | "он" | "она" | "оно" | "они" | "ты" | "вы")
}

fn preposition(s: &str) -> bool {
    PREPOSITIONS.contains(&s)
}

fn dependent(s: &str) -> bool {
    matches!(s, "если" | "когда" | "пока" | "чтобы" | "хотя" | "поскольку")
}

fn ends(s: &str, suffixes: &[&str]) -> bool {
    suffixes.iter().any(|x| s.ends_with(x))
}

fn predicate(s: &str) -> bool {
    is_verb(s)
        || PREDICATES.contains(&s)
        || ends(s, &["ется", "ются", "утся", "ится", "атся", "ятся", "ился", "ался", "лась", "лось", "лись", "ешь", "ишь", "али", "ала", "или", "ила", "ыло", "ить", "ать", "уть", "еть"])
}

// Verbs and short predicates licensing reported speech or an indirect question.
// "Похож на" or "работает как" alone give no such evidence.
fn reporting(s: &str) -> bool {
    let stem = s.trim_end_matches("сь").trim_end_matches("ся");
    REPORT_STEMS.iter().any(|root| stem.strip_prefix(root).is_some_and(|tail| REPORT_ENDINGS.contains(&tail))) || REPORT_WORDS.contains(&s)
}

fn speech(left: &[&str]) -> bool {
    let Some(&last) = left.last() else { return false };
    if ["мне", "нам", "тебе", "вам", "им", "ему", "ей", "меня", "нас", "тебя", "вас", "его", "ее", "их", "всем", "пожалуйста"].contains(&last) && left.len() > 1
    {
        return reporting(left[left.len() - 2]);
    }
    reporting(last)
}

fn relative(s: &str) -> bool {
    s.strip_prefix("котор").is_some_and(|x| matches!(x, "ая" | "ое" | "ый" | "ые" | "ых" | "ым" | "ыми" | "ую" | "ой" | "ого" | "ом" | "ому"))
}

fn conjunction(left: &[&str], now: &str) -> Option<usize> {
    let n = left.len();
    let prev = *left.last()?;
    if ["и", "или", "либо", "ни", "а", "но", "что", "чтобы", "не", "разве", "ведь", "хоть", "вот", "ну", "да"].contains(&prev) {
        return None;
    }
    if relative(now) {
        // In "за соблюдением которого" the relative pronoun is governed by
        // the preceding noun. A comma between the two would split the group.
        if n >= 2 && preposition(left[n - 2]) && matches!(now, "которых" | "которого" | "которой" | "которому" | "которым") && (noun_cases(prev).contains(&b'i') || prev.ends_with("ием"))
        {
            return None;
        }
        let start = n - usize::from(preposition(prev));
        if start > 0 && !matches!(left[start - 1], "и" | "или" | "в" | "на" | "но" | "а" | "не" | "интересно") {
            return Some(start);
        }
    }
    if preposition(prev) {
        return None;
    }
    if matches!(now, "но" | "зато" | "однако" | "причем" | "хотя" | "поскольку" | "ибо")
        && !matches!(prev, "одно" | "есть" | "маленькое" | "большое" | "никаких" | "все" | "даже" | "только" | "был" | "было" | "были")
    {
        return Some(n);
    }
    if now == "а" && !LETTER_LABELS.contains(&prev) {
        return Some(n);
    }
    // A compound conjunction usually belongs to the subordinate clause as a unit.
    if matches!((prev, now), ("потому", "что") | ("оттого", "что") | ("так", "как") | ("даже", "если") | ("так", "что") | ("прежде", "чем")) && n >= 2 {
        let head = left[n - 2];
        if matches!(head, "и" | "а" | "но" | "или" | "что" | "лишь" | "только" | "не" | "именно" | "либо" | "так")
            || (prev == "так" && matches!(head, "делай" | "делать" | "именно" | "все" | "сделай" | "было" | "же"))
        {
            return None;
        }
        return Some(n - 1);
    }
    // Wait one word to distinguish an indirect question from "как бы",
    // "как раз", and similar particles used within the same clause.
    if n >= 2 && prev == "как" && !matches!(now, "бы" | "раз" | "ни" | "можно" | "никак" | "таковой" | "таковая" | "таковое" | "таковые") && speech(&left[..n - 1])
    {
        return Some(n - 1);
    }
    if QUESTIONS.contains(&now) && speech(left) {
        return Some(n);
    }
    if matches!(
        (prev, now),
        ("там" | "туда" | "место" | "местах" | "месте" | "стране" | "городе" | "мире" | "доме", "где")
            | ("те" | "тот" | "тех" | "тем" | "того" | "тому" | "все" | "всем" | "всех", "кто")
            | ("тот" | "того" | "те" | "тех", "кого")
            | ("такой" | "такая" | "такие" | "таких" | "таким" | "такими", "как")
    ) {
        return Some(n);
    }
    if now == "что" {
        if PARTICLES.contains(&prev) {
            return None;
        }
        if COMPLEMENT_HEADS.contains(&prev) || n >= 2 && matches!(prev, "все" | "такое" | "такого") {
            return Some(n);
        }
    }
    if dependent(now)
        && !["если", "даже", "только", "лишь", "сразу", "давайте", "давай", "зачем", "пока", "еще", "а", "разве", "вдруг", "как", "всегда"].contains(&prev)
        && (left.iter().any(|w| predicate(w)) || matches!(now, "чтобы" | "если") && n >= 2 || imperative(prev))
    {
        return Some(n);
    }
    None
}

fn imperative(s: &str) -> bool {
    IMPERATIVES.contains(&s) || s.chars().count() > 4 && ends(s, &["айте", "яйте", "уй", "яй", "ай", "йтесь"])
}

fn address(s: &str) -> bool {
    ADDRESSES.contains(&s)
}

fn greeting(s: &str) -> bool {
    matches!(s, "привет" | "здравствуйте" | "здравствуй" | "спасибо" | "прощайте" | "прощай" | "салют")
}

fn opening(w: &[&str], capital: bool, title: bool) -> Option<usize> {
    let n = w.len();
    let first = w[0];
    let now = w[n - 1];
    let prev = w[n - 2];
    let who = address(now)
        || (title && (morph_name(now) || (!ends(now, &["у", "ю", "е", "и", "ом", "ем", "ам", "ым", "ах", "ы"]) && !pronoun(now) && !matches!(now, "вас" | "вам" | "тебе" | "нас" | "всех"))));
    if n == 2 {
        if (greeting(first) && who) || (greeting(now) && (address(first) || capital && morph_name(first))) {
            return Some(1);
        }
        if (address(first) || (capital && morph_name(first)))
            && (imperative(now) || (address(first) && (pronoun(now) || matches!(now, "пора" | "идем" | "пойдем" | "начнем" | "продолжим" | "поехали" | "давай" | "давайте" | "пожалуйста" | "хватит"))))
        {
            return Some(1);
        }
        if INTRODUCTORY.contains(&first)
            || matches!(first, "конечно" | "похоже" | "кажется" | "возможно" | "думаю" | "полагаю" | "верно")
                && (pronoun(now) || matches!(now, "нет" | "да" | "все" | "это" | "дело" | "мне" | "нам" | "там" | "тут" | "здесь"))
        {
            return Some(1);
        }
    }
    if n == 3 {
        if matches!(
            (first, prev),
            ("к", "сожалению" | "счастью" | "несчастью" | "слову" | "примеру")
                | ("между", "прочим")
                | ("таким", "образом")
                | ("другими", "словами")
                | ("одним", "словом")
                | ("может", "быть")
                | ("вообще" | "честно" | "мягко" | "иначе" | "проще" | "строго", "говоря")
                | ("скорее", "всего")
                | ("кроме", "того")
        ) && !matches!(now, "что" | "чтобы" | "как" | "и" | "же" | "только" | "или" | "для" | "нас" | "его" | "ее" | "моему" | "похож" | "прав" | "нужен" | "важен")
            && (!matches!((first, prev), ("может", "быть") | ("таким", "образом")) || pronoun(now) || matches!(now, "это" | "мы" | "нам" | "все" | "они"))
        {
            return Some(2);
        }
        if who
            && matches!(
                (first, prev),
                ("доброе", "утро")
                    | ("добрый", "день" | "вечер")
                    | ("спокойной", "ночи")
                    | ("до", "свидания" | "встречи" | "завтра")
                    | ("береги" | "берегите", "себя")
                    | ("большое" | "огромное", "спасибо")
            )
        {
            return Some(2);
        }
    }
    if n == 4
        && matches!((first, w[1]), ("по", "словам" | "мнению" | "данным" | "сообщению" | "оценке"))
        && !title
        && !preposition(now)
        && !adjective(prev)
        && !matches!(now, "и" | "или" | "из" | "в" | "на")
    {
        return Some(3);
    }
    None
}

// Bare capitalisation at a sentence boundary is never evidence for an address.
// Restrict ambiguous imperatives to kinship terms, conventional calls and familiar name forms.
fn morph_name(s: &str) -> bool {
    address(s) || NAMES.contains(&s)
}
fn adjective(s: &str) -> bool {
    ends(s, &["ая", "яя", "ой", "ый", "ий", "ого", "его", "ому", "ему", "ую", "юю", "ое", "ее", "ые", "ие", "ых", "их", "ым", "им", "ом", "ем", "ыми", "ими"])
}
fn participle(s: &str) -> bool {
    ["ая", "яя", "ий", "ый", "ого", "его", "ие", "ые", "ой", "ую", "юю", "их", "ых", "ими", "ыми", "ее", "ое", "ому", "ему", "ей", "ем", "ом", "им", "ым"]
        .iter()
        .any(|x| s.strip_suffix(x).is_some_and(|stem| ends(stem, &["вш", "ющ", "ущ", "ащ", "ящ", "анн", "енн", "янн", "ем", "им"])))
}
fn adverbial(s: &str) -> bool {
    s.chars().count() >= 5 && (ends(s, &["ав", "ив", "ев", "ув", "ыв", "вшись", "ясь", "ойдя", "йдя", "зяв"]) || matches!(s, "взяв" | "лежа" | "сидя" | "стоя" | "сделав" | "придя" | "уйдя" | "глядя"))
}
fn verbal_end(s: &str) -> Option<&'static str> {
    let stem = s.strip_suffix("сь").or_else(|| s.strip_suffix("ся")).unwrap_or(s);
    ["ли", "ло", "ла", "л"].into_iter().find(|suffix| stem.ends_with(suffix) && predicate(stem))
}
fn structure(left: &[&str], now: &str) -> Option<usize> {
    let n = left.len();
    let first = *left.first()?;
    let prev = left[n - 1];
    let action = |w: &str| predicate(w) || imperative(w);
    if (2..=9).contains(&n) && !preposition(prev) && !matches!(prev, "и" | "или" | "не" | "что" | "но" | "то" | "же") {
        let start = usize::from(first == "не");
        if dependent(first) && left[1..].iter().any(|s| predicate(s)) && (pronoun(now) || imperative(now) || matches!(now, "то" | "тогда" | "значит" | "пусть")) {
            return Some(n);
        }
        if adverbial(left[start])
            && !matches!(
                left[start],
                "против"
                    | "заяв"
                    | "состав"
                    | "призыв"
                    | "прилив"
                    | "отлив"
                    | "архив"
                    | "массив"
                    | "устав"
                    | "рукав"
                    | "нрав"
                    | "залив"
                    | "обрыв"
                    | "коллектив"
                    | "пролив"
                    | "срыв"
            )
            && (pronoun(now) || n > start + 1 && (verbal_end(now).is_some() || imperative(now)))
        {
            return Some(n);
        }
    }
    // A noun on its own might still be the object of the first verb.
    // Wait for the second predicate before drawing the clause boundary.
    if (3..=9).contains(&n) && dependent(first) && predicate(now) && !matches!(prev, "и" | "а" | "или") && !preposition(left[n - 2]) {
        if let Some(plural) = subject(prev) {
            // An inverted clause can end in its subject. Require evidence of
            // two independent subjects rather than a person's name in apposition.
            let inverted = n >= 4 && predicate(left[n - 3]) && subject(left[n - 2]).is_some_and(|earlier| earlier != plural);
            if predicate(left[n - 2]) || inverted {
                return Some(n - 1);
            }
        }
    }
    if n >= 3
        && participle(prev)
        && is_noun(left[n - 2])
        && !BEFORE_MODIFIER.contains(&left[n - 2])
        && !preposition(left[n - 2])
        && !adjective(left[n - 2])
        && !predicate(left[n - 2])
        && left[..n - 2].iter().any(|s| predicate(s))
        && (preposition(now) || matches!(now, "им" | "ими" | "нам" | "мной" | "вчера" | "ранее" | "сегодня" | "ночью" | "днем" | "утром" | "вечером"))
    {
        return Some(n - 1);
    }
    if n >= 3 && now == "и" {
        let a = left[n - 2];
        let b = prev;
        let pair = verbal_end(a).is_some_and(|tense| Some(tense) == verbal_end(b));
        let items = ["купить", "купил", "купила", "купили", "купи", "купите", "куплю", "возьми", "взять", "заказать", "закажи", "положи", "принеси", "принесите"].contains(&left[n - 3])
            && !adjective(a)
            && !preposition(a)
            && !matches!(a, "мне" | "нам" | "им" | "ей" | "это" | "его" | "себе" | "еще" | "только" | "также" | "два" | "три" | "другой" | "этот" | "весь")
            && !predicate(a)
            && !predicate(b)
            && !noun_cases(b).contains(&b'g')
            && !preposition(b)
            && !adjective(b)
            && !pronoun(a)
            && !pronoun(b);
        let parallel_subjects = matches!(left[n - 3], "росли" | "были" | "стояли" | "лежали" | "остались" | "появились" | "собрались" | "висели" | "цвели" | "летели")
            && noun_cases(a).contains(&b'n')
            && noun_cases(b).contains(&b'n');
        if pair || items || parallel_subjects {
            return Some(n - 1);
        }
    }
    // Wait for the final list item to disambiguate "области науки и
    // техники": adjacent nouns can be a head and its genitive modifier.
    if n >= 4 && prev == "и" {
        let [governor, a, b] = [left[n - 4], left[n - 3], left[n - 2]];
        if is_verb(governor)
            && !preposition(governor)
            && subject(a) == Some(true)
            && subject(b) == Some(true)
            && subject(now) == Some(true)
            && !adjective(a)
            && !adjective(b)
            && !ends(b, &["ния", "тия", "ции"])
        {
            return Some(n - 2);
        }
    }
    if n >= 4
        && left[n - 2] == "и"
        && pronoun(prev)
        && action(now)
        && !dependent(first)
        && left[..n - 2].iter().any(|s| predicate(s))
        && !matches!(left[n - 3], "мы" | "я" | "ты" | "он" | "она" | "они" | "вы" | "что" | "ни")
    {
        return Some(n - 2);
    }
    None
}

/// Insert a comma before an existing separator, preserving all original bytes.
/// Limit the parser to a single short Russian clause to avoid touching code,
/// protected compounds, or text on the other side of a sentence boundary.
pub(super) fn punctuate(text: &str) -> Option<String> {
    // Remove an isolated separator only when it splits a simple subject and
    // its finite verb or a demonstrative and a matching noun.
    if let Some((prefix, last)) = text.rsplit_once(", ") {
        if !last.is_empty() && last.chars().all(|c| matches!(c, 'а'..='я' | 'ё')) {
            let start = prefix.rsplit(['.', '!', '?', '\n', '\r', '…']).next()?.trim();
            if !start.contains(char::is_whitespace) && !start.contains(',') {
                let left = start.to_lowercase();
                if super::morph::follows_subject(&left, last) || super::morph::follows_modifier(&left, last) {
                    return Some(format!("{prefix} {last}"));
                }
            }
        }
    }
    if !text.ends_with(|c| matches!(c,'а'..='я'|'А'..='Я'|'ё'|'Ё')) {
        return None;
    }
    let clause = text.rsplit(['.', '!', '?', '…', ';', ':', ',', '\n', '\r']).next()?;
    if clause.len() > 768 || clause.contains('\t') {
        return None;
    }
    let parts: Vec<_> = clause.split_whitespace().collect();
    if !(2..=32).contains(&parts.len()) || parts.iter().any(|s| s.len() > 80 || !s.chars().all(|c| matches!(c,'а'..='я'|'А'..='Я'|'ё'|'Ё'|'-')) || s.chars().skip(1).any(char::is_uppercase)) {
        return None;
    }
    let lower: Vec<_> = parts.iter().map(|s| s.to_lowercase().replace('ё', "е")).collect();
    let w: Vec<_> = lower.iter().map(String::as_str).collect();
    let (&now, left) = w.split_last()?;
    let title = parts.last()?.starts_with(char::is_uppercase);
    let boundary = opening(&w, parts[0].starts_with(char::is_uppercase), title).or_else(|| (!title).then(|| conjunction(left, now)).flatten()).or_else(|| structure(left, now))?;
    let right = parts[boundary].as_ptr() as usize - text.as_ptr() as usize;
    let first = parts[boundary - 1];
    let at = first.as_ptr() as usize + first.len() - text.as_ptr() as usize;
    if !matches!(&text[at..right], " " | "\u{a0}" | "\u{202f}") {
        return None;
    }
    let mut out = text.to_owned();
    out.insert(at, ',');
    Some(out)
}

// Lexical classes are lowercased, with ё folded to е.
#[rustfmt::skip]
const PREPOSITIONS: &[&str] = &[
    "в", "во", "на", "у", "без", "при", "из", "от", "к", "ко", "до", "для", "по", "о", "об", "с", "со", "за", "под", "через", "после", "из-за",
    "перед", "над", "между", "про", "вместо", "ради", "среди", "из-под", "около", "возле", "благодаря", "вопреки", "вокруг", "мимо", "кроме",
];
#[rustfmt::skip]
const PREDICATES: &[&str] = &[
    "был", "была", "было", "были", "будет", "будут", "будем", "можно", "нужно", "нельзя", "следует", "надо", "надобно", "хорошо", "плохо",
    "пора", "важно", "стоит", "трудно", "легко", "свободен", "свободна", "свободны", "готов", "готова", "готовы", "хочешь", "идем", "закончу",
];
#[rustfmt::skip]
const REPORT_ENDINGS: &[&str] = &[
    "", "а", "о", "ы", "и", "е", "у", "ю", "ем", "ешь", "ет", "ют", "ете", "ил", "ила", "ило", "или", "ал", "ала", "ало", "али", "л", "ла", "ли",
    "ло", "ит", "ишь", "им", "ат", "ят", "ите", "те", "ть", "ить", "ь", "ьте", "й", "йте", "ен", "ена", "ены",
];
#[rustfmt::skip]
const REPORT_WORDS: &[&str] = &[
    "понял", "поняла", "поняли", "кажется", "видно", "заметно", "понятно", "известно", "ясно", "интересно", "любопытно", "странно",
    "удивительно", "очевидно", "слышно", "неизвестно", "увидел", "вижу", "жаль", "приятно", "рад", "рада", "рады", "здорово", "спасибо", "боюсь",
    "получается", "выходит", "оказалось", "оказывается", "бывает", "решил", "зависит", "понять", "неважно",
];
#[rustfmt::skip]
const LETTER_LABELS: &[&str] = &[
    "буква", "букву", "буквой", "витамин", "витамина", "группа", "группы", "класса", "класс", "пункт", "пункта", "вариант", "варианта", "плана",
    "план", "литерой", "тип", "типа", "серии", "серия", "категория", "категории", "стороны", "сторона", "дом", "корпус",
];
#[rustfmt::skip]
const QUESTIONS: &[&str] = &[
    "что", "чтобы", "когда", "где", "куда", "откуда", "кто", "кем", "сколько", "чей", "кого", "кому", "зачем", "почему", "какой", "какая",
    "какое", "какие", "чем", "чего",
];
#[rustfmt::skip]
const PARTICLES: &[&str] = &[
    "только", "пока", "разве", "есть", "было", "будет", "если", "так", "потому", "оттого", "просто", "хоть", "мало", "чуть", "ли", "почти",
    "едва", "уже", "лишь", "еще", "кое", "за", "про",
];
#[rustfmt::skip]
const COMPLEMENT_HEADS: &[&str] = &[
    "то", "том", "того", "тому", "тем", "факт", "мысль", "причина", "причине", "слухи", "уверенность", "надежда", "впечатление", "чувство",
    "важно", "здорово", "хорошо", "плохо", "обидно", "главное", "жаль", "счастлив", "счастлива", "счастливы", "повезло", "правда", "похоже",
];
#[rustfmt::skip]
const IMPERATIVES: &[&str] = &[
    "иди", "идите", "пойдем", "пойдемте", "идем", "сядь", "дай", "дай-ка", "дайте", "будь", "будьте", "возьми", "посмотри", "скажи", "слушай",
    "стой", "пиши", "напиши", "позвони", "заходи", "подожди", "открой", "закрой", "проверь", "приди", "приходи", "помоги", "пойми", "надень",
    "повтори", "выключи", "включи", "попробуй", "пригласи", "смотри", "покажи", "передай",
];
#[rustfmt::skip]
const ADDRESSES: &[&str] = &[
    "друзья", "друг", "подруга", "ребята", "ребят", "коллеги", "мама", "папа", "мам", "пап", "сынок", "сын", "дочка", "бабушка", "дедушка",
    "брат", "сестра", "дети", "малыш", "малышка", "товарищи", "господа", "граждане", "девочки", "мальчики", "ребенок", "братья", "сестры",
    "любимый", "любимая",
];
#[rustfmt::skip]
const INTRODUCTORY: &[&str] = &[
    "во-первых", "во-вторых", "в-третьих", "в-четвертых", "в-пятых", "по-моему", "по-видимому", "кстати", "итак", "вероятно", "очевидно",
    "наверное", "впрочем", "пожалуй", "по-вашему", "безусловно", "несомненно", "видимо", "разумеется",
];
#[rustfmt::skip]
const NAMES: &[&str] = &[
    "саша", "женя", "юля", "таня", "аня", "маша", "леша", "ваня", "никита", "настя", "катя", "лиза", "оля", "лена", "наташа", "вася", "вова",
    "паша", "миша", "даша", "дима", "егор", "артем", "иван", "сергей", "павел", "андрей", "алексей", "олег", "максим", "александр", "дмитрий",
    "мария", "анна", "дарья", "елена", "наталья", "ирина", "ольга",
];
#[rustfmt::skip]
const BEFORE_MODIFIER: &[&str] = &[
    "не", "и", "или", "а", "был", "есть", "были", "было", "была", "стал", "стали", "уже", "его", "ее", "их", "она", "я", "он", "мы", "они", "ты",
    "вы", "еще", "что", "только", "самый", "самое", "самая",
];
#[rustfmt::skip]
const REPORT_STEMS: &[&str] = &[
    "зна", "дума", "понима", "сказа", "объясн", "расскаж", "напиш", "уточн", "сообщ", "счита", "спрос", "подскаж", "покаж", "скаж", "говор",
    "помн", "забыл", "замет", "видел", "слыш", "ответ", "реши", "представ", "вспомн", "догада", "выясн", "узна", "наде", "повер", "вери", "боя",
    "докаж", "намек", "увер", "волну", "интересу", "чувству", "подум", "заяв", "отмеча", "обеща", "казал", "полага", "смотр", "пиш", "напомн",
    "проверь", "посмотр", "обсуд", "соглас",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(s: &str) -> String {
        let mut text = String::new();
        for word in s.split(' ') {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(word);
            if let Some(fixed) = punctuate(&text) {
                text = fixed;
            }
        }
        text
    }

    #[test]
    fn clause_boundaries_are_contextual() {
        for expected in [
            "Она думает, что пора уходить",
            "Не понимаю, почему молчит телефон",
            "Напомни, когда мы встречаемся",
            "День был ясным, но холодным",
            "Я опоздал, потому что потерял ключи",
            "Это место, в котором растут сосны",
            "Когда закончится дождь, мы вернемся",
            "Прочитав статью, они начали спорить",
            "Во-вторых, нужно сохранить файл",
            "Здравствуйте, Ольга",
            "Расскажи, как ты учишься",
            "Скажите, где выход",
            "Встретимся там, где шумит море",
        ] {
            assert_eq!(typed(&expected.replace(',', "")), expected);
            assert_eq!(typed(expected), expected);
        }
    }

    #[test]
    fn preserves_unambiguous_plain_text() {
        for original in [
            "Есть что почитать",
            "Только что вышли из дома",
            "Они похожи как две капли воды",
            "Я встретил Машу и Петю",
            "Буква а",
            "У нас есть одно но",
            "Скажи спасибо маме",
            "Мама работает дома",
            "Спасибо за приглашение",
            "Я люблю чай и кофе",
            "Я не знаю, что ответить",
            "Он думает  что",
            "Кажется странным",
            "Он видел как бы силуэт",
            "Мы изучали методы измерения и оценки",
            "Она чувствовала себя особенно уверенной в классе",
            "Они говорят об области культуры и искусства",
            "Положение, за соблюдением которого следит отдел",
            "Они встретили слегка уставших от дороги туристов",
            "https://host/test?a=123",
        ] {
            assert_eq!(typed(original), original);
        }
        assert_eq!(punctuate("Мой чат. Я считаю\u{a0}что").as_deref(), Some("Мой чат. Я считаю,\u{a0}что"));
        assert!(punctuate("Скажи\nчто").is_none());
        assert!(punctuate("Я думаю что ты").is_none());
    }
}
