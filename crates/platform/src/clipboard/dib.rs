//! Packed CF_DIB, without a desktop DC or an intermediate HBITMAP.
//! Decode only layouts whose palette, masks and complete rows fit the block.
use crate::image::{pixel_bytes, Pixels};
use windows::Win32::Graphics::Gdi::{BI_BITFIELDS, BI_RGB};

const HEADER: usize = 40;

fn word(b: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(b[offset..offset + 4].try_into().unwrap())
}

#[derive(Clone, Copy)]
struct Channel {
    shift: u32,
    max: u32,
}

impl Channel {
    fn new(mask: u32, bits: u16) -> Option<Self> {
        if mask == 0 || mask.leading_zeros() < 32 - u32::from(bits) {
            return None;
        }
        let shift = mask.trailing_zeros();
        let max = mask >> shift;
        (max & max.wrapping_add(1) == 0).then_some(Self { shift, max })
    }

    fn value(self, pixel: u32) -> u8 {
        let v = u64::from((pixel >> self.shift) & self.max);
        ((v * 255 + u64::from(self.max / 2)) / u64::from(self.max)) as u8
    }
}

pub(super) fn decode(b: &[u8]) -> Option<Pixels> {
    let header = b.get(..HEADER)?;
    let size = word(header, 0) as usize;
    let w = word(header, 4);
    let height = word(header, 8) as i32;
    let h = height.unsigned_abs();
    let bits = u16::from_le_bytes([header[14], header[15]]);
    let compression = word(header, 16);
    let colors = word(header, 32) as usize;
    let len = pixel_bytes(w, h)?;
    if !matches!(size, 40 | 52 | 56 | 108 | 124) || w > 20_000 || h > 20_000 || header[12..14] != [1, 0] || !matches!(bits, 8 | 16 | 24 | 32) || colors > 256 {
        return None;
    }
    let mut offset = size;
    let masks = if compression == BI_BITFIELDS.0 && matches!(bits, 16 | 32) {
        let fields = b.get(40..52)?;
        offset = offset.max(52);
        [word(fields, 8), word(fields, 4), word(fields, 0)]
    } else if compression == BI_RGB.0 {
        if bits == 16 {
            [0x1f, 0x3e0, 0x7c00]
        } else {
            [0xff, 0xff00, 0xff0000]
        }
    } else {
        return None;
    };
    let palette_len = if bits == 8 && colors == 0 { 256 } else { colors };
    let start = offset + 4 * palette_len;
    let palette = b.get(offset..start)?.as_chunks::<4>().0;
    let stride = (w as usize * bits as usize).div_ceil(32) * 4;
    let rows = b.get(start..start + stride * h as usize)?;
    let channels = if bits == 16 || (bits == 32 && masks != [0xff, 0xff00, 0xff0000]) {
        let [blue, green, red] = masks;
        if blue & green != 0 || (blue | green) & red != 0 {
            return None;
        }
        Some([Channel::new(blue, bits)?, Channel::new(green, bits)?, Channel::new(red, bits)?])
    } else {
        None
    };
    let mut bgra = Vec::new();
    bgra.try_reserve_exact(len).ok()?;
    for y in 0..h {
        let row = if height < 0 { y } else { h - 1 - y } as usize;
        let line = &rows[row * stride..(row + 1) * stride];
        if let Some(fields) = channels {
            for p in line.chunks_exact(bits as usize / 8).take(w as usize) {
                let v = if bits == 16 { u32::from(u16::from_le_bytes([p[0], p[1]])) } else { word(p, 0) };
                bgra.extend(fields.map(|field| field.value(v)));
                bgra.push(255);
            }
        } else if bits == 8 {
            for &index in &line[..w as usize] {
                bgra.extend_from_slice(&palette.get(index as usize)?[..3]);
                bgra.push(255);
            }
        } else if bits == 24 {
            for p in line.as_chunks::<3>().0.iter().take(w as usize) {
                bgra.extend_from_slice(p);
                bgra.push(255);
            }
        } else {
            // CF_DIB reserves the fourth byte. PNG carries actual alpha.
            let at = bgra.len();
            bgra.extend_from_slice(line);
            for p in bgra[at..].as_chunks_mut::<4>().0 {
                p[3] = 255;
            }
        }
    }
    Some(Pixels { w, h, bgra })
}

