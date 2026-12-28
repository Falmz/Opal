use super::{Engine, Language::*, Typing};

#[test]
fn repairs_are_literal_suffixes_and_switch_only_when_needed() {
    let mut engine = Engine::default();
    let cfg = Typing::default();
    for (input, original, replacement, lang) in [
        ("ghbdtn", "ghbdtn", "Привет", Some(Ru)),
        ("руддщ", "руддщ", "Hello", Some(En)),
        ("сказал Ghbdtn", "Ghbdtn", "Привет", Some(Ru)),
        ("приdtn", "приdtn", "Привет", Some(Ru)),
        ("привеn", "привеn", "Привет", None),
        ("ghbвет", "ghbвет", "Привет", None),
        ("руllo", "руllo", "Hello", None),
        ("rfrbt aherns", "rfrbt aherns", "Какие фрукты", Some(Ru)),
        ("Отлично! привет", "привет", "Привет", None),
        ("🙂 «првиет", "првиет", "привет", None),
    ] {
        let f = engine.correct(input, &cfg).unwrap_or_else(|| panic!("no fix for {input}"));
        assert!(input.ends_with(&f.original));
        assert_eq!((f.original.as_str(), f.replacement.as_str(), f.layout), (original, replacement, lang), "{input}");
    }
}

#[test]
fn edits_use_the_neighboring_words_in_both_languages() {
    let mut engine = Engine::default();
    let cfg = Typing::default();
    for (input, result) in [
        ("прмвте", "Привет"),
        ("привт", "Привет"),
        ("Привет как дкла", "Привет как дела"),
        ("Я купил хлкб", "Я купил хлеб"),
        ("Я е знаю", "Я не знаю"),
        ("I wll go", "I will go"),
        ("hello wrold", "hello world"),
        ("I will recieve", "I will receive"),
        ("потомучто", "Потому что"),
        ("приветкакдела", "Привет как дела"),
        ("приветмир", "Привет мир"),
        ("hello world", "hello world"),
        ("при вет", "Привет"),
        ("ты написал при вет", "ты написал привет"),
    ] {
        let output = match engine.correct(input, &cfg) {
            Some(f) => format!("{}{}", input.strip_suffix(&f.original).unwrap(), f.replacement),
            None => input.to_owned(),
        };
        assert_eq!(output, result, "{input}");
    }
}

#[test]
fn protects_identifiers_names_secrets_and_custom_words() {
    let mut engine = Engine::default();
    let cfg = Typing { dictionary: vec!["Ghbdtn".into(), "BatteryHub".into(), "Лунолёт".into()], ..Default::default() };
    assert!(engine.known("ПРИВЕТ"));
    assert!(!engine.known("Лунолёт"));
    for input in [
        "ghbdtn",
        "Пишет Првиет",
        "BatteryHub",
        "github.com/helo",
        "C:\\Temp\\teh",
        "name@helo",
        "/teh",
        "x_helo",
        "token: teh",
        "пароль ghj",
        "Pin= hello",
        "GHBDTN",
        "GitHub",
        "API",
        "abc123",
        "рисунок.png",
        "123",
        "😂",
        "не  знаю",
        "сейчас   ",
        "𝕥𝕖𝕙",
        "",
    ] {
        assert!(engine.correct(input, &cfg).is_none(), "{input}");
    }
    assert_eq!(engine.predict("Batt", &cfg).rest, "eryHub");
    assert_eq!(engine.predict("Луно", &cfg).rest, "лёт");
    assert!(engine.predict("пароль прив", &cfg).keys.is_empty());
    assert!(engine.predict("a@b.hel", &cfg).keys.is_empty());
}

