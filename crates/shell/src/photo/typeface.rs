//! Match the ink of an OCR word against local Windows fonts. All lengths are
//! in pixels of the original bitmap, independent of the editor zoom or DPI.
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::{
    Foundation::{COLORREF, SIZE},
    Graphics::Gdi::*,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Typeface {
    pub family: &'static str,
    pub size: u32,
    pub weight: u32,
    pub italic: bool,
    raster: Raster,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Raster {
    Native,
    Supersampled,
    WholeCells,
    Monochrome,
}

pub(super) struct Glyphs {
    pub w: u32,
    pub h: u32,
    pub alpha: Vec<u8>,
    /// Ink origin relative to the pen on the baseline. Italics can overhang.
    pub left: i32,
    pub top: i32,
    /// Pen displacement, including leading and trailing spaces.
    pub advance: i32,
}

#[derive(Default)]
struct Canvas {
    dc: HDC,
    font: HFONT,
    bitmap: HBITMAP,
}

struct Layout {
    canvas: Canvas,
    pad: i32,
    baseline: i32,
    width: i32,
    height: i32,
    advance: i32,
    fixed_pitch: bool,
    cell: Option<i32>,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // The DC is private. Destroy it first to deselect both objects,
        // including on an early return from rasterisation.
        unsafe {
            if !self.dc.is_invalid() {
                let _ = DeleteDC(self.dc);
            }
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
        }
    }
}

fn units(text: &str) -> Option<Vec<u16>> {
    if text.len() > 8192 || text.trim().is_empty() || text.contains(['\r', '\n', '\0']) {
        return None;
    }
    Some(text.encode_utf16().collect())
}

pub(super) const FAMILIES: [&str; 7] = ["Segoe UI", "Arial", "Calibri", "Tahoma", "Consolas", "Times New Roman", "Verdana"];
impl Typeface {
    pub(super) fn render(&self, text: &str) -> Option<Glyphs> {
        self.raster(&units(text)?)
    }

    fn enlarged(&self) -> Option<Self> {
        if matches!(self.raster, Raster::Supersampled | Raster::WholeCells) && self.size <= 128 {
            Some(Self { size: self.size * 4, ..*self })
        } else {
            None
        }
    }

    /// Pen positions in image pixels, indexed like a native EDIT selection.
    /// Measure the entire run once so the advances include spaces and kerning.
    pub(super) fn caret_positions(&self, text: &str) -> Vec<f32> {
        if text.is_empty() {
            return vec![0.];
        }
        let run: Vec<u16> = text.encode_utf16().collect();
        let mut widths = vec![0; run.len()];
        let layout = self.enlarged().and_then(|large| large.layout(&run, 4).map(|l| (l, 4.))).or_else(|| self.layout(&run, 1).map(|l| (l, 1.)));
        if let Some((Layout { cell: Some(cell), .. }, scale)) = &layout {
            let step = *cell as f32 / *scale;
            return (0..=run.len()).map(|i| i as f32 * step).collect();
        }
        let scale = layout.and_then(|(layout, scale)| {
            let mut size = SIZE::default();
            let mut fit = 0;
            let n = i32::try_from(run.len()).ok()?;
            let ok = unsafe { GetTextExtentExPointW(layout.canvas.dc, PCWSTR(run.as_ptr()), n, layout.width, Some(&mut fit), Some(widths.as_mut_ptr()), &mut size) };
            if !ok.as_bool() || fit != n {
                return None;
            }
            *widths.last_mut()? = layout.advance;
            Some(scale)
        });
        let mut positions = Vec::with_capacity(run.len() + 1);
        let mut x = 0f32;
        positions.push(x);
        for (unit, width) in run.into_iter().zip(widths) {
            // Never offer a second stop in the middle of a surrogate pair.
            if !(0xd800..=0xdbff).contains(&unit) {
                x = scale.map_or(x + self.size as f32 * 0.5, |s| x.max(width as f32 / s));
            }
            positions.push(x);
        }
        positions
    }

    fn raster(&self, text: &[u16]) -> Option<Glyphs> {
        if let Some(large) = self.enlarged() {
            // Browser and DirectWrite screenshots often use fractional advances.
            // Compare a second rasterisation with quarter-pixel positioning.
            if let Some(src) = large.draw(text, 4) {
                let left = src.left.div_euclid(4);
                let top = src.top.div_euclid(4);
                let dx = src.left.rem_euclid(4) as u32;
                let dy = src.top.rem_euclid(4) as u32;
                let w = (src.w + dx).div_ceil(4);
                let h = (src.h + dy).div_ceil(4);
                let mut sums = vec![0u16; (w * h) as usize];
                for (y, row) in src.alpha.chunks_exact(src.w as usize).enumerate() {
                    let start = (y + dy as usize) / 4 * w as usize;
                    for (x, a) in row.iter().enumerate() {
                        sums[start + (x + dx as usize) / 4] += u16::from(*a);
                    }
                }
                let alpha = sums.into_iter().map(|a| ((a + 8) / 16) as u8).collect();
                return Some(Glyphs { w, h, alpha, left, top, advance: (src.advance + 2) / 4 });
            }
        }
        self.draw(text, 1)
    }
    fn layout(&self, text: &[u16], scale: i32) -> Option<Layout> {
        if !(1..=512).contains(&self.size) {
            return None;
        }
        unsafe {
            let canvas = Canvas {
                dc: CreateCompatibleDC(None),
                font: CreateFontW(
                    -(self.size as i32),
                    0,
                    0,
                    0,
                    self.weight as i32,
                    u32::from(self.italic),
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    if self.raster == Raster::Monochrome { NONANTIALIASED_QUALITY } else { ANTIALIASED_QUALITY },
                    0,
                    &HSTRING::from(self.family),
                ),
                ..Default::default()
            };
            let dc = canvas.dc;
            if dc.is_invalid() || canvas.font.is_invalid() || SelectObject(dc, canvas.font.into()).is_invalid() {
                return None;
            }
            let mut metrics = TEXTMETRICW::default();
            let mut size = SIZE::default();
            if !GetTextMetricsW(dc, &mut metrics).as_bool() || !GetTextExtentPoint32W(dc, text, &mut size).as_bool() {
                return None;
            }
            // Despite its name TMPF_FIXED_PITCH is set for variable-pitch fonts.
            // Preserve shaping for combining marks, surrogate pairs and scripts
            // that do not have a one-to-one mapping from UTF-16 units to cells.
            let fixed_pitch = !metrics.tmPitchAndFamily.contains(TMPF_FIXED_PITCH) && text.iter().all(|&c| matches!(c, 0x20..=0x7e | 0xa0..=0x24f | 0x400..=0x481 | 0x48a..=0x52f));
            let cell = if self.raster == Raster::WholeCells && scale > 1 && fixed_pitch {
                let pitch = ((metrics.tmAveCharWidth + scale / 2) / scale).max(1) * scale;
                size.cx = pitch.checked_mul(i32::try_from(text.len()).ok()?)?;
                Some(pitch)
            } else {
                None
            };
            // Leave space for italic overhangs, combining marks and descenders.
            let pad = (self.size as i32 / 2) + 3;
            let width = size.cx.checked_add(2 * pad)?;
            let height = metrics.tmHeight.checked_add(2 * pad)?;
            if size.cx < 0 || !(1..=32767).contains(&width) || height < 1 || width.checked_mul(height)? > 4_194_304 {
                return None;
            }
            Some(Layout { canvas, pad, baseline: pad + metrics.tmAscent, width, height, advance: size.cx, fixed_pitch, cell })
        }
    }
    fn draw(&self, text: &[u16], scale: i32) -> Option<Glyphs> {
        let Layout { mut canvas, pad, baseline, width, height, advance, cell, .. } = self.layout(text, scale)?;
        let dc = canvas.dc;
        unsafe {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: width, biHeight: -height, biPlanes: 1, biBitCount: 32, ..Default::default() },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            canvas.bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            if bits.is_null() || SelectObject(dc, canvas.bitmap.into()).is_invalid() {
                return None;
            }
            let n = (width * height) as usize;
            std::ptr::write_bytes(bits.cast::<u8>(), 0, n * 4);
            SetTextColor(dc, COLORREF(0x00ffffff));
            SetBkMode(dc, TRANSPARENT);
            if SetTextAlign(dc, TA_BASELINE) == u32::MAX {
                return None;
            }
            let drawn = if let Some(pitch) = cell {
                let advances = vec![pitch; text.len()];
                ExtTextOutW(dc, pad, baseline, ETO_OPTIONS(0), None, PCWSTR(text.as_ptr()), text.len() as u32, Some(advances.as_ptr()))
            } else {
                TextOutW(dc, pad, baseline, text)
            };
            if !drawn.as_bool() || !GdiFlush().as_bool() {
                return None;
            }
            // GDI does not define the alpha channel. White on black gives
            // per-pixel coverage through the grayscale green channel.
            let pixels = std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), n);
            let stride = width as usize;
            let top = pixels.iter().position(|p| p[1] != 0)? / stride;
            let bottom = pixels.iter().rposition(|p| p[1] != 0)? / stride + 1;
            let rows = pixels[top * stride..bottom * stride].chunks_exact(stride);
            let (mut left, mut right) = (stride, 0);
            for row in rows.clone() {
                if let Some(x) = row.iter().position(|p| p[1] != 0) {
                    left = left.min(x);
                    right = right.max(row.iter().rposition(|p| p[1] != 0)? + 1);
                }
            }
            let mut alpha = Vec::with_capacity((right - left) * (bottom - top));
            for row in rows {
                alpha.extend(row[left..right].iter().map(|p| p[1]));
            }
            Some(Glyphs { w: (right - left) as u32, h: (bottom - top) as u32, alpha, left: left as i32 - pad, top: top as i32 - baseline, advance })
        }
    }

    pub(super) fn error(&self, text: &str, alpha: &[u8], w: u32, h: u32) -> f32 {
        self.render(text).map_or(10., |g| registered(&g, alpha, w, h))
    }

    pub(super) fn estimate(text: &str, alpha: &[u8], w: u32, h: u32) -> Option<Self> {
        if !(1..=8192).contains(&w) || !(1..=512).contains(&h) || alpha.len() != (w * h) as usize || !alpha.iter().any(|&v| v > 0) {
            return None;
        }
        let text = units(text)?;
        if text.len() > 128 {
            return None;
        }
        // A small UI font can use an embedded bitmap strike rather than
        // grayscale outlines. Test like with like, and keep that mode for
        // drawing and measuring the replacement too.
        let ink = alpha.iter().filter(|&&v| v > 0).count();
        let edges = alpha.iter().filter(|&&v| (8..248).contains(&v)).count();
        let raster = if ink >= 12 && edges * 50 <= ink { Raster::Monochrome } else { Raster::Native };
        let mut choices = Vec::new();
        // Infer the em size from a probe of the *same* word. A run of
        // lowercase letters can be much shorter than the font's cap height.
        let probe = (h * 4 / 3).clamp(12, 40);
        for family in FAMILIES {
            for weight in [400, 700, 600] {
                if weight == 600 && family != "Segoe UI" {
                    continue;
                }
                for italic in [false, true] {
                    let mut face = Self { family, size: probe, weight, italic, raster };
                    let Some(sample) = face.raster(&text) else { continue };
                    let sx = w as f32 / sample.w as f32;
                    let sy = h as f32 / sample.h as f32;
                    let size = (probe as f32 * (sx + sy) / 2.).round().clamp(4., 512.) as u32;
                    let glyph = if size == probe {
                        sample
                    } else {
                        face.size = size;
                        let Some(actual) = face.raster(&text) else { continue };
                        actual
                    };
                    let error = difference(&glyph, alpha, w, h);
                    if error == 0. {
                        return Some(face);
                    }
                    choices.push((error, face));
                }
            }
        }
        // The normalised score is only a shortlist. At the final stage
        // compare at native resolution, including the estimated size itself.
        choices.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best = (f32::INFINITY, choices.first()?.1);
        for mode in [raster, Raster::Supersampled] {
            let fine = mode == Raster::Supersampled;
            if fine && (raster == Raster::Monochrome || best.0 < 0.018 || h > 68 || w > 480) {
                break;
            }
            for &(_, face) in choices.iter().take(if fine { 6 } else { 9 }) {
                for step in [0, -1, 1, -2, 2] {
                    let size = face.size.saturating_add_signed(step);
                    if !(4..=512).contains(&size) {
                        continue;
                    }
                    let candidate = Self { size, raster: mode, ..face };
                    if let Some(glyph) = candidate.raster(&text) {
                        let score = registered(&glyph, alpha, w, h);
                        if score < best.0 {
                            best = (score, candidate);
                            if score == 0. {
                                return Some(candidate);
                            }
                        }
                    }
                }
            }
        }
        // Some renderers round a monospaced font's cell at high resolution.
        // GDI's hinted advance at the target size can differ by a pixel per
        // letter. Fit the glyph size separately from that accumulated drift.
        let (loss, face) = best;
        if raster != Raster::Monochrome && loss > 0.015 && text.len() >= 3 && w <= 480 && h <= 68 && face.layout(&text, 1).is_some_and(|l| l.fixed_pitch) {
            // The wrong pitch can also make a heavy stroke look like two
            // thin ones. Recheck both weights with the same cell width.
            for step in [0, -1, 1, -2, 2] {
                let size = face.size.saturating_add_signed(step);
                if !(4..=128).contains(&size) {
                    continue;
                }
                for weight in [400, 700] {
                    let candidate = Self { size, weight, raster: Raster::WholeCells, ..face };
                    let Some(native) = candidate.layout(&text, 1) else { continue };
                    let Some(g) = candidate.raster(&text) else { continue };
                    if native.advance == g.advance {
                        continue;
                    }
                    let score = registered(&g, alpha, w, h);
                    // Require the alternative pitch to at least halve the
                    // error. Close calls retain the unmodified layout.
                    if score < loss * 0.5 && score < best.0 {
                        best = (score, candidate);
                    }
                }
            }
        }
        best.0.is_finite().then_some(best.1)
    }
}

