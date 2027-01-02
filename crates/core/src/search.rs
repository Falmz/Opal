//! Ranking for Start and Alt+Tab: accent-blind, forgiving, and fast enough to run on every key.

pub fn fold(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'ą' | 'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
        'ć' | 'ç' | 'č' => 'c',
        'ę' | 'é' | 'è' | 'ê' | 'ë' | 'ě' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ł' => 'l',
        'ń' | 'ñ' | 'ň' => 'n',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' => 'o',
        'ś' | 'š' | 'ß' => 's',
        'ú' | 'ù' | 'û' | 'ü' | 'ů' => 'u',
        'ź' | 'ż' | 'ž' => 'z',
        'ý' | 'ÿ' => 'y',
        'ё' => 'е',
        c => c,
    }
}

/// Higher is better; `None` when `query` does not match. Every query word must match somewhere.
pub fn score(query: &str, name: &str) -> Option<i32> {
    Query::new(query).score(name)
}

/// Fold once per edit, then match the same words against every candidate.
pub struct Query {
    words: Vec<char>,
}

impl Query {
    pub fn new(query: &str) -> Self {
        let words = query.chars().map(|c| if c.is_whitespace() { ' ' } else { fold(c) }).collect();
        Self { words }
    }

    pub fn score(&self, name: &str) -> Option<i32> {
        let name: Vec<char> = name.chars().collect();
        let low: Vec<char> = name.iter().map(|&c| fold(c)).collect();
        let start = |i: usize| i == 0 || !low[i - 1].is_alphanumeric() || (name[i].is_uppercase() && name[i - 1].is_lowercase()) || (low[i].is_ascii_digit() && !low[i - 1].is_ascii_digit());
        let mut total = 0i32;
        let mut any = false;
        for word in self.words.split(|&c| c == ' ').filter(|w| !w.is_empty()) {
            any = true;
            total = total.saturating_add(word_score(word, &low, &start)?);
        }
        any.then_some(total.saturating_sub((low.len() as i32) / 4))
    }
}

fn word_score(q: &[char], low: &[char], start: &dyn Fn(usize) -> bool) -> Option<i32> {
    let n = q.len();
    if n > low.len() {
        return None;
    }
    if low.starts_with(q) {
        return Some((if n == low.len() { 1000 } else { 800 }) + n as i32 * 4);
    }
    let mut best: Option<i32> = None;
    for i in 1..=low.len() - n {
        if low[i..i + n] == *q {
            if start(i) {
                return Some(600 + n as i32 * 4);
            }
            let s = 300 - i.min(40) as i32;
            best = best.max(Some(s + n as i32 * 4));
        }
    }
    if best.is_some() {
        return best;
    }
    // Initials: "vsc" finds Visual Studio Code.
    let initials = (0..low.len()).filter(|&i| low[i].is_alphanumeric() && start(i)).map(|i| low[i]);
    if n >= 2 && initials.take(n).eq(q.iter().copied()) {
        return Some(500 + n as i32 * 4);
    }
    // Letters in order, starting at a word, without big holes.
    if n < 3 {
        return None;
    }
    (0..low.len())
        .filter(|&i| low[i] == q[0] && start(i))
        .filter_map(|s| {
            let (mut at, mut gaps) = (s, 0i32);
            for &c in &q[1..] {
                let next = low[at + 1..].iter().position(|&x| x == c)?;
                gaps += next as i32;
                if gaps > n as i32 {
                    return None;
                }
                at += next + 1;
            }
            Some(200 - gaps * 15)
        })
        .max()
}

/// `yt lofi` and friends. Returns the label and the address.
pub fn shortcut(query: &str) -> Option<(&'static str, String)> {
    let (key, rest) = query.trim().split_once(' ')?;
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    let (name, base) = match key.to_lowercase().as_str() {
        "yt" | "ютуб" => ("YouTube", "https://www.youtube.com/results?search_query="),
        "gh" | "гитхаб" => ("GitHub", "https://github.com/search?q="),
        "вики" | "википедия" => ("Википедия", "https://ru.wikipedia.org/w/index.php?search="),
        "wiki" | "w" if crate::i18n::russian() => ("Википедия", "https://ru.wikipedia.org/w/index.php?search="),
        "wiki" | "w" => ("Wikipedia", "https://en.wikipedia.org/w/index.php?search="),
        "maps" | "карты" => (if crate::i18n::russian() { "Google Карты" } else { "Google Maps" }, "https://www.google.com/maps/search/"),
        "so" => ("Stack Overflow", "https://stackoverflow.com/search?q="),
        "crates" => ("crates.io", "https://crates.io/search?q="),
        _ => return None,
    };
    Some((name, format!("{base}{}", encode(rest))))
}