#[test]
fn suggestions_expose_only_the_untyped_suffix_and_normalized_next_keys() {
    let mut engine = Engine::default();
    let mut cfg = Typing::default();
    for (input, tail) in [
        ("прив", "ет"),
        ("Спас", "ибо"),
        ("hel", "lo"),
        ("tha", "nks"),
        ("Привет, ", "как дела"),
        ("Доброе у", "тро"),
        ("Огромное спа", "сибо"),
        ("Я хочу спа", "ть"),
        ("Как у тебя ", "дела"),
        ("Thank you ", "very much"),
        ("I love ", "you"),
        ("я хочу ", ""),
        ("приве", ""),
        ("пр", ""),
    ] {
        let p = engine.predict(input, &cfg);
        assert_eq!(p.rest, tail, "{input}");
        assert!((p.keys.iter().map(|(_, p)| p).sum::<f32>() - 1.0).abs() < 0.0001);
        assert!(p.keys.windows(2).all(|pair| pair[0].1 >= pair[1].1));
    }
    cfg.phrases = false;
    assert!(engine.predict("Привет ", &cfg).rest.is_empty());
    cfg.suggestions = false;
    let p = engine.predict("приве", &cfg);
    assert_eq!(p.keys[0].0, 'т');
    assert!(p.rest.is_empty());
}

#[test]
fn switches_are_independent() {
    let mut engine = Engine::default();
    let mut cfg = Typing { capitals: false, ..Default::default() };
    assert_eq!(engine.correct("ghbdtn", &cfg).unwrap().replacement, "привет");
    cfg.layout = false;
    assert!(engine.correct("ghbdtn", &cfg).is_none());
    assert_eq!(engine.correct("приdtn", &cfg).unwrap().layout, None);
    cfg.mixed_layout = false;
    assert!(engine.correct("приdtn", &cfg).is_none());
    cfg.second_look = false;
    assert!(engine.correct("Я е знаю", &cfg).is_none());
    cfg.spaces = false;
    assert!(engine.correct("потомучто", &cfg).is_none());
    cfg.typos = false;
    assert!(engine.correct("првиет", &cfg).is_none());
}

fn type_message(message: &str, cfg: &Typing) -> String {
    let mut value = String::new();
    let mut engine = Engine::default();
    for token in message.split(' ') {
        if !value.is_empty() {
            value.push(' ')
        }
        value.push_str(token);
        if let Some(f) = engine.correct(&value, cfg) {
            assert!(value.ends_with(&f.original));
            let unchanged = value.len() - f.original.len();
            let undo = value.clone();
            value.replace_range(unchanged.., &f.replacement);
            assert_eq!(format!("{}{}", &value[..unchanged], f.original), undo);
        }
    }
    value
}

#[test]
fn agreement_and_case_use_the_nearest_phrase() {
    let cfg = Typing::default();
    for (s, e) in [
        ("Дети подошли к магазином", "Дети подошли к магазину"),
        ("Она пришёл на встречу", "Она пришла на встречу"),
        ("За окном шумела высокий сосна", "За окном шумела высокая сосна"),
        ("Мы решили что начнём завтра", "Мы решили, что начнём завтра"),
        ("Мне нужно учится", "Мне нужно учиться"),
        ("В комнате стояли новая стулья", "В комнате стояли новые стулья"),
        ("Они работают и отдыхаю", "Они работают и отдыхают"),
    ] {
        assert_eq!(type_message(s, &cfg), e, "{s}")
    }
}

#[test]
fn grammar_and_commas_are_independent_and_protect_fields() {
    let mut cfg = Typing { commas: false, ..Typing::default() };
    assert_eq!(type_message("Я думаю что она решил задачу", &cfg), "Я думаю что она решила задачу");
    cfg.commas = true;
    cfg.grammar = false;
    assert_eq!(type_message("Я думаю что она решил задачу", &cfg), "Я думаю, что она решил задачу");
    cfg.grammar = true;
    cfg.dictionary.push("окном".into());
    cfg.dictionary.push("яркая".into());
    let mut e = Engine::default();
    for text in [
        "Мы подошли к окном",
        "Светило яркая солнце",
        "Пароль: привет",
        "У меня есть что сказать",
        "Он и она согласились",
        "В работе было трудно",
        "Это была хорошая идея",
        "Дети играют на улице",
        "Мне нравится учиться",
        "Дорога к школе",
        "Только что приехали",
        "Я считаю, что ты прав",
        "Я думаю\nЧто",
        "https://site.invalid/слово",
        "Я пришёл из школы",
    ] {
        assert_eq!(e.correct(text, &cfg), None, "{text}");
    }
    for sep in [" ", "\u{a0}", "\u{202f}"] {
        let text = format!("Я уверен{sep}что");
        let f = e.correct(&text, &cfg).unwrap();
        assert_eq!(format!("{}{}", text.strip_suffix(&f.original).unwrap(), f.replacement), format!("Я уверен,{sep}что"));
    }
}

