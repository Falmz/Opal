//! English is the source language; the key is the English text itself.
use crate::config::Lang;
use std::collections::HashMap;
#[cfg(not(test))]
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[cfg(not(test))]
static LANGUAGE: AtomicU8 = AtomicU8::new(Lang::En as u8);
// Language-dependent unit tests can run in parallel without changing other tests.
#[cfg(test)]
thread_local! { static LANGUAGE: std::cell::Cell<Lang> = const { std::cell::Cell::new(Lang::En) }; }

pub fn set_language(lang: Lang) {
    let lang = lang.resolve(Lang::En);
    #[cfg(not(test))]
    LANGUAGE.store(lang as u8, Ordering::Relaxed);
    #[cfg(test)]
    LANGUAGE.set(lang);
}

pub fn language() -> Lang {
    #[cfg(not(test))]
    {
        Lang::ALL[LANGUAGE.load(Ordering::Relaxed) as usize]
    }
    #[cfg(test)]
    {
        LANGUAGE.get()
    }
}

pub fn polish() -> bool {
    language() == Lang::Pl
}

pub fn russian() -> bool {
    language() == Lang::Ru
}

type Catalog = HashMap<&'static str, &'static str>;
const PL: &str = include_str!("pl.txt");
const RU: &str = include_str!("ru.txt");

fn table(lang: Lang) -> Option<&'static Catalog> {
    static POLISH: OnceLock<Catalog> = OnceLock::new();
    static RUSSIAN: OnceLock<Catalog> = OnceLock::new();
    let (table, input) = match lang {
        Lang::Pl => (&POLISH, PL),
        Lang::Ru => (&RUSSIAN, RU),
        _ => return None,
    };
    Some(table.get_or_init(|| input.lines().filter_map(|line| line.split_once(" = ")).collect()))
}

pub fn tr(en: &'static str) -> &'static str {
    table(language()).and_then(|t| t.get(en).copied()).unwrap_or(en)
}
pub fn known(en: &str) -> bool {
    [Lang::Pl, Lang::Ru].into_iter().all(|lang| table(lang).is_some_and(|t| t.contains_key(en)))
}

/// Russian uses the singular after 21, 31, ... while Polish only uses it after 1.
pub fn plural(n: u64, one: &str, many: &str, pl: [&str; 3], ru: [&str; 3]) -> String {
    let few = (2..=4).contains(&(n % 10)) && !(12..=14).contains(&(n % 100));
    let word = match language() {
        Lang::Ru if n % 10 == 1 && n % 100 != 11 => ru[0],
        Lang::Ru if few => ru[1],
        Lang::Ru => ru[2],
        Lang::Pl if n == 1 => pl[0],
        Lang::Pl if few => pl[1],
        Lang::Pl => pl[2],
        _ if n == 1 => one,
        _ => many,
    };
    format!("{n} {word}")
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const MONTHS_PL: [&str; 12] = ["stycznia", "lutego", "marca", "kwietnia", "maja", "czerwca", "lipca", "sierpnia", "września", "października", "listopada", "grudnia"];
const MONTHS_PL_NOM: [&str; 12] = ["Styczeń", "Luty", "Marzec", "Kwiecień", "Maj", "Czerwiec", "Lipiec", "Sierpień", "Wrzesień", "Październik", "Listopad", "Grudzień"];
const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const DAYS_PL: [&str; 7] = ["poniedziałek", "wtorek", "środa", "czwartek", "piątek", "sobota", "niedziela"];
const SHORT_PL: [&str; 7] = ["pon.", "wt.", "śr.", "czw.", "pt.", "sob.", "niedz."];
const MONTHS_RU: [&str; 12] = ["января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря"];
const MONTHS_RU_NOM: [&str; 12] = ["Январь", "Февраль", "Март", "Апрель", "Май", "Июнь", "Июль", "Август", "Сентябрь", "Октябрь", "Ноябрь", "Декабрь"];
const DAYS_RU: [&str; 7] = ["понедельник", "вторник", "среда", "четверг", "пятница", "суббота", "воскресенье"];
const SHORT_RU: [&str; 7] = ["пн", "вт", "ср", "чт", "пт", "сб", "вс"];

pub fn weekday(w: usize) -> &'static str {
    match language() {
        Lang::Ru => DAYS_RU[w % 7],
        Lang::Pl => DAYS_PL[w % 7],
        _ => DAYS[w % 7],
    }
}
pub fn weekday_short(w: usize) -> &'static str {
    match language() {
        Lang::Ru => SHORT_RU[w % 7],
        Lang::Pl => SHORT_PL[w % 7],
        _ => &DAYS[w % 7][..3],
    }
}
pub fn month(m: u8) -> &'static str {
    let i = (m.max(1) as usize - 1) % 12;
    match language() {
        Lang::Ru => MONTHS_RU_NOM[i],
        Lang::Pl => MONTHS_PL_NOM[i],
        _ => MONTHS[i],
    }
}
/// Polish names of days are written small, but not at the beginning of a line.
pub fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
}
/// `Thursday, December 24` / `czwartek, 24 grudnia`.
pub fn long_date(d: crate::date::Date) -> String {
    let i = (d.m.max(1) as usize - 1) % 12;
    match language() {
        Lang::Ru => format!("{}, {} {}", weekday(d.weekday()), d.d, MONTHS_RU[i]),
        Lang::Pl => format!("{}, {} {}", weekday(d.weekday()), d.d, MONTHS_PL[i]),
        _ => format!("{}, {} {}", weekday(d.weekday()), MONTHS[i], d.d),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plurals_and_dates() {
        let p = ["plik", "pliki", "plików"];
        let f = |n| plural(n, "file", "files", p, ["файл", "файла", "файлов"]);
        assert_eq!((f(1), f(2)), ("1 file".into(), "2 files".into()));
        set_language(Lang::Pl);
        assert_eq!((0..7).map(|d| capital(weekday(d))).collect::<String>(), "PoniedziałekWtorekŚrodaCzwartekPiątekSobotaNiedziela");
        assert_eq!([f(1), f(3), f(5), f(12), f(22)], ["1 plik", "3 pliki", "5 plików", "12 plików", "22 pliki"].map(String::from));
        assert_eq!(long_date(crate::date::Date::new(2026, 12, 24)), "czwartek, 24 grudnia");
        set_language(Lang::Ru);
        assert_eq!(
            [f(0), f(1), f(3), f(5), f(11), f(14), f(21), f(22), f(111), f(124)],
            ["0 файлов", "1 файл", "3 файла", "5 файлов", "11 файлов", "14 файлов", "21 файл", "22 файла", "111 файлов", "124 файла"].map(String::from)
        );
        assert_eq!(long_date(crate::date::Date::new(2026, 12, 24)), "четверг, 24 декабря");
        assert_eq!((month(5), weekday_short(6), capital(weekday(1))), ("Май", "вс", "Вторник".into()));
        assert_eq!(tr("Settings"), "Настройки");
        set_language(Lang::En);
        assert_eq!(long_date(crate::date::Date::new(2026, 12, 24)), "Thursday, December 24");
    }

    #[test]
    fn catalogs_have_the_same_keys_and_placeholders() {
        for (lang, text) in [(Lang::Pl, PL), (Lang::Ru, RU)] {
            let catalog = table(lang).unwrap();
            assert_eq!(catalog.len(), text.lines().count(), "duplicate or malformed line in {lang:?}");
            for (key, value) in catalog {
                assert!(known(key) && !value.trim().is_empty(), "{lang:?} {key}");
                assert_eq!(key.matches("{}").count(), value.matches("{}").count(), "{lang:?} {key}");
            }
        }
    }
}
