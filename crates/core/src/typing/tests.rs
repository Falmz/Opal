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