pub fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// `example.com/x` typed into search is an address, `file.txt` is not.
pub fn as_url(q: &str) -> Option<String> {
    let q = q.trim();
    if q.contains(char::is_whitespace) {
        return None;
    }
    if q.starts_with("https://") || q.starts_with("http://") {
        return (q.len() > 10).then(|| q.to_string());
    }
    let host = q.split('/').next()?;
    let tld = host.rsplit('.').next()?.to_lowercase();
    let known = ["com", "org", "net", "io", "dev", "pl", "ru", "рф", "eu", "de", "uk", "app", "ai", "gg", "tv", "me", "co", "gov", "edu", "xyz", "rs"];
    (host.contains('.') && !host.starts_with('.') && known.contains(&tld.as_str())).then(|| format!("https://{q}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn best<'a>(q: &str, names: &[&'a str]) -> Option<&'a str> {
        names.iter().filter_map(|n| score(q, n).map(|s| (s, *n))).max_by_key(|x| x.0).map(|x| x.1)
    }
    #[test]
    fn prepared_queries_reuse_words_and_preserve_rank_boundaries() {
        let q = Query::new("\tЁЖ\u{a0} ŁÓDŹ \n");
        assert_eq!(q.score("Еж Łódź"), Some(808 + 616 - 1));
        assert_eq!(q.score("Еж"), None);
        assert_eq!(q.score("Łódź Еж"), Some(816 + 608 - 1));
        assert_eq!(Query::new("x").score("x"), Some(1004));
        assert_eq!(Query::new("abc").score("Zabc Abc"), Some(610));
        assert_eq!(Query::new("vsc").score("Visual Studio Code"), Some(508));
        assert_eq!(Query::new(" \t ").score("empty"), None);
    }

    #[test]
    fn ranks() {
        let apps = ["Visual Studio Code", "Discord", "Disk Cleanup", "Microsoft Edge", "Settings", "Źródło", "Paint 3D", "Notepad++", "Steam"];
        assert_eq!(best("disc", &apps), Some("Discord"));
        assert_eq!(best("vsc", &apps), Some("Visual Studio Code"));
        assert_eq!(best("code", &apps), Some("Visual Studio Code"));
        assert_eq!(best("zrodlo", &apps), Some("Źródło"));
        assert_eq!(best("РАСЧЕТ", &["Расчёт", "Заметки"]), Some("Расчёт"));
        assert_eq!(score("ёлка", "ЕЛКА"), score("елка", "ёлка"));
        assert_eq!(best("edge mic", &apps), Some("Microsoft Edge"));
        assert_eq!(best("dscrd", &apps), Some("Discord"));
        assert_eq!(best("qqq", &apps), None);
        assert_eq!(best("", &apps), None);
        assert!(score("steam", "Steam") > score("steam", "Steam Support Center"));
    }
    #[test]
    fn urls_and_shortcuts() {
        assert_eq!(as_url("github.com/x").as_deref(), Some("https://github.com/x"));
        assert_eq!(as_url("пример.РФ").as_deref(), Some("https://пример.РФ"));
        assert_eq!(as_url("example.ru").as_deref(), Some("https://example.ru"));
        assert_eq!(as_url("notes.txt"), None);
        assert_eq!(as_url("hello world.com"), None);
        assert_eq!(shortcut("yt lo fi").unwrap().1, "https://www.youtube.com/results?search_query=lo%20fi");
        assert_eq!(shortcut("Ютуб музыка"), shortcut("yt музыка"));
        assert_eq!(shortcut("вики ёж").unwrap().1, "https://ru.wikipedia.org/w/index.php?search=%D1%91%D0%B6");
        assert_eq!(encode("zażółć"), "za%C5%BC%C3%B3%C5%82%C4%87");
    }
}
