//! Estimate the foreground and background of one OCR word in source pixels.
//! All interpolation is done in premultiplied BGRA, including transparent images.
use smooth_core::Rect;
use smooth_platform::image::Pixels;

pub(super) struct Ink {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub alpha: Vec<u8>,
    pub color: [u8; 3],
    background: Vec<[u8; 4]>,
}

fn valid(p: &Pixels) -> bool {
    p.w > 0 && p.h > 0 && (p.w as usize).checked_mul(p.h as usize).and_then(|n| n.checked_mul(4)) == Some(p.bgra.len())
}

impl Ink {
    pub(super) fn erase(&self, patch: &mut Pixels, origin: (u32, u32)) {
        if !valid(patch) {
            return;
        }
        for (i, &a) in self.alpha.iter().enumerate() {
            if a == 0 {
                continue;
            }
            let x = (self.x + i as u32 % self.w).wrapping_sub(origin.0);
            let y = (self.y + i as u32 / self.w).wrapping_sub(origin.1);
            if x < patch.w && y < patch.h {
                let j = (y as usize * patch.w as usize + x as usize) * 4;
                patch.bgra[j..j + 4].copy_from_slice(&self.background[i]);
            }
        }
    }
}

type Pixel = [f32; 4];

fn distance(a: Pixel, b: Pixel) -> f32 {
    a.into_iter().zip(b).map(|(u, v)| (u - v).powi(2)).sum::<f32>().sqrt()
}

fn quantile(values: &mut [f32], percent: usize) -> f32 {
    *values.select_nth_unstable_by((values.len() - 1) * percent / 100, f32::total_cmp).1
}

struct Region<'a> {
    pixels: &'a [[u8; 4]],
    stride: usize,
    width: usize,
    height: usize,
}

impl Region<'_> {
    fn pixel(&self, i: usize) -> Pixel {
        self.pixels[i / self.width * self.stride + i % self.width].map(f32::from)
    }

    fn basis(&self, i: usize) -> Pixel {
        let u = 2. * (i % self.width) as f32 / (self.width - 1) as f32 - 1.;
        let v = 2. * (i / self.width) as f32 / (self.height - 1) as f32 - 1.;
        [1., u, v, u * v]
    }

    // A bilinear fit reproduces a flat fill or a gradient. Its four basis
    // functions are orthogonal on a symmetric border, so each coefficient
    // can be estimated separately. Clip residuals on subsequent passes to
    // tolerate punctuation or an overhanging glyph on the border itself.
    fn fit(&self) -> ([Pixel; 4], f32) {
        let n = self.width * self.height;
        let border = (0..self.width).chain(n - self.width..n).chain((1..self.height - 1).flat_map(|y| [y * self.width, (y + 1) * self.width - 1]));
        let mut model = [[0.; 4]; 4];
        let mut cutoff = f32::INFINITY;
        let mut errors = Vec::new();
        for _ in 0..5 {
            let mut sum = [[0.; 4]; 4];
            let mut norm = [0.; 4];
            for i in border.clone() {
                let basis = self.basis(i);
                let expected = predict(&model, basis);
                let actual = self.pixel(i);
                let diff = distance(expected, actual);
                let weight = (cutoff / diff.max(1.)).min(1.);
                for k in 0..4 {
                    norm[k] += basis[k] * basis[k];
                    for channel in 0..4 {
                        sum[k][channel] += (actual[channel] - expected[channel]) * basis[k] * weight;
                    }
                }
            }
            for k in 0..4 {
                for (coef, delta) in model[k].iter_mut().zip(sum[k]) {
                    *coef += delta / norm[k];
                }
            }
            errors.clear();
            errors.extend(border.clone().map(|i| distance(self.pixel(i), predict(&model, self.basis(i)))));
            cutoff = (quantile(&mut errors, 50) * 2.5).max(2.);
        }
        (model, cutoff)
    }

    // Interpolate across the stroke using the closest pair of clean
    // pixels. On a patterned fill, prefer the direction with less variation.
    fn underneath(&self, i: usize, mask: &[u8], fallback: Pixel) -> [u8; 4] {
        let mut sum = [0.; 4];
        let mut total = 0.;
        let (x, y) = (i % self.width, i / self.width);
        for (step, before, after) in [(1, x, self.width - 1 - x), (self.width, y, self.height - 1 - y)] {
            let Some(l) = (1..=before.min(24)).find(|d| mask[i - d * step] == 0) else { continue };
            let Some(r) = (1..=after.min(24)).find(|d| mask[i + d * step] == 0) else { continue };
            let a = self.pixel(i - l * step);
            let b = self.pixel(i + r * step);
            let t = l as f32 / (l + r) as f32;
            let weight = 1. / ((l + r) as f32 * (8. + distance(a, b)));
            for channel in 0..4 {
                sum[channel] += (a[channel] * (1. - t) + b[channel] * t) * weight;
            }
            total += weight;
        }
        let bg = if total > 0. { sum.map(|v| v / total) } else { fallback };
        let mut out = bg.map(|v| v.round().clamp(0., 255.) as u8);
        let alpha = out[3];
        for c in &mut out[..3] {
            *c = (*c).min(alpha);
        }
        out
    }
}

