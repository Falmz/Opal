//! Pictures in and out of memory: icons, files, bitmaps.
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Premultiplied BGRA.
#[derive(Clone, PartialEq)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}
impl std::fmt::Debug for Pixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}x{}", self.w, self.h)
    }
}

impl Pixels {
    pub fn rgba(&self) -> Vec<u8> {
        self.bgra.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0], p[3]]).collect()
    }
    /// Shrink by averaging; used for colour extraction and blurring.
    pub fn shrink(&self, w: u32, h: u32) -> Pixels {
        let (w, h) = (w.clamp(1, self.w.max(1)), h.clamp(1, self.h.max(1)));
        if self.w == 0 || self.h == 0 || (w, h) == (self.w, self.h) {
            return self.clone();
        }
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        let scale = |i: u32, src: u32, dst: u32| (u64::from(i) * u64::from(src) / u64::from(dst)) as u32;
        for y in 0..h {
            let (y0, y1) = (scale(y, self.h, h), scale(y + 1, self.h, h));
            for x in 0..w {
                let (x0, x1) = (scale(x, self.w, w), scale(x + 1, self.w, w));
                let mut s = [0u64; 4];
                for yy in y0..y1 {
                    for p in self.bgra[((yy * self.w + x0) * 4) as usize..((yy * self.w + x1) * 4) as usize].as_chunks::<4>().0 {
                        for i in 0..4 {
                            s[i] += u64::from(p[i]);
                        }
                    }
                }
                let n = u64::from(y1 - y0) * u64::from(x1 - x0);
                out.extend(s.map(|v| (v / n) as u8));
            }
        }
        Pixels { w, h, bgra: out }
    }
    /// Three box passes: close to a Gaussian and fast.
    pub fn blur(&mut self, radius: usize) {
        let (w, h) = (self.w as usize, self.h as usize);
        if w == 0 || h == 0 || radius == 0 {
            return;
        }
        let mut tmp = vec![0u8; self.bgra.len()];
        let pass = |src: &[u8], dst: &mut [u8], n: usize, lines: usize, step: usize, line: usize| {
            for l in 0..lines {
                let at = |i: isize| l * line + (i.clamp(0, n as isize - 1) as usize) * step;
                for c in 0..4 {
                    let r = radius as isize;
                    let mut sum: u32 = (-r..=r).map(|i| src[at(i) + c] as u32).sum();
                    for i in 0..n as isize {
                        dst[at(i) + c] = (sum / (2 * r as u32 + 1)) as u8;
                        sum = sum + src[at(i + r + 1) + c] as u32 - src[at(i - r) + c] as u32;
                    }
                }
            }
        };
        for _ in 0..3 {
            pass(&self.bgra, &mut tmp, w, h, 4, w * 4);
            pass(&tmp, &mut self.bgra, h, w, w * 4, 4);
        }
    }
}

pub(crate) fn wic() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}
// Use the full-desktop capture limit for untrusted images too. WIC accepts
// only a DWORD stride and buffer size, even in a 64-bit process.
pub(crate) fn pixel_bytes(w: u32, h: u32) -> Option<usize> {
    let count = u64::from(w) * u64::from(h);
    (1..=128 * 1024 * 1024).contains(&count).then(|| count as usize * 4)
}

fn pixel_buffer(w: u32, h: u32) -> Result<Vec<u8>> {
    let len = pixel_bytes(w, h).ok_or_else(|| Error::from(E_INVALIDARG))?;
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(len).map_err(|_| Error::from(E_OUTOFMEMORY))?;
    buffer.resize(len, 0);
    Ok(buffer)
}

