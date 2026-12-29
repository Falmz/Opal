//! Preprocessing for small, tightly selected or low-contrast text.
//! Keep geometry explicit: word boxes must map back to the original selection.
pub(super) struct Frame {
    pub(super) pixels: Vec<u8>,
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) scale: u32,
    pub(super) pad: u32,
}

const MAX_PIXELS: u64 = 5_000_000;
const BORDER: u32 = 8;

fn tones(gray: &[u8]) -> [u8; 256] {
    let mut hist = [0usize; 256];
    for &v in gray {
        hist[v as usize] += 1;
    }
    let level = |mut n: usize| {
        for (i, &count) in hist.iter().enumerate() {
            if n < count {
                return i;
            }
            n -= count;
        }
        255
    };
    // A bright cursor or a stray edge shouldn't decide the contrast of the
    // whole selection. Fall back to the full range for sparse text.
    let trim = gray.len() / 1000;
    let (mut lo, mut hi) = (level(trim), level(gray.len() - 1 - trim));
    if hi - lo < 12 {
        (lo, hi) = (level(0), level(gray.len() - 1));
    }
    let bg = level(gray.len() / 2);
    let invert = if hi - lo >= 12 { bg * 2 < lo + hi } else { bg < 128 };
    std::array::from_fn(|i| {
        // Avoid turning near-uniform background noise into solid marks.
        let v = if hi - lo < 12 { i } else { ((i.clamp(lo, hi) - lo) * 255 + (hi - lo) / 2) / (hi - lo) };
        if invert {
            (255 - v) as u8
        } else {
            v as u8
        }
    })
}

fn geometry(w: u32, h: u32, limit: u32, preferred: u32) -> (u32, u32) {
    // A native-size tile must never shrink. Only allocate extra pixels
    // when both the OCR limit and the working-set budget permit it.
    for scale in (1..=preferred.min(limit / w.max(h))).rev() {
        let (x, y) = (w * scale, h * scale);
        // A tight, single-line selection can be below the minimum size
        // accepted by Windows even when its glyphs are perfectly readable.
        let pad = BORDER.max(56u32.saturating_sub(x.min(y)).div_ceil(2)).min((limit - x.max(y)) / 2);
        for p in [pad, 0] {
            if u64::from(x + 2 * p) * u64::from(y + 2 * p) <= MAX_PIXELS {
                return (scale, p);
            }
        }
    }
    (1, 0)
}

fn magnification(gray: &[u8], w: usize, lookup: &[u8; 256]) -> u32 {
    // Estimate ink height from horizontal bands. When lines touch one
    // another, use 2x instead of assuming a single very large typeface.
    let mut heights = [0usize; 3];
    let mut run = 0;
    for ink in gray.chunks_exact(w).map(|row| row.iter().any(|&v| lookup[v as usize] < 180)).chain([false]) {
        if ink {
            run += 1;
        } else {
            match run {
                3..=13 => heights[0] += 1,
                14..=24 | 49.. => heights[1] += 1,
                25..=48 => heights[2] += 1,
                _ => {}
            }
            run = 0;
        }
    }
    if heights[0] > heights[1] + heights[2] {
        3
    } else if heights[2] > heights[0] + heights[1] {
        1
    } else {
        2
    }
}

// Pixel-centre coordinates with a denominator of 2 * scale. Extend the
// first and last pixels by half a pixel instead of sampling outside the crop.
fn neighbours(i: u32, size: u32, scale: u32) -> (usize, usize, u32) {
    let pos = (2 * i + 1).saturating_sub(scale);
    let left = pos / (2 * scale);
    (left as usize, (left + 1).min(size - 1) as usize, pos % (2 * scale))
}

pub(super) fn enhance(gray: &[u8], w: u32, h: u32, limit: u32) -> Frame {
    debug_assert!(w > 0 && h > 0 && w.max(h) <= limit && gray.len() == w as usize * h as usize);
    let lookup = tones(gray);
    let preferred = if w.max(h) <= limit / 2 { magnification(gray, w as usize, &lookup) } else { 1 };
    let (scale, pad) = geometry(w, h, limit, preferred);
    let (width, height) = (w * scale + 2 * pad, h * scale + 2 * pad);
    let stride = width as usize;
    let mut pixels = vec![255; stride * height as usize];
    let start = pad as usize * stride + pad as usize;
    if scale == 1 {
        for (src, dst) in gray.chunks_exact(w as usize).zip(pixels[start..].chunks_mut(stride)) {
            for (&v, d) in src.iter().zip(dst) {
                *d = lookup[v as usize];
            }
        }
    } else {
        let columns: Vec<_> = (0..w * scale).map(|i| neighbours(i, w, scale)).collect();
        let d = 2 * scale;
        let at = |x: usize, y: usize| u32::from(lookup[gray[y * w as usize + x] as usize]);
        for y in 0..h * scale {
            let (top, bottom, fy) = neighbours(y, h, scale);
            let row = start + y as usize * stride;
            for (out, &(left, right, fx)) in pixels[row..].iter_mut().zip(&columns) {
                let a = at(left, top) * (d - fx) + at(right, top) * fx;
                let b = at(left, bottom) * (d - fx) + at(right, bottom) * fx;
                *out = ((a * (d - fy) + b * fy + d * d / 2) / (d * d)) as u8;
            }
        }
    }
    Frame { pixels, w: width, h: height, scale, pad }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_polarities_preserve_anti_aliased_edges() {
        for input in [[80, 80, 100, 120, 80], [120, 120, 100, 80, 120]] {
            let table = tones(&input);
            assert_eq!(input.map(|v| table[v as usize]), [255, 255, if input[0] == 80 { 127 } else { 128 }, 0, 255]);
        }
        let t = tones(&[10, 11, 10, 9]);
        assert_eq!(t[9] - t[11], 2);
    }

    #[test]
    fn small_glyphs_have_a_border_and_bilinear_edges() {
        let mut gray = vec![30; 7 * 9];
        for y in 1..8 {
            gray[y * 7 + 3] = 190;
        }
        let f = enhance(&gray, 7, 9, 100);
        assert_eq!((f.scale, f.pad, f.w, f.h), (3, 18, 57, 63));
        assert_eq!(f.pixels.len(), 57 * 63);
        let row = &f.pixels[31 * 57..32 * 57];
        assert_eq!(&row[25..32], &[255, 170, 85, 0, 85, 170, 255]);
        assert!(row[..8].iter().all(|v| *v == 255));
    }

    #[test]
    fn limits_are_applied_before_allocating_the_frame() {
        assert_eq!(geometry(1600, 500, 4096, 3), (2, 8));
        assert_eq!(geometry(1200, 700, 4096, 3), (2, 8));
        assert_eq!(geometry(4096, 2160, 4096, 3), (1, 0));
        assert_eq!(geometry(250, 100, 504, 3), (2, 2));
        let f = enhance(&[255, 0, 255], 1, 3, 3);
        assert_eq!((f.w, f.h, f.scale, f.pad), (1, 3, 1, 0));
        assert_eq!(f.pixels, [255, 0, 255]);
    }
}