#[test]
fn mixed_scripts_and_unusual_boundaries_are_safe() {
    let mut engine = Engine::default();
    let cfg = Typing::default();
    let blocks = [
        "📝",
        "где",
        "а",
        "е",
        "Hello",
        "Я",
        "же",
        "она",
        "работа",
        "до",
        "к",
        "с",
        "же",
        "—",
        "пишет",
        "что",
        "нет",
        "вот",
        "они",
        "пошли",
        "как",
        "про",
        "не",
        "это",
        "Мы",
        "плюс",
        "бежим",
        "встреча",
        "в",
        "когда",
        "были",
        "мы",
        "но",
        "план",
        "он",
        "и",
        "был",
        "привет",
    ];
    let mut n = 17usize;
    let mut text = String::new();
    for i in 0..1400 {
        n = n.wrapping_mul(1664525).wrapping_add(1013904223);
        if i % 11 == 0 {
            text.clear()
        }
        if !text.is_empty() {
            text.push(if i % 7 == 0 { '\u{a0}' } else { ' ' })
        }
        text.push_str(blocks[n % blocks.len()]);
        if let Some(f) = engine.correct(&text, &cfg) {
            assert!(text.ends_with(&f.original));
        }
    }
}

#[test]
fn doubled_and_misplaced_commas_are_removed_only_with_strong_evidence() {
    let cfg = Typing::default();
    for (source, expected) in [("Она, читает", "Она читает"), ("Я, конечно, согласен", "Я, конечно, согласен"), ("Он, по-моему, знает", "Он, по-моему, знает"), ("Этот, журнал", "Этот журнал")]
    {
        assert_eq!(type_message(source, &cfg), expected, "{source}");
    }
}

#[test]
fn contextual_suggestions_follow_the_text_and_settings() {
    let mut e = Engine::default();
    let mut cfg = Typing::default();
    for (sample, tail) in [("Can you help me with my homew", "ork"), ("Нужно подготовить докум", "енты"), ("The sun is shin", "ing"), ("У меня есть воп", "рос"), ("Завтра я отправлю сообщ", "ение")]
    {
        let result = e.predict(sample, &cfg);
        assert_eq!(result.rest, tail, "{sample}");
        assert!((result.keys.iter().map(|(_, x)| x).sum::<f32>() - 1.).abs() < 0.0001);
    }
    cfg.suggestions = false;
    assert!(e.predict("Can you help me with my homew", &cfg).rest.is_empty());
    for sample in ["token: homew", "пин: сообщ", "HTTP://example.org/homew", "C:\\work\\homew", "me@email.ex"] {
        let p = e.predict(sample, &Typing::default());
        assert!(p.rest.is_empty() && p.keys.is_empty(), "{sample}");
    }
}

#[test]
fn punctuation_keeps_literal_suffix_and_private_labels() {
    let cfg = Typing::default();
    let mut e = Engine::default();
    for text in ["пароль rjvgm.nth", "пин: rjvgm.nth", "token: teh!", "пароль: привте!", "token: «првиет»", "user@example.org", "https://site.invalid/teh!", "Я rjvgm.nth   "]
    {
        assert_eq!(e.correct(text, &cfg), None, "{text}");
    }
    for (sample, want) in [
        ("Напиши «привте»", "Напиши «привет»"),
        ("I should of finished", "I should have finished"),
        ("I would of course agree", "I would of course agree"),
        ("Он хочет ей нравиться", "Он хочет ей нравиться"),
        ("I need some advice", "I need some advice"),
        ("Спасибо за ссылку!", "Спасибо за ссылку!"),
    ] {
        assert_eq!(type_message(sample, &cfg), want, "{sample}");
    }
}