fn predict(model: &[Pixel; 4], basis: Pixel) -> Pixel {
    std::array::from_fn(|c| model[0][c] + model[1][c] * basis[1] + model[2][c] * basis[2] + model[3][c] * basis[3])
}

pub(super) fn analyse(source: &Pixels, bounds: Rect) -> Option<Ink> {
    if !valid(source) || ![bounds.x, bounds.y, bounds.w, bounds.h, bounds.right(), bounds.bottom()].into_iter().all(f32::is_finite) || bounds.w <= 0. || bounds.h <= 0. {
        return None;
    }
    let (x, y) = (bounds.x.floor() as u32, bounds.y.floor() as u32);
    let w = (bounds.right().ceil() as u32).min(source.w).checked_sub(x)? as usize;
    let h = (bounds.bottom().ceil() as u32).min(source.h).checked_sub(y)? as usize;
    if w < 3 || h < 3 || w * h > 2_000_000 {
        return None;
    }
    let stride = source.w as usize;
    let region = Region { pixels: &source.bgra.as_chunks::<4>().0[y as usize * stride + x as usize..], stride, width: w, height: h };
    let (model, noise) = region.fit();
    let background = |i| predict(&model, region.basis(i));

    // The strongest foreground samples carry the least background tint.
    // Take medians to avoid fitting one noisy or subpixel-coloured edge.
    let mut errors: Vec<_> = (0..w * h).map(|i| distance(region.pixel(i), background(i))).collect();
    let peak = quantile(&mut errors, 99);
    drop(errors);
    if peak < (noise * 1.8).max(7.) {
        return None;
    }
    let mut colors = [[0usize; 256]; 3];
    let mut samples = 0;
    for i in 0..w * h {
        let v = region.pixel(i);
        if v[3] > 0. && distance(v, background(i)) >= peak * 0.97 {
            samples += 1;
            for c in 0..3 {
                colors[c][((v[c] * 255. / v[3]).round() as usize).min(255)] += 1;
            }
        }
    }
    if samples == 0 {
        return None;
    }
    let color = colors.map(|hist| {
        let mut count = 0;
        hist.into_iter()
            .position(|n| {
                count += n;
                count > samples / 2
            })
            .unwrap_or(255) as u8
    });
    let ink = [color[0] as f32, color[1] as f32, color[2] as f32, 255.];

    // Project each pixel onto the segment between its local background
    // and the inferred ink. This keeps antialiasing in the font sample.
    let mut mask = vec![0u8; w * h];
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    for (i, slot) in mask.iter_mut().enumerate() {
        let (v, bg) = (region.pixel(i), background(i));
        let delta = distance(v, bg);
        if delta <= noise {
            continue;
        }
        let mut dot = 0.;
        let mut length = 0.;
        for c in 0..4 {
            dot += (v[c] - bg[c]) * (ink[c] - bg[c]);
            length += (ink[c] - bg[c]).powi(2);
        }
        if dot <= 0. || dot < delta * length.sqrt() * 0.56 {
            continue;
        }
        let coverage = (255. * dot / length).round() as u8;
        if coverage < 3 {
            continue;
        }
        *slot = coverage;
        left = left.min(i % w);
        top = top.min(i / w);
        right = right.max(i % w + 1);
        bottom = bottom.max(i / w + 1);
    }
    if left >= right || top >= bottom {
        return None;
    }
    let len = (right - left) * (bottom - top);
    let mut alpha = Vec::with_capacity(len);
    let mut fill = Vec::with_capacity(len);
    for row in top..bottom {
        for i in row * w + left..row * w + right {
            alpha.push(mask[i]);
            fill.push(if mask[i] == 0 { [0; 4] } else { region.underneath(i, &mask, background(i)) });
        }
    }
    Some(Ink { x: x + left as u32, y: y + top as u32, w: (right - left) as u32, h: (bottom - top) as u32, alpha, color, background: fill })
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_core::rect;

    // A small two-stem glyph with one antialiased edge. Nonzero origins
    // check the difference between document coordinates and patch offsets.
    fn glyph(mut background: impl FnMut(u8, u8) -> [u8; 4], color: [u8; 3]) -> (Pixels, Pixels) {
        let mut clean = Pixels { w: 32, h: 20, bgra: Vec::new() };
        for y in 0..20 {
            for x in 0..32 {
                clean.bgra.extend(background(x, y));
            }
        }
        let mut printed = clean.clone();
        for y in 6..14 {
            for x in 9..20 {
                let a = if x == 9 || x == 19 || y == 10 {
                    255
                } else if x == 10 {
                    128
                } else {
                    continue;
                };
                let i = (y * 32 + x) * 4;
                for (c, fg) in [color[0], color[1], color[2], 255].into_iter().enumerate() {
                    let bg = printed.bgra[i + c];
                    printed.bgra[i + c] = ((fg as u32 * a + bg as u32 * (255 - a) + 127) / 255) as u8;
                }
            }
        }
        (clean, printed)
    }

    #[test]
    fn finds_ink_on_light_dark_and_transparent_backgrounds() {
        let color = [27, 183, 239];
        for bg in [[245, 245, 245, 255], [15, 20, 23, 255], [0, 0, 0, 0]] {
            let (clean, mut printed) = glyph(|_, _| bg, color);
            let ink = analyse(&printed, rect(6., 3., 17., 14.)).unwrap();
            assert_eq!((ink.x, ink.y, ink.w, ink.h), (9, 6, 11, 8));
            assert_eq!(ink.color, color);
            assert!(ink.alpha[1].abs_diff(128) <= 2);
            assert_eq!(ink.alpha[0], 255);
            assert_eq!(ink.alpha[2], 0);
            ink.erase(&mut printed, (0, 0));
            assert_eq!(printed, clean);
        }
    }

    #[test]
    fn restores_a_gradient_in_a_cropped_patch_without_painting_the_gaps() {
        let (clean, printed) = glyph(|x, y| [20 + x * 2, 50 + y * 3, 90 + x + y, 255], [230, 233, 229]);
        let ink = analyse(&printed, rect(6., 3., 17., 14.)).unwrap();
        let crop = |image: &Pixels| Pixels { w: 15, h: 12, bgra: image.bgra.as_chunks::<128>().0.iter().skip(4).take(12).flat_map(|r| r[28..88].iter().copied()).collect() };
        let mut patch = crop(&printed);
        // An unrelated pixel inside the word's bounding box stays intact.
        let mut expected = crop(&clean);
        let index = (4 * 15 + 6) * 4;
        expected.bgra[index] = 122;
        patch.bgra[index] = 122;
        ink.erase(&mut patch, (7, 4));
        assert_eq!(patch, expected);
    }

    #[test]
    fn rejects_bare_gradients_and_invalid_input() {
        let (mut clean, _) = glyph(|x, y| [20 + x * 2, 50 + y * 3, 90 + x + y, 255], [0; 3]);
        assert!(analyse(&clean, rect(0., 0., 32., 20.)).is_none());
        assert!(analyse(&clean, rect(-5., -5., 3., 3.)).is_none());
        assert!(analyse(&clean, rect(f32::NAN, 3., 4., 7.)).is_none());
        clean.bgra.pop();
        assert!(analyse(&clean, rect(1., 1., 30., 18.)).is_none());
    }
}