// Cropping the antialiased fringe can change a word's box by a pixel.
// Compare the actual strokes at their original scale. Translate, never
// stretch, and keep unmatched ink in the denominator even outside the
// overlap. An exact raster match has zero loss.
fn registered(glyph: &Glyphs, alpha: &[u8], w: u32, h: u32) -> f32 {
    alignment(glyph, alpha, w, h).0
}

fn alignment(glyph: &Glyphs, alpha: &[u8], w: u32, h: u32) -> (f32, i32, i32) {
    if glyph.w == w && glyph.h == h && glyph.alpha == alpha {
        return (0., 0, 0);
    }
    // Limit work for very large titles and obviously different proportions.
    if w.max(glyph.w) * h.max(glyph.h) > 49_152 || w.abs_diff(glyph.w) > 4 + w / 8 || h.abs_diff(glyph.h) > 3 + h / 6 {
        return (difference(glyph, alpha, w, h), 0, (h as i32 - glyph.h as i32) / 2);
    }
    let energy = |a: &[u8]| a.iter().map(|&v| u64::from(v).pow(2)).sum::<u64>();
    let total = energy(alpha) + energy(&glyph.alpha);
    let (w, h, gw, gh) = (w as i32, h as i32, glyph.w as i32, glyph.h as i32);
    let mut best = (0, 0, 0);
    let offsets = |d: i32| d.div_euclid(2) - 1..=(d + 1).div_euclid(2) + 1;
    for dy in offsets(h - gh) {
        for dx in offsets(w - gw) {
            let span = w.min(gw + dx) - dx.max(0);
            if span <= 0 {
                continue;
            }
            let mut overlap = 0u64;
            for y in dy.max(0)..h.min(gh + dy) {
                let i = (y * w + dx.max(0)) as usize;
                let j = ((y - dy) * gw + (-dx).max(0)) as usize;
                let a = &alpha[i..i + span as usize];
                let b = &glyph.alpha[j..j + span as usize];
                // One GDI row is bounded by 32,767 pixels.
                overlap += u64::from(a.iter().zip(b).map(|(&a, &b)| u32::from(a) * u32::from(b)).sum::<u32>());
            }
            if overlap > best.0 {
                best = (overlap, dx, dy);
            }
        }
    }
    ((total - 2 * best.0) as f32 / total.max(1) as f32, best.1, best.2)
}