fn copy_out(f: &IWICImagingFactory, src: &IWICBitmapSource, max: u32) -> Result<Pixels> {
    unsafe {
        let (mut w, mut h) = (0, 0);
        src.GetSize(&mut w, &mut h)?;
        if pixel_bytes(w, h).is_none() {
            return Err(E_FAIL.into());
        }
        let mut src = src.clone();
        if max > 0 && w.max(h) > max {
            let k = max as f64 / w.max(h) as f64;
            (w, h) = (((w as f64 * k) as u32).max(1), ((h as f64 * k) as u32).max(1));
            let s = f.CreateBitmapScaler()?;
            s.Initialize(&src, w, h, WICBitmapInterpolationModeFant)?;
            src = s.cast()?;
        }
        let c = f.CreateFormatConverter()?;
        c.Initialize(&src, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut bgra = pixel_buffer(w, h)?;
        c.CopyPixels(std::ptr::null(), w * 4, &mut bgra)?;
        Ok(Pixels { w, h, bgra })
    }
}
/// Decode a picture file, scaled down so that its longer side is at most `max` (0: as it is).
pub fn load(path: &str, max: u32) -> Result<Pixels> {
    unsafe {
        let f = wic()?;
        let d = f.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        // Icon files hold several sizes; take the biggest.
        let mut best: Option<(u32, IWICBitmapFrameDecode)> = None;
        for i in 0..d.GetFrameCount()?.min(16) {
            let fr = d.GetFrame(i)?;
            let (mut w, mut h) = (0, 0);
            fr.GetSize(&mut w, &mut h)?;
            if best.as_ref().is_none_or(|b| w > b.0) {
                best = Some((w, fr));
            }
        }
        let (_, fr) = best.ok_or(Error::from(E_FAIL))?;
        copy_out(&f, &fr.cast()?, max)
    }
}

/// Decode directly from an already checked history file. Keep the handle
/// alive through CopyPixels and never open the pathname a second time.
pub fn png_preview(file: &std::fs::File, max: u32) -> Result<Pixels> {
    use std::os::windows::io::AsRawHandle;
    unsafe {
        let f = wic()?;
        let decoder = f.CreateDecoderFromFileHandle(file.as_raw_handle() as usize, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        if decoder.GetContainerFormat()? != GUID_ContainerFormatPng {
            return Err(E_INVALIDARG.into());
        }
        copy_out(&f, &decoder.GetFrame(0)?.cast()?, max)
    }
}

/// Decode the first still at full resolution for the editor. Reject excessive
/// dimensions before creating a rotator, converter or decoded pixel buffer.
pub fn load_for_editing(path: &str) -> Result<Pixels> {
    unsafe {
        let f = wic()?;
        let decoder = f.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        if !editable_size(w, h) {
            return Err(E_INVALIDARG.into());
        }
        let mut src: IWICBitmapSource = frame.cast()?;
        // Orient mirrored portraits explicitly in display order.
        let transforms: &[WICBitmapTransformOptions] = match orientation(&frame) {
            2 => &[WICBitmapTransformFlipHorizontal],
            3 => &[WICBitmapTransformRotate180],
            4 => &[WICBitmapTransformFlipVertical],
            5 => &[WICBitmapTransformRotate90, WICBitmapTransformFlipHorizontal],
            6 => &[WICBitmapTransformRotate90],
            7 => &[WICBitmapTransformRotate90, WICBitmapTransformFlipVertical],
            8 => &[WICBitmapTransformRotate270],
            _ => &[],
        };
        for &transform in transforms {
            let rotator = f.CreateBitmapFlipRotator()?;
            rotator.Initialize(&src, transform)?;
            src = rotator.cast()?;
        }
        copy_out(&f, &src, 0)
    }
}

fn editable_size(w: u32, h: u32) -> bool {
    w.min(h) != 0 && w.max(h) <= 32_768 && u64::from(w) * u64::from(h) <= 64_000_000
}

fn orientation(frame: &IWICBitmapFrameDecode) -> u16 {
    use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToUInt16WithDefault, PROPVARIANT};
    unsafe {
        let Ok(reader) = frame.GetMetadataQueryReader() else { return 1 };
        for key in [w!("/app1/ifd/{ushort=274}"), w!("/ifd/{ushort=274}")] {
            let mut value = PROPVARIANT::default();
            let found = reader.GetMetadataByName(key, &mut value).is_ok();
            let orientation = PropVariantToUInt16WithDefault(&value, 1);
            let _ = PropVariantClear(&mut value);
            if found {
                return orientation;
            }
        }
    }
    1
}

pub fn decode(bytes: &[u8], max: u32) -> Result<Pixels> {
    if bytes.is_empty() || bytes.len() > u32::MAX as usize {
        return Err(E_INVALIDARG.into());
    }
    unsafe {
        let f = wic()?;
        let s = f.CreateStream()?;
        s.InitializeFromMemory(bytes)?;
        let d = f.CreateDecoderFromStream(&s, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        copy_out(&f, &d.GetFrame(0)?.cast()?, max)
    }
}
pub fn save_png(path: &std::path::Path, p: &Pixels) -> Result<()> {
    write_png(p, |f| unsafe {
        let s = f.CreateStream()?;
        s.InitializeFromFilename(&HSTRING::from(path.as_os_str()), GENERIC_WRITE.0)?;
        s.cast()
    })
}

/// Hold the encoder output against writes and renames while the editor
/// checks it. On cancellation the handle closes before the cleanup guard.
pub struct PendingPicture<'a> {
    file: std::fs::File,
    staged: StagedPicture<'a>,
}

impl<'a> PendingPicture<'a> {
    pub fn png(path: &'a std::path::Path, p: &Pixels) -> Result<Self> {
        let staged = StagedPicture::stage(path, p, None)?;
        let file = crate::checked_file::open(&staged.tmp, false).ok_or_else(|| Error::from(E_FAIL))?;
        Ok(Self { file, staged })
    }

    pub fn file(&self) -> &std::fs::File {
        &self.file
    }

    pub fn commit(self, replace: bool) -> Result<()> {
        drop(self.file);
        self.staged.commit(replace)
    }
}

struct StagedPicture<'a> {
    destination: &'a std::path::Path,
    tmp: std::path::PathBuf,
    cleanup: bool,
}

