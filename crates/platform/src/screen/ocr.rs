//! Windows OCR has an engine per language and exposes bounding boxes but
//! not word confidence. Compare observations of the same patch of ink. Never
//! generate a spelling correction or use the user's personal dictionary.
use super::{prepare, valid};
use crate::image::Pixels;
use smooth_core::{config::Lang, typing::Engine};
use windows::core::*;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG};

fn engines(lang: Lang) -> Result<Vec<OcrEngine>> {
    let tags: &[&str] = match lang {
        Lang::Ru => &["ru-RU", "en-US"],
        Lang::Pl => &["pl-PL", "en-US", "ru-RU"],
        _ => &["en-US", "ru-RU"],
    };
    let mut engines: Vec<_> = tags
        .iter()
        .filter_map(|s| {
            let language = Language::CreateLanguage(&HSTRING::from(*s)).ok()?;
            OcrEngine::TryCreateFromLanguage(&language).ok()
        })
        .collect();
    if engines.is_empty() {
        engines.push(OcrEngine::TryCreateFromUserProfileLanguages()?);
    }
    Ok(engines)
}

#[derive(Clone, Debug)]
struct Word {
    text: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}
impl Word {
    fn right(&self) -> f32 {
        self.x + self.w
    }
    fn cy(&self) -> f32 {
        self.y + self.h / 2.
    }
}

fn recognize(engine: &OcrEngine, bitmap: &SoftwareBitmap, frame: &prepare::Frame) -> Result<Vec<Word>> {
    let result = engine.RecognizeAsync(bitmap)?.join()?;
    let scale = frame.scale as f32;
    let pad = frame.pad as f32;
    let mut words = Vec::new();
    for line in result.Lines()? {
        for word in line.Words()? {
            let text = word.Text()?.to_string_lossy();
            if text.trim().is_empty() {
                continue;
            }
            let b = word.BoundingRect()?;
            words.push(Word { text, x: (b.X - pad) / scale, y: (b.Y - pad) / scale, w: b.Width / scale, h: b.Height / scale });
        }
    }
    Ok(words)
}

/// Match by geometry rather than line number. Windows can report separate
/// lines for a number and the words on either side of it.
#[derive(Default)]
struct Row {
    words: Vec<Word>,
    center: f32,
    height: f32,
}
impl Row {
    fn add(&mut self, word: Word) {
        if word.h > self.height {
            self.height = word.h;
            self.center = word.cy();
        }
        self.words.push(word);
    }
}

fn rows(mut words: Vec<Word>) -> Vec<Row> {
    words.sort_by(|a, b| a.cy().total_cmp(&b.cy()));
    let mut out = Vec::<Row>::new();
    for word in words {
        if out.last().is_none_or(|r| word.cy() - r.center > 0.53 * r.height.max(word.h)) {
            out.push(Row::default());
        }
        out.last_mut().unwrap().add(word);
    }
    for line in &mut out {
        line.words.sort_by(|a, b| a.x.total_cmp(&b.x));
    }
    out
}

fn join(words: &[Word]) -> String {
    let mut s = String::new();
    for (i, w) in words.iter().enumerate() {
        if i > 0 {
            let prev = &words[i - 1];
            let close = w.x - prev.right() < 0.22 * w.h.max(prev.h);
            let delimiter = w.text.starts_with([',', '.', ':', '!', '?', ';', ')', ']', '}', '»']) || prev.text.ends_with(['(', '[', '{', '«']);
            let glued = close && (w.text.starts_with(['/', '@', '\\', '-']) || prev.text.ends_with(['/', '@', '\\', '.', '-']));
            let drive = prev.text.len() == 2 && prev.text.starts_with(|c: char| c.is_ascii_alphabetic()) && prev.text.ends_with(':') && w.text.starts_with('\\');
            if !delimiter && !glued && !drive {
                s.push(' ');
            }
        }
        s.push_str(&w.text);
    }
    s
}

fn score(text: &str, lex: &Engine) -> i32 {
    let mut quality = 0;
    for word in text.split_whitespace() {
        let alpha = word.chars().filter(|c| c.is_alphabetic()).count();
        let latin = word.chars().filter(char::is_ascii_alphabetic).count();
        let cyr = word.chars().filter(|&c| matches!(c,'а'..='я'|'А'..='Я'|'ё'|'Ё')).count();
        let digits = word.chars().filter(char::is_ascii_digit).count();
        let len = word.chars().count();
        if cyr > 0 && latin > 0 {
            quality -= 18;
        }
        if cyr > 0 && latin == 0 && cyr == alpha {
            // An English recognizer often reads Russian as mixed-case Latin
            // lookalikes. Prefer real Cyrillic over an unknown transliteration.
            quality += 5;
        }
        if digits > 0 && alpha == 0 {
            quality += 5;
        }
        // A dot or a slash alone is weak evidence of a URL. Mixed-case
        // lookalikes often contain stray punctuation and digits.
        let technical =
            word.contains("://") || word.contains('@') || word.contains('\\') || word.split_once('.').is_some_and(|(a, b)| a.len() >= 2 && b.starts_with(|c: char| c.is_ascii_alphabetic()));
        if technical && cyr == 0 && word.is_ascii() {
            quality += 9;
        }
        if alpha > 2 && !technical {
            if digits > 0 {
                quality -= 10;
            }
            if word.chars().skip(1).any(|c| c.is_uppercase()) && word.chars().any(|c| c.is_lowercase()) {
                quality -= 3;
            }
        }
        for piece in word.split(|c: char| !c.is_alphabetic()).filter(|s| !s.is_empty()) {
            let n = piece.chars().count();
            if (digits == 0 || n > 2) && lex.known(piece) {
                quality += match n {
                    1 => 1,
                    2 => 5,
                    _ => 13,
                };
            } else if n >= 4 && !piece.chars().any(|c| "аеёиоуыэюяaeiouyАЕЁИОУЫЭЮЯAEIOUY".contains(c)) {
                quality -= 5;
            }
        }
        if alpha + digits == 0 && len > 1 {
            quality -= 4;
        }
        if word.contains(['�', '¦', '¤']) {
            quality -= 6;
        }
        quality += (alpha + digits).min(12) as i32;
    }
    quality
}