impl Glyphs {
    // Use the same alignment for the baseline and pen that won the match.
    // Native antialiasing may cover more of an edge than the screenshot.
    // Match the total ink by fitting a monotone curve a + t*a*(1-a).
    // This leaves the sampled foreground and transparent pixels unchanged.
    pub(super) fn calibrate(&self, alpha: &[u8], w: u32, h: u32) -> (i32, i32, f32) {
        let (loss, dx, dy) = alignment(self, alpha, w, h);
        if loss == 0. || loss > 0.12 {
            return (dx, dy, 0.);
        }
        let sum = |a: &[u8]| a.iter().map(|&v| i64::from(v)).sum::<i64>();
        let edge = self.alpha.iter().map(|&v| i64::from(v) * i64::from(255 - v)).sum::<i64>();
        let t = ((sum(alpha) - sum(&self.alpha)) as f32 * 255. / edge.max(1) as f32).clamp(-1., 1.);
        (dx, dy, t)
    }

    pub(super) fn adjust_edges(&mut self, scale: f32) {
        if scale == 0. {
            return;
        }
        for a in &mut self.alpha {
            let v = f32::from(*a);
            *a = (v + scale * v * (1. - v / 255.)).round() as u8;
        }
    }
}

// Compare normalised ink shapes and the unscaled dimensions. Sampling is
// bounded even when the input is a large title. Squared coverage in the
// denominator stops thin, mostly empty glyphs winning by default.
fn difference(glyph: &Glyphs, alpha: &[u8], w: u32, h: u32) -> f32 {
    let (cols, rows) = (w.min(192), h.min(48));
    let mut diff = 0u32;
    let mut norm = 0u32;
    for y in 0..rows {
        let ay = (2 * y + 1) * h / (2 * rows) * w;
        let by = (2 * y + 1) * glyph.h / (2 * rows) * glyph.w;
        for x in 0..cols {
            let ax = (2 * x + 1) * w / (2 * cols);
            let bx = (2 * x + 1) * glyph.w / (2 * cols);
            let a = u32::from(alpha[(ay + ax) as usize]);
            let b = u32::from(glyph.alpha[(by + bx) as usize]);
            diff += a.abs_diff(b).pow(2);
            norm += a * a + b * b;
        }
    }
    let width_error = glyph.w.abs_diff(w) as f32 / w as f32;
    let height_error = glyph.h.abs_diff(h) as f32 / h as f32;
    diff as f32 / norm.max(1) as f32 + 0.7 * width_error + 0.4 * height_error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_caret_offsets_follow_the_drawn_run() {
        for raster in [Raster::Native, Raster::Supersampled, Raster::Monochrome] {
            let face = Typeface { family: "Segoe UI", size: 30, weight: 400, italic: false, raster };
            assert_eq!(face.caret_positions(""), [0.]);
            let spaces = face.caret_positions("  ");
            assert!(spaces[1] > 0. && spaces[2] > spaces[1]);
            let text = " Wi Привет ";
            let x = face.caret_positions(text);
            assert_eq!(x[0], 0.);
            assert!(x[2] - x[1] > x[3] - x[2]);
            assert!(x.windows(2).all(|pair| pair[1] > pair[0]));
            assert_eq!(x.last().unwrap().round() as i32, face.render(text).unwrap().advance);
            let pair = face.caret_positions("A😀Б");
            assert_eq!(pair.len(), 5);
            assert_eq!(pair[1], pair[2]);
            assert!(pair[3] > pair[2] && pair[4] > pair[3]);
        }
    }

    #[test]
    fn finds_regular_and_bold_faces_from_tightly_cropped_ink() {
        for (text, family, weight, italic) in [("Пример", "Segoe UI", 400, false), ("Windows", "Arial", 700, true)] {
            let face = Typeface { family, size: 30, weight, italic, raster: Raster::Native };
            let ink = face.render(text).unwrap();
            assert_eq!(ink.alpha.len(), (ink.w * ink.h) as usize);
            assert!(ink.top < 0 && ink.advance > 0);
            let found = Typeface::estimate(text, &ink.alpha, ink.w, ink.h).unwrap();
            assert_eq!(found, face);
        }
    }

    #[test]
    fn a_faint_fringe_does_not_rescale_the_letter_shapes() {
        let face = Typeface { family: "Segoe UI", size: 28, weight: 400, italic: false, raster: Raster::Native };
        let text = "Settings";
        let ink = face.render(text).unwrap();
        let (w, h) = (ink.w + 2, ink.h + 1);
        let mut alpha = vec![0; (w * h) as usize];
        for (y, row) in ink.alpha.chunks_exact(ink.w as usize).enumerate() {
            let i = (y + 1) * w as usize + 2;
            alpha[i..i + row.len()].copy_from_slice(row);
        }
        alpha[0] = 6;
        let error = registered(&ink, &alpha, w, h);
        assert!(error > 0. && error < 0.001);
        assert_eq!(Typeface::estimate(text, &alpha, w, h), Some(face));
        // Losing an entire stroke must still cost something even if all
        // the pixels in the overlapping rectangle match.
        alpha[..w as usize].fill(255);
        assert!(registered(&ink, &alpha, w, h) > error);
    }
    #[test]
    fn registration_treats_both_masks_symmetrically() {
        let make = |w, h, alpha| Glyphs { w, h, alpha, left: 0, top: 0, advance: 0 };
        let a = make(2, 2, vec![0, 255, 180, 20]);
        let b = make(3, 1, vec![6, 180, 20]);
        let error = registered(&a, &b.alpha, b.w, b.h);
        assert_eq!(error, registered(&b, &a.alpha, a.w, a.h));
        assert!((0.0..=1.0).contains(&error));
        assert_eq!(registered(&a, &a.alpha, a.w, a.h), 0.);
    }

    #[test]
    fn antialiasing_adjustment_preserves_solid_ink_and_background() {
        let mut ink = Glyphs { w: 5, h: 1, alpha: vec![0, 64, 128, 192, 255], left: 0, top: 0, advance: 5 };
        let reference = [0, 40, 96, 168, 255];
        let (x, y, tone) = ink.calibrate(&reference, 5, 1);
        assert_eq!((x, y), (0, 0));
        ink.adjust_edges(tone);
        assert_eq!(ink.alpha, reference);
        assert_eq!(ink.calibrate(&reference, 5, 1), (0, 0, 0.));
    }

    #[test]
    fn retains_the_raster_mode_for_small_bitmap_text() {
        let face = Typeface { family: "Calibri", size: 17, weight: 400, italic: false, raster: Raster::Monochrome };
        let text = "Options";
        let glyph = face.render(text).unwrap();
        assert!(glyph.alpha.iter().all(|&a| a == 0 || a == 255));
        let found = Typeface::estimate(text, &glyph.alpha, glyph.w, glyph.h).unwrap();
        assert_eq!(found, face);
        assert!(found.render("Help").unwrap().alpha.iter().all(|&a| a == 0 || a == 255));
    }
    #[test]
    fn monospaced_advance_can_be_identical_at_different_font_sizes() {
        let word = "системы";
        let grid = Typeface { family: "Consolas", size: 30, weight: 700, italic: false, raster: Raster::WholeCells };
        let larger = Typeface { size: 31, raster: Raster::Supersampled, ..grid };
        let small_run = grid.render(word).unwrap();
        let large_run = larger.render(word).unwrap();
        assert_eq!(small_run.advance, large_run.advance);
        for (face, run) in [(grid, small_run), (larger, large_run)] {
            let found = Typeface::estimate(word, &run.alpha, run.w, run.h).unwrap();
            assert_eq!((found.family, found.weight, found.size), (face.family, face.weight, face.size));
            let stops = found.caret_positions(word);
            assert_eq!(*stops.last().unwrap(), run.advance as f32);
            assert!(stops.windows(2).all(|pair| pair[1] - pair[0] == stops[1]));
        }
    }

    #[test]
    fn cell_spacing_does_not_override_complex_text_or_a_proportional_face() {
        let grid = Typeface { family: "Consolas", size: 30, weight: 700, italic: false, raster: Raster::WholeCells };
        for (face, text) in [(grid, "A😀Б"), (grid, "e\u{301}"), (Typeface { family: "Arial", ..grid }, "WiWi")] {
            let normal = Typeface { raster: Raster::Supersampled, ..face };
            assert_eq!(face.caret_positions(text), normal.caret_positions(text));
            assert_eq!(face.render(text).unwrap().alpha, normal.render(text).unwrap().alpha);
        }
    }

    #[test]
    fn keeps_the_pen_position_separate_from_the_ink() {
        let face = Typeface { family: "Consolas", size: 26, weight: 400, italic: false, raster: Raster::Native };
        let plain = face.render("A").unwrap();
        let padded = face.render(" A ").unwrap();
        assert_eq!(plain.alpha, padded.alpha);
        assert_eq!(plain.top, padded.top);
        assert!(padded.left > plain.left && padded.advance > plain.advance);
        assert!(face.render("\r\n").is_none());
        assert!(Typeface::estimate("x", &[255], 2, 2).is_none());
        assert!(Typeface::estimate("x", &[0], 1, 1).is_none());
    }
}
