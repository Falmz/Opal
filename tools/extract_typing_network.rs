//! Convert the Russian training stream into dictionary IDs. No application data is used.
use std::{
    collections::HashMap,
    fs,
    io::{self, BufRead, Write},
};
fn main() -> io::Result<()> {
    let mut lex = HashMap::new();
    let mut eligible = [false; 50001];
    for l in fs::read_to_string(std::env::args().nth(1).unwrap())?.lines() {
        let mut it = l.split(' ');
        let w = it.next().unwrap();
        let r: usize = it.next().unwrap().parse().unwrap();
        if (1..=50000).contains(&r) {
            lex.insert(w.to_owned(), r as u16);
        }
    }
    for (w, &r) in &lex {
        eligible[r as usize] = w.len() >= 10 && !lex.contains_key(&w[..w.len() - 2]);
    }
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut buf = String::new();
    let mut n = 0;
    for line in io::stdin().lock().lines() {
        let line = line?;
        let mut ctx = [0u16; 4];
        for ch in line.chars().chain(['.']) {
            match ch {
                'а'..='я' | 'ё' => {
                    buf.push(ch);
                    continue;
                }
                'А'..='Я' | 'Ё' => {
                    buf.extend(ch.to_lowercase());
                    continue;
                }
                _ => {}
            }
            if !buf.is_empty() {
                let r = lex.get(buf.as_str()).copied().unwrap_or(0);
                if eligible[r as usize] && ctx[0] != 0 && ctx[1..].iter().any(|&w| w != 0) {
                    for id in [r, ctx[0], ctx[1], ctx[2], ctx[3]] {
                        out.write_all(&id.to_le_bytes())?;
                    }
                    n += 1;
                }
                ctx = [r, ctx[0], ctx[1], ctx[2]];
                buf.clear();
            }
            if !ch.is_whitespace() && !matches!(ch, '«' | '»' | '"' | '\'' | '“' | '”') {
                ctx = [0; 4];
            }
        }
    }
    eprintln!("{n} examples");
    out.flush()
}