/// Compare groups of overlapping words. The two languages need not split a
/// URL, a number, or a hyphenated word into the same number of boxes.
fn merge(a: &[Word], b: &[Word], lex: &Engine) -> Vec<Word> {
    // Only use line context to disambiguate isolated letters (a/а,
    // o/о). Long words, including application names, stand on their own.
    let latin_line = [a, b].into_iter().all(|line| {
        let letters = line.iter().flat_map(|w| w.text.chars()).filter(|c| c.is_alphabetic());
        letters.clone().filter(char::is_ascii_alphabetic).count() * 2 > letters.count()
    });
    let rank = |s: &str| {
        let isolated = s.chars().count() == 1 && s.starts_with(char::is_alphabetic);
        score(s, lex) + if isolated && s.is_ascii() == latin_line { 8 } else { 0 }
    };
    let mut result = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let (u, v) = (&a[i], &b[j]);
        let gap = 0.16 * u.w.min(v.w);
        if u.right() <= v.x + gap {
            result.push(u.clone());
            i += 1;
            continue;
        }
        if v.right() <= u.x + gap {
            result.push(v.clone());
            j += 1;
            continue;
        }
        let (start_i, start_j) = (i, j);
        i += 1;
        j += 1;
        loop {
            if i < a.len() && a[i].x + 0.16 * a[i].w.min(b[j - 1].w) < b[j - 1].right() {
                i += 1;
            } else if j < b.len() && b[j].x + 0.16 * b[j].w.min(a[i - 1].w) < a[i - 1].right() {
                j += 1;
            } else {
                break;
            }
        }
        let (left, right) = (&a[start_i..i], &b[start_j..j]);
        let (x, y) = (join(left), join(right));
        let winner = if x != y && rank(&y) > rank(&x) { right } else { left };
        result.extend_from_slice(winner);
    }
    result.extend_from_slice(&a[i..]);
    result.extend_from_slice(&b[j..]);
    result
}

fn reconcile(first: Vec<Word>, second: Vec<Word>, lex: &Engine) -> Vec<Word> {
    if first.is_empty() {
        return second;
    }
    if second.is_empty() {
        return first;
    }
    let mut lines = rows(first);
    for other in rows(second) {
        let index = lines.partition_point(|l| l.center < other.center);
        let dist = |l: &Row| (l.center - other.center).abs();
        let end = (index + 1).min(lines.len());
        let near = lines[index.saturating_sub(1)..end].iter_mut().min_by(|a, b| dist(a).total_cmp(&dist(b)));
        if let Some(line) = near.filter(|l| dist(l) <= 0.5 * l.height.max(other.height)) {
            line.words = merge(&line.words, &other.words, lex);
        } else {
            lines.insert(index, other);
        }
    }
    lines.into_iter().flat_map(|l| l.words).collect()
}

fn scan(engines: &[OcrEngine], frame: &prepare::Frame, lex: &Engine) -> Result<Vec<Word>> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(&frame.pixels)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&writer.DetachBuffer()?, BitmapPixelFormat::Gray8, frame.w as i32, frame.h as i32)?;
    let mut words = Vec::new();
    let mut ok = false;
    for engine in engines {
        if let Ok(observed) = recognize(engine, &bitmap, frame) {
            ok = true;
            words = reconcile(words, observed, lex);
        }
    }
    if !ok {
        return Err(E_FAIL.into());
    }
    Ok(words)
}

// A word on a tile boundary has enough context on both sides of the seam.
// Its centre determines ownership so the copied text contains it only once.
struct Tile {
    from: u32,
    to: u32,
    left: u32,
    right: u32,
}
fn tiles(length: u32, limit: u32, margin: u32) -> Vec<Tile> {
    if length <= limit {
        return vec![Tile { from: 0, to: length, left: 0, right: length }];
    }
    let margin = margin.min(limit / 4);
    let parts = length.div_ceil(limit - 2 * margin);
    let step = length.div_ceil(parts);
    (0..length)
        .step_by(step as usize)
        .map(|left| {
            let right = (left + step).min(length);
            Tile { from: left.saturating_sub(margin), to: (right + margin).min(length), left, right }
        })
        .collect()
}