impl Drop for StagedPicture<'_> {
    fn drop(&mut self) {
        if self.cleanup {
            let _ = std::fs::remove_file(&self.tmp);
        }
    }
}

impl<'a> StagedPicture<'a> {
    fn stage(destination: &'a std::path::Path, p: &Pixels, original: Option<&[u8]>) -> Result<Self> {
        use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;
        let tmp = destination.with_file_name(format!(".opal-{:?}.tmp", GUID::new()?));
        let mode = STGM_READWRITE | STGM_SHARE_EXCLUSIVE | STGM_FAILIFTHERE;
        let mut pending = Self { destination, tmp, cleanup: false };
        // Declare the stream last so it closes before cleanup on all exits.
        let stream = unsafe { SHCreateStreamOnFileEx(&HSTRING::from(pending.tmp.as_os_str()), mode.0, 0, true, None)? };
        pending.cleanup = true;
        if let Some(bytes) = original {
            let len = u32::try_from(bytes.len()).map_err(|_| Error::from(E_INVALIDARG))?;
            let mut written = 0;
            unsafe { stream.Write(bytes.as_ptr().cast(), len, Some(&mut written)).ok()? };
            if written != len || len == 0 {
                return Err(E_FAIL.into());
            }
        } else {
            write_png(p, |_| Ok(stream.clone()))?;
        }
        unsafe { stream.Commit(STGC_DEFAULT)? };
        Ok(pending)
    }

    fn commit(mut self, replace: bool) -> Result<()> {
        use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH};
        let mut flags = MOVEFILE_WRITE_THROUGH;
        if replace {
            flags |= MOVEFILE_REPLACE_EXISTING;
        }
        unsafe { MoveFileExW(&HSTRING::from(self.tmp.as_os_str()), &HSTRING::from(self.destination.as_os_str()), flags)? };
        self.cleanup = false;
        Ok(())
    }
}

/// Never replace a history entry, even if two captures chose the same name.
pub fn store_picture(path: &std::path::Path, p: &Pixels, original: Option<&[u8]>) -> Result<()> {
    StagedPicture::stage(path, p, original)?.commit(false)
}

