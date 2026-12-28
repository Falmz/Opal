//! Feature exporter for tools/build_typing_precision.py.
#![allow(dead_code)]
#[path = "../crates/core/src/typing/context.rs"]
mod context;
#[path = "../crates/core/src/typing/written_table.rs"]
mod written_table;
use written_table::Index;
#[path = "../crates/core/src/typing/signals.rs"]
mod signals;

use std::io::{self, BufRead, Write};
fn main() -> io::Result<()> {
    let mut writer = io::BufWriter::new(io::stdout().lock());
    for (i, l) in io::stdin().lock().lines().enumerate() {
        let l = l?;
        let mut it = l.split('\t');
        let (a, b, c) = (it.next().unwrap(), it.next().unwrap(), it.next().unwrap());
        let mut data = Vec::new();
        signals::rows(a, b, |w, _, fs| {
            let id = context::words(b.is_ascii()).binary_search_by_key(&w, |v| v.text).unwrap();
            for x in [i as f32, id as f32, (w == c) as u8 as f32].iter().chain(fs) {
                data.extend_from_slice(&x.to_le_bytes())
            }
        });
        writer.write_all(&data)?;
    }
    Ok(())
}