/// Local recognition only. No clipboard operations, disk or network I/O.
pub fn text(p: &Pixels, lang: Lang) -> Result<String> {
    if !valid(p) {
        return Err(E_INVALIDARG.into());
    }
    let engines = engines(lang)?;
    let limit = OcrEngine::MaxImageDimension()?.min(4096);
    if limit == 0 {
        return Err(E_FAIL.into());
    }
    let lex = Engine::default();
    let mut all = Vec::new();
    // Keep room for padding and enlargement on long, narrow selections.
    let column_limit = if p.h < 80 { (limit / 2).saturating_sub(8).max(1) } else { limit };
    let columns = tiles(p.w, column_limit, 192);
    let width = columns.iter().map(|t| t.to - t.from).max().unwrap();
    let row_limit = if width < 80 { (limit / 2).saturating_sub(8).max(1) } else { limit };
    let height = row_limit.min(5_000_000 / width);
    for y in tiles(p.h, height, 64) {
        for x in &columns {
            let (w, h) = (x.to - x.from, y.to - y.from);
            let mut gray = Vec::with_capacity((w * h) as usize);
            for line in y.from..y.to {
                let start = (line as usize * p.w as usize + x.from as usize) * 4;
                gray.extend(p.bgra[start..start + w as usize * 4].as_chunks::<4>().0.iter().map(|v| ((29 * u16::from(v[0]) + 150 * u16::from(v[1]) + 77 * u16::from(v[2])) >> 8) as u8));
            }
            if gray.iter().all(|&v| v == gray[0]) {
                continue;
            }
            let frame = prepare::enhance(&gray, w, h, limit);
            let mut words = scan(&engines, &frame, &lex);
            if words.as_ref().map_or(true, Vec::is_empty) && w >= 40 && h >= 40 {
                let original = prepare::Frame { pixels: gray, w, h, scale: 1, pad: 0 };
                if let Ok(native) = scan(&engines, &original, &lex) {
                    words = Ok(native);
                }
            }
            for mut word in words? {
                word.x += x.from as f32;
                word.y += y.from as f32;
                let cx = word.x + word.w / 2.;
                if (x.left as f32..x.right as f32).contains(&cx) && (y.left as f32..y.right as f32).contains(&word.cy()) {
                    all.push(word);
                }
            }
        }
    }
    Ok(rows(all).into_iter().map(|row| join(&row.words)).collect::<Vec<_>>().join("\r\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, x: f32, y: f32, width: f32) -> Word {
        Word { text: text.into(), x, y, w: width, h: 14. }
    }

    #[test]
    fn matches_by_position_instead_of_line_or_word_index() {
        let first = vec![word("Открыть", 0., 0., 70.), word("Не11о", 80., 0., 50.), word("Папка", 0., 30., 42.)];
        let second = vec![word("OTKpbITb", 0., 1., 70.), word("Hello", 79., 1., 51.)];
        let words = reconcile(first, second, &Engine::default());
        let lines: Vec<_> = rows(words).iter().map(|l| join(&l.words)).collect();
        assert_eq!(lines, ["Открыть Hello", "Папка"]);
    }

    #[test]
    fn a_single_token_can_span_several_boxes_in_the_other_language() {
        let a = [word("exa", 10., 10., 24.), word("тple", 36., 10., 45.), word("дальше", 120., 10., 50.)];
        let b = [word("example", 10., 10., 71.)];
        assert_eq!(join(&merge(&a, &b, &Engine::default())), "example дальше");
    }

    #[test]
    fn punctuation_inside_misread_cyrillic_is_not_proof_of_a_url() {
        let lex = Engine::default();
        assert!(score("Привет", &lex) > score("npL.4BeT", &lex));
        assert!(score("Мбит/с", &lex) > score("M6hT/c", &lex));
        assert!(score("обновлений", &lex) > score("06HOBneH'.1bi", &lex));
    }

    #[test]
    fn tiles_have_context_and_one_owner_per_pixel() {
        for size in [1, 127, 128, 129, 275, 4096, 9001] {
            let tiles = tiles(size, 128, 17);
            let mut end = 0;
            for tile in tiles {
                assert_eq!(tile.left, end);
                assert!(tile.left >= tile.from && tile.right <= tile.to && tile.right > tile.left);
                assert!(tile.to - tile.from <= 128 && tile.to <= size);
                if tile.left > 0 {
                    assert!(tile.left - tile.from >= 17);
                }
                end = tile.right;
            }
            assert_eq!(end, size);
        }
    }

    #[test]
    fn preserves_url_punctuation_and_a_deliberately_spaced_hyphen() {
        let words = [word("https://", 0., 0., 42.), word("example.org", 43., 0., 70.), word("-", 119., 0., 9.), word("тест", 134., 0., 40.)];
        assert_eq!(join(&words), "https://example.org - тест");
        assert_eq!(join(&[word("D:", 0., 0., 15.), word(r"\Data", 20., 0., 35.)]), r"D:\Data");
    }
}