fn write_png(p: &Pixels, destination: impl FnOnce(&IWICImagingFactory) -> Result<IStream>) -> Result<()> {
    if pixel_bytes(p.w, p.h) != Some(p.bgra.len()) {
        return Err(E_INVALIDARG.into());
    }
    unsafe {
        let f = wic()?;
        let bmp = f.CreateBitmapFromMemory(p.w, p.h, &GUID_WICPixelFormat32bppPBGRA, p.w * 4, &p.bgra)?;
        let c = f.CreateFormatConverter()?;
        c.Initialize(&bmp, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let s = destination(&f)?;
        let e = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        e.Initialize(&s, WICBitmapEncoderNoCache)?;
        let mut fr = None;
        e.CreateNewFrame(&mut fr, std::ptr::null_mut())?;
        let fr = fr.ok_or(Error::from(E_FAIL))?;
        fr.Initialize(None)?;
        fr.SetSize(p.w, p.h)?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        fr.SetPixelFormat(&mut fmt)?;
        fr.WriteSource(&c, std::ptr::null())?;
        fr.Commit()?;
        e.Commit()
    }
}

/// Pixels of a GDI bitmap. Frees nothing.
pub fn from_hbitmap(b: HBITMAP) -> Option<Pixels> {
    bitmap(b, i32::MAX)
}

// Shell providers can return a different size from the one requested.
// Check both axes before allocating the GDI copy or squaring a trimmed icon.
const MAX_SHELL_EDGE: i32 = 1024;
pub(crate) fn shell_bitmap(b: HBITMAP) -> Option<Pixels> {
    bitmap(b, MAX_SHELL_EDGE)
}

fn bitmap(b: HBITMAP, max_edge: i32) -> Option<Pixels> {
    unsafe {
        let mut m = BITMAP::default();
        if GetObjectW(b.into(), size_of::<BITMAP>() as i32, Some(&mut m as *mut _ as _)) == 0 || m.bmWidth <= 0 || m.bmHeight == 0 {
            return None;
        }
        let (w, h) = (m.bmWidth, m.bmHeight.checked_abs()?);
        if w.max(h) > max_edge {
            return None;
        }
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut bgra = pixel_buffer(w as u32, h as u32).ok()?;
        let dc = GetDC(None);
        if dc.is_invalid() {
            return None;
        }
        let n = GetDIBits(dc, b, 0, h as u32, Some(bgra.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        (n == h).then_some(Pixels { w: w as u32, h: h as u32, bgra })
    }
}
fn premultiply(p: &mut Pixels) {
    for q in p.bgra.as_chunks_mut::<4>().0 {
        let a = q[3] as u32;
        for c in &mut q[..3] {
            *c = (*c as u32 * a / 255) as u8;
        }
    }
}
pub fn from_hicon(icon: HICON) -> Option<Pixels> {
    unsafe {
        let mut i = ICONINFO::default();
        GetIconInfo(icon, &mut i).ok()?;
        let color = (!i.hbmColor.is_invalid()).then(|| shell_bitmap(i.hbmColor)).flatten();
        let needs_mask = color.as_ref().is_some_and(|p| p.bgra.as_chunks::<4>().0.iter().all(|q| q[3] == 0));
        let mask = needs_mask.then(|| shell_bitmap(i.hbmMask)).flatten();
        let _ = DeleteObject(i.hbmColor.into());
        let _ = DeleteObject(i.hbmMask.into());
        let mut p = color?;
        if needs_mask {
            // An old icon without alpha: the mask says what is transparent.
            let m = mask?;
            if (m.w, m.h) != (p.w, p.h) {
                return None;
            }
            for (q, m) in p.bgra.as_chunks_mut::<4>().0.iter_mut().zip(m.bgra.as_chunks::<4>().0) {
                q[3] = if m[0] == 0 { 255 } else { 0 };
            }
        }
        premultiply(&mut p);
        Some(p)
    }
}
/// Trim transparent margins, so icons from different sources end up the same size.
pub fn trim(p: Pixels) -> Pixels {
    let (w, h) = (p.w as usize, p.h as usize);
    let on = |x: usize, y: usize| p.bgra[(y * w + x) * 4 + 3] > 12;
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if on(x, y) {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
    }
    if x1 <= x0 {
        return p;
    }
    // Keep it square and centred.
    let s = (x1 - x0).max(y1 - y0);
    if s > MAX_SHELL_EDGE as usize || s * 100 >= w.max(h) * 92 {
        return p;
    }
    let (cx, cy) = (x0 + x1, y0 + y1);
    let mut out = vec![0u8; s * s * 4];
    for y in 0..s {
        for x in 0..s {
            let (sx, sy) = ((cx + 2 * x) as isize - s as isize, (cy + 2 * y) as isize - s as isize);
            let (sx, sy) = (sx / 2, sy / 2);
            if sx >= 0 && sy >= 0 && (sx as usize) < w && (sy as usize) < h {
                let i = (sy as usize * w + sx as usize) * 4;
                out[(y * s + x) * 4..][..4].copy_from_slice(&p.bgra[i..i + 4]);
            }
        }
    }
    Pixels { w: s as u32, h: s as u32, bgra: out }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_size_is_checked_before_allocating_or_calling_wic() {
        assert_eq!(pixel_bytes(16_384, 8192), Some(512 * 1024 * 1024));
        for (w, h) in [(0, 1), (10, 0), (16_384, 8193), (u32::MAX, u32::MAX)] {
            assert!(pixel_buffer(w, h).is_err());
        }
    }

    #[test]
    fn wide_thumbnails_preserve_the_last_column_without_overflow() {
        let mut p = Pixels { w: 100_000, h: 1, bgra: vec![0; 400_000] };
        p.bgra[399_992..].fill(210);
        assert_eq!(&p.shrink(50_000, 1).bgra[199_996..], &[210; 4]);
    }
    #[test]
    fn editor_bounds_both_axes_and_the_total_pixel_count() {
        assert!(editable_size(8_000, 8_000));
        for (w, h) in [(0, 40), (40, 0), (1, 32_769), (32_769, 1), (8_000, 8_001), (u32::MAX, u32::MAX)] {
            assert!(!editable_size(w, h));
        }
    }
    #[test]
    fn shell_limit_does_not_apply_to_desktop_bitmaps() {
        unsafe {
            let b = CreateBitmap(MAX_SHELL_EDGE + 1, 1, 1, 32, None);
            assert!(!b.is_invalid());
            let icon = shell_bitmap(b);
            let desktop = from_hbitmap(b);
            let _ = DeleteObject(b.into());
            assert!(icon.is_none());
            assert_eq!(desktop.unwrap().w, MAX_SHELL_EDGE as u32 + 1);
        }
    }

    #[test]
    fn trimming_a_wide_image_cannot_allocate_a_giant_square() {
        let mut p = Pixels { w: 100_000, h: 1, bgra: vec![0; 400_000] };
        p.bgra[3] = 255;
        p.bgra[200_003] = 255;
        let t = trim(p);
        assert_eq!((t.w, t.h, t.bgra.len()), (100_000, 1, 400_000));
    }

    #[test]
    fn trimming_keeps_the_drawing() {
        let mut p = Pixels { w: 32, h: 32, bgra: vec![0; 32 * 32 * 4] };
        for y in 12..20 {
            for x in 8..24 {
                p.bgra[(y * 32 + x) * 4 + 3] = 255;
            }
        }
        let t = trim(p);
        assert_eq!((t.w, t.h), (16, 16));
        assert_eq!(t.bgra.as_chunks::<4>().0.iter().filter(|q| q[3] == 255).count(), 8 * 16);
    }
    #[test]
    fn blur_keeps_brightness() {
        let mut p = Pixels { w: 40, h: 20, bgra: vec![100; 40 * 20 * 4] };
        p.blur(6);
        assert!(p.bgra.iter().all(|v| *v == 100));
        assert_eq!(p.shrink(4, 4).bgra, vec![100; 64]);
    }
}
