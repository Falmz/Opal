//! Offline quality runner. One JSON array per line, [mode, text]. Never reads the user profile.
use crate::{config::Typing, typing::Engine};
use std::io::{self, BufRead, Write};

fn apply(engine: &mut Engine, s: &str, cfg: &Typing) -> String {
    if let Some(f) = engine.correct(s, cfg) {
        let prefix = s.strip_suffix(&f.original).expect("edit is not a suffix");
        format!("{prefix}{}", f.replacement)
    } else {
        s.into()
    }
}

pub fn run(input: impl BufRead, output: impl Write) -> io::Result<()> {
    let mut engine = Engine::default();
    let normal = Typing::default();
    let isolated = Typing { layout: false, mixed_layout: false, capitals: false, ..Typing::default() };
    let mut out = io::BufWriter::new(output);
    for v in input.lines() {
        let (mode, text): (String, String) = serde_json::from_str(&v?)?;
        if text.len() > 16384 {
            return Err(io::Error::other("input too long"));
        }
        let answer = match mode.as_str() {
            "predict" => engine.predict(&text, &normal).rest,
            "keys" => engine.predict(&text, &normal).keys.into_iter().map(|(c, _)| c).collect(),
            "fix" => {
                let full = apply(&mut engine, &text, &isolated);
                let lead = &text[..text.rfind(' ').map_or(0, |i| i + 1)];
                full.strip_prefix(lead).unwrap_or(&full).to_owned()
            }
            "line" => {
                let mut context = String::new();
                for part in text.split(' ') {
                    if !context.is_empty() {
                        context.push(' ');
                    }
                    context.push_str(part);
                    // Match the editor's bounded look-behind without cutting a UTF-8 code point.
                    let cut = context.char_indices().rev().nth(95).map_or(0, |(i, _)| i);
                    let new = apply(&mut engine, &context[cut..], &normal);
                    context.replace_range(cut.., &new);
                }
                context
            }
            _ => return Err(io::Error::other("unknown task")),
        };
        serde_json::to_writer(&mut out, &answer)?;
        writeln!(out)?;
    }
    out.flush()
}
