//! Build the optional offline bigram table. Input is UTF-8 article text, one paragraph per line.
//! Compile with rustc -O. See build_typing_written.py for the pinned corpus and invocation.
use std::{
    collections::HashMap,
    env, fs,
    io::{self, BufRead, BufWriter, Write},
};

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args().collect();
    let words = fs::read_to_string(&args[1])?;
    let ids: HashMap<_, _> = words.lines().enumerate().map(|(i, w)| (w.split_once(' ').unwrap().0, i as u64)).collect();
    let n = ids.len();
    assert!(n < 1 << 18);
    let mut freq = vec![0u32; n + 1];
    let mut pairs = Vec::<u64>::new();
    let mut line = String::new();
    let mut input = io::stdin().lock();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            break;
        }
        let mut prev = None;
        for w in line.split(|c: char| !c.is_alphabetic()).filter(|s| !s.is_empty()) {
            let id = ids.get(w.to_lowercase().as_str()).copied();
            if let Some(i) = id {
                freq[i as usize] += 1;
                if let Some(p) = prev {
                    pairs.push((p << 18) | i);
                }
            }
            prev = id;
        }
    }
    pairs.sort_unstable();
    let mut counts = vec![0u32; n + 1];
    let mut index = vec![];
    let min_count = args[3].parse::<usize>().unwrap();
    let mut hist = [0usize; 10];
    for run in pairs.chunk_by(|a, b| a == b) {
        hist[run.len().min(9)] += 1;
        if run.len() < min_count {
            continue;
        }
        let p = run[0];
        counts[(p >> 18) as usize] += 1;
        index.push(((run.len().min(16383) as u32) << 18) | (p as u32 & 0x3ffff));
    }
    println!("tokens {} pairs {} retained {} counts {:?}", freq.iter().sum::<u32>(), pairs.len(), index.len(), hist);
    let mut output = BufWriter::new(fs::File::create(&args[2])?);
    let mut offset = 0u32;
    for (f, c) in freq.into_iter().zip(counts) {
        output.write_all(&f.to_le_bytes())?;
        output.write_all(&offset.to_le_bytes())?;
        offset += c;
    }
    for x in index {
        output.write_all(&x.to_le_bytes())?;
    }
    output.flush()
}