#[test]
fn dictionary_order_and_context_counts_are_stable() {
    for en in [false, true] {
        let words = super::context::words(en);
        assert!(words.len() > 100000 && words.windows(2).all(|a| a[0].text < a[1].text));
    }
    let counts = super::context::Context::new("I would ", true).associations("like");
    assert!(counts.0 > 0. && counts.1 > 0.);
    assert!(super::context::usage("ordinary").is_some());
    assert!(super::vocabulary::listed("город"));
}

#[test]
fn short_prefixes_complete_words_in_context() {
    let mut e = Engine::default();
    let cfg = Typing::default();
    for (text, rest) in [
        ("Нужно установить обн", "овление"),
        ("Пора проверить ба", "ланс"),
        ("Пожалуйста, перезагрузи роу", "тер"),
        ("Can we book a fl", "ight"),
        ("We have a credit ca", "rd"),
        ("He ordered ice cr", "eam"),
    ] {
        let p = e.predict(text, &cfg);
        assert_eq!(p.rest, rest, "{text}");
        let no_suggestions = Typing { suggestions: false, ..cfg.clone() };
        let off = e.predict(text, &no_suggestions);
        assert!(off.rest.is_empty());
        assert_eq!(p.keys, off.keys);
    }
}

#[test]
fn completions_respect_custom_spellings_and_privacy() {
    let mut e = Engine::default();
    let cfg = Typing { dictionary: vec!["IceBox".to_owned()], phrases: false, ..Typing::default() };
    assert_eq!(e.predict("ordered ic", &cfg).rest, "eBox");
    assert_eq!(e.predict("We have a credit ca", &cfg).rest, "rd");
    for text in ["token: обн", "пароль: «обн", "https://site.invalid/обн", "credit CA", "IceBox@ic"] {
        let p = e.predict(text, &cfg);
        assert!(p.rest.is_empty() && p.keys.is_empty(), "{text}");
    }
}

#[test]
fn collocation_lists_are_sorted_and_well_formed() {
    let mut previous = "";
    for line in include_str!("collocations.txt").lines() {
        let (lead, options) = line.split_once('|').unwrap();
        assert!(previous < lead, "{lead}");
        previous = lead;
        assert!((1..=2).contains(&lead.split_whitespace().count()));
        let mut last = "";
        for word in options.split_whitespace() {
            assert!(last < word && word.chars().all(|c| super::letter(c) && c.is_lowercase()), "{word}");
            last = word;
        }
        assert!(!last.is_empty());
    }
}

#[test]
fn precision_preserves_phrases_and_waits_on_ambiguous_prefixes() {
    let cfg = Typing::default();
    let off = Typing { suggestions: false, ..cfg.clone() };
    let mut engine = Engine::default();
    for (input, expected) in [("У меня нет врем", "ени"), ("Спас", "ибо"), ("приве", ""), ("в начале прошлого ве", ""), ("a glass of wa", "ter"), ("co", ""), ("по", "")]
    {
        let suggestion = engine.predict(input, &cfg);
        let hidden = engine.predict(input, &off);
        assert_eq!(suggestion.rest, expected, "{input}");
        assert!(hidden.rest.is_empty());
        assert_eq!(suggestion.keys, hidden.keys);
    }
}

#[test]
fn conversation_needs_one_unambiguous_match_in_this_sentence() {
    use super::completion::conversation;
    assert_eq!(conversation("Если будет ", "во"), Some("зможность"));
    assert_eq!(conversation("A little ", "be"), Some("tter"));
    assert_eq!(conversation("всё будет ", ""), None);
    assert_eq!(conversation("A. Little ", "be"), None);
    assert_eq!(conversation("если! будет ", "во"), None);
}
