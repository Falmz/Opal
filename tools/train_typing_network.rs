//! Sampled softmax for local completion. The negative words share the typed prefix.
//! Run with rustc --edition=2021 -O. Arguments: vocabulary, dictionary ID stream, output stem.
use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufWriter, Write},
    time::Instant,
};
const D: usize = 96;
const V: usize = 50001;
const B: usize = V + 1089;
type Row = [f32; D];
struct Rng(u64);
impl Rng {
    #[inline(always)]
    fn draw(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 as u32 as u64 * n as u64 >> 32) as usize
    }
}
fn suffix(w: &str) -> usize {
    let mut c = w.chars().rev().map(|v| if v == 'ё' { 32 } else { v as usize - 'а' as usize });
    V + c.next().unwrap() * 33 + c.next().unwrap_or(0)
}
fn save(name: &str, a: &[Row], b: &[Row], count: &[usize]) -> io::Result<()> {
    let mut file = BufWriter::new(fs::File::create(name)?);
    for &n in count {
        file.write_all(&(n as u32).to_le_bytes())?;
    }
    for input in [a, b] {
        for v in input {
            let unit = (v.iter().fold(0f32, |m, x| m.max(x.abs())) / 127.).max(1e-10);
            file.write_all(&unit.to_le_bytes())?;
            file.write_all(&v.map(|x| (x / unit).round() as i8 as u8))?;
        }
    }
    file.flush()
}
#[inline(always)]
fn update(vec: &mut Row, g: &Row, acc: &mut f32, s: f32, lr: f32, lo: usize, hi: usize) {
    let s2 = g[lo..hi].iter().map(|x| x * x).sum::<f32>() / (hi - lo) as f32;
    *acc += s * s * s2;
    let step = s * lr / acc.sqrt();
    for j in lo..hi {
        vec[j] += step * g[j];
    }
}
fn train() -> io::Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let mut rand = Rng(871029);
    let bytes = fs::read(&args[2])?;
    let mut data: Vec<[u16; 5]> = bytes.chunks_exact(10).map(|w| std::array::from_fn(|i| u16::from_le_bytes([w[i * 2], w[i * 2 + 1]]))).collect();
    drop(bytes);
    let mut count = vec![0usize; V];
    for x in &data {
        count[x[0] as usize] += 1;
    }
    let mut suffixes = vec![V; V];
    let mut groups = BTreeMap::new();
    let mut index = vec![[0; 2]; V];
    for line in fs::read_to_string(&args[1])?.lines() {
        let mut parts = line.split(' ');
        let w = parts.next().unwrap();
        let r = parts.next().unwrap().parse::<usize>().unwrap();
        if r == 0 || r >= V {
            continue;
        }
        suffixes[r] = suffix(w);
        if count[r] == 0 {
            continue;
        }
        for (j, k) in [4, 6].into_iter().enumerate() {
            let n = groups.len();
            let (id, members) = groups.entry(w[..k].to_owned()).or_insert((n, vec![]));
            members.push(r);
            index[r][j] = *id;
        }
    }
    let mut lists = vec![vec![]; groups.len()];
    for (_, (k, gr)) in groups {
        lists[k] = gr;
    }
    let mut x = vec![[0.; D]; B];
    let mut y = vec![[0.; D]; V];
    for row in &mut x[1..] {
        for v in row {
            *v = rand.draw(1000) as f32 * 0.0002 - 0.1;
        }
    }
    let prior: Vec<_> = count.iter().map(|&n| (1. + n as f32).ln()).collect();
    let mut u = vec![[0.04; 3]; B];
    let mut t = vec![0.04; V];
    let start = Instant::now();
    for epoch in 0..4 {
        let lr = [0.065, 0.048, 0.035, 0.023][epoch];
        for j in (1..data.len()).rev() {
            data.swap(j, rand.draw(j + 1));
        }
        let mut hits = 0;
        for (num, row) in data.iter().enumerate() {
            let [target, a, b, c, d] = row.map(usize::from);
            let k = (rand.draw(2) == 1 && lists[index[target][1]].len() > 4) as usize;
            let pool = &lists[index[target][k]];
            if pool.len() < 2 {
                continue;
            }
            let mut ids = [target; 9];
            let mut len = 1;
            if pool.len() <= 9 {
                for &v in pool {
                    if v != target {
                        ids[len] = v;
                        len += 1;
                    }
                }
            } else {
                for _ in 0..8 {
                    let v = pool[rand.draw(pool.len())];
                    if v != target {
                        ids[len] = v;
                        len += 1;
                    }
                }
            }
            let mut h = [0.; D];
            let sa = suffixes[a];
            let sb = suffixes[b];
            for j in 0..48 {
                h[j] = x[a][j] + 0.35 * x[sa][j];
            }
            for j in 48..64 {
                h[j] = if b == 0 { 0. } else { x[b][j] + 0.35 * x[sb][j] };
            }
            for j in 64..D {
                h[j] = 0.5 * x[a][j] + 0.6 * x[b][j] + 0.55 * x[c][j] + 0.5 * x[d][j];
            }
            let mut p = [0.; 9];
            let mut max = f32::NEG_INFINITY;
            for i in 0..len {
                let v = ids[i];
                let mut r = [0.; 8];
                for (ca, cb) in y[v].as_chunks::<8>().0.iter().zip(h.as_chunks::<8>().0) {
                    for j in 0..8 {
                        r[j] += ca[j] * cb[j];
                    }
                }
                p[i] = r.iter().sum::<f32>() + prior[v];
                max = max.max(p[i]);
            }
            hits += usize::from(p[0] == max);
            let mut z = 0.;
            for value in &mut p[..len] {
                *value = (*value - max).exp();
                z += *value;
            }
            let mut g = [0.; D];
            for i in 0..len {
                let v = ids[i];
                let e = if i == 0 { 1. } else { 0. } - p[i] / z;
                for j in 0..D {
                    g[j] += e * y[v][j];
                }
                update(&mut y[v], &h, &mut t[v], e, lr, 0, D);
            }
            for (id, s, k, lo, hi) in [
                (a, 1., 0, 0, 48),
                (sa, 0.35, 0, 0, 48),
                (b, 1., 1, 48, 64),
                (if b == 0 { 0 } else { sb }, 0.35, 1, 48, 64),
                (a, 0.5, 2, 64, D),
                (b, 0.6, 2, 64, D),
                (c, 0.55, 2, 64, D),
                (d, 0.5, 2, 64, D),
            ] {
                if id != 0 {
                    update(&mut x[id], &g, &mut u[id][k], s, lr, lo, hi);
                }
            }
            if num % 5000000 == 4999999 {
                eprintln!("{epoch}: {} of {} ({:.2}%), {:.1} s", num + 1, data.len(), 100. * hits as f64 / (num + 1) as f64, start.elapsed().as_secs_f32());
            }
        }
        eprintln!("epoch {} / {} in {:.1} s", epoch + 1, data.len(), start.elapsed().as_secs_f32());
        save(&format!("{}{}.bin", args[3], epoch + 1), &x, &y, &count)?;
        if std::path::Path::new("stop.early").exists() {
            break;
        }
    }
    Ok(())
}
fn main() {
    train().unwrap();
}