pub(super) fn size(p: &Pixels) -> Option<usize> {
    (pixel_bytes(p.w, p.h)? == p.bgra.len()).then_some(HEADER + p.bgra.len())
}

// Write directly into the clipboard allocation, bottom-up on white.
pub(super) fn encode(p: &Pixels, out: &mut [u8]) {
    let (header, data) = out.split_at_mut(HEADER);
    header.fill(0);
    header[..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
    header[4..8].copy_from_slice(&p.w.to_le_bytes());
    header[8..12].copy_from_slice(&p.h.to_le_bytes());
    header[12..16].copy_from_slice(&[1, 0, 32, 0]);
    let stride = p.w as usize * 4;
    for (row, dst) in p.bgra.chunks_exact(stride).rev().zip(data.chunks_exact_mut(stride)) {
        for (&[b, g, r, a], pixel) in row.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
            let rest = 255 - a;
            *pixel = [b.saturating_add(rest), g.saturating_add(rest), r.saturating_add(rest), 255];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bitmap(w: u32, height: i32, bits: u16, bytes: &[u8]) -> Vec<u8> {
        let mut b = vec![0; HEADER];
        b[0] = 40;
        b[4..8].copy_from_slice(&w.to_le_bytes());
        b[8..12].copy_from_slice(&height.to_le_bytes());
        b[12] = 1;
        b[14..16].copy_from_slice(&bits.to_le_bytes());
        b.extend_from_slice(bytes);
        b
    }

    #[test]
    fn padded_bgr_rows_support_both_orders_and_reserved_alpha_is_opaque() {
        for height in [-2, 2] {
            let b = bitmap(1, height, 24, &[1, 2, 3, 99, 4, 5, 6, 99]);
            let rows = decode(&b).unwrap().bgra;
            assert_eq!(rows, if height < 0 { [1, 2, 3, 255, 4, 5, 6, 255] } else { [4, 5, 6, 255, 1, 2, 3, 255] });
            for cut in 0..b.len() {
                assert!(decode(&b[..cut]).is_none());
            }
        }
        assert_eq!(decode(&bitmap(1, 1, 32, &[1, 2, 3, 0])).unwrap().bgra, [1, 2, 3, 255]);
    }

    #[test]
    fn indexed_pixels_never_read_past_the_palette() {
        let mut b = bitmap(2, 1, 8, &[10, 20, 30, 0, 40, 50, 60, 0, 1, 0, 0, 0]);
        b[32] = 2;
        assert_eq!(decode(&b).unwrap().bgra, [40, 50, 60, 255, 10, 20, 30, 255]);
        b[48] = 2;
        assert!(decode(&b).is_none());
        b[32] = 0;
        assert!(decode(&b).is_none());
    }

    #[test]
    fn rgb555_and_bitfields_work_with_external_and_embedded_masks() {
        let rgb = bitmap(1, 1, 16, &[0x1f, 0x7c, 0, 0]);
        assert_eq!(decode(&rgb).unwrap().bgra, [255, 0, 255, 255]);
        for size in [40, 52, 56, 108, 124] {
            let mut b = bitmap(1, 1, 16, &[0, 248, 0, 0, 224, 7, 0, 0, 31, 0, 0, 0]);
            b[0] = size;
            b[16] = BI_BITFIELDS.0 as u8;
            b.resize((size as usize).max(52), 0);
            b.extend_from_slice(&[224, 7, 0, 0]);
            assert_eq!(decode(&b).unwrap().bgra, [0, 255, 0, 255]);
            for bad in [0u32, 1, 0xa000, 0x1_0000] {
                b[40..44].copy_from_slice(&bad.to_le_bytes());
                assert!(decode(&b).is_none());
            }
        }
    }

    #[test]
    fn corrupt_dimensions_headers_and_compression_are_rejected() {
        for (offset, value) in [(0, 0), (0, 41), (0, u32::MAX), (4, 0), (4, u32::MAX), (8, i32::MIN as u32), (12, 0), (16, 1), (16, 5), (32, 257)] {
            let mut b = bitmap(1, 1, 32, &[0; 4]);
            b[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert!(decode(&b).is_none());
        }
        assert!(decode(&bitmap(20_000, 20_000, 32, &[])).is_none());
    }
}
