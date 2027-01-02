//! Reading and writing the clipboard. Anything a password manager marks as secret is ignored.
mod dib;
use crate::image::Pixels;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::*;
use windows::Win32::UI::Shell::*;

#[derive(Clone, Debug, PartialEq)]
pub enum Clip {
    Text(String),
    Files(Vec<String>),
    Image(Pixels),
    /// A picture as a PNG file has it, with whatever is transparent in it.
    Png(Vec<u8>),
}

struct Open;
impl Open {
    fn new(owner: isize) -> Option<Open> {
        // Another program may be holding it for a moment.
        for _ in 0..8 {
            if unsafe { OpenClipboard(Some(crate::util::hwnd(owner))) }.is_ok() {
                return Some(Open);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        None
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// The window that last put something in.
pub fn owner() -> isize {
    unsafe { GetClipboardOwner() }.map_or(0, crate::util::id)
}
/// The program that window belongs to, if it can be told.
pub fn owner_program() -> Option<String> {
    let h = unsafe { GetClipboardOwner() }.ok()?;
    crate::util::process_path(crate::wins::pid(h))
}
/// Ask to be told, through `WM_CLIPBOARDUPDATE`, when the clipboard changes.
pub fn watch(h: isize) {
    unsafe {
        let _ = AddClipboardFormatListener(crate::util::hwnd(h));
    }
}

/// More than this is not something to keep a note of.
const LONGEST: usize = 200_000;
/// The name under which programs leave a picture as a PNG file.
const PNG: PCWSTR = w!("PNG");

// Limit encoded data as well as decoded pixels. A small PNG can describe
// a very large image, and a clipboard allocation can exceed the payload.
pub const MAX_PNG_BYTES: usize = 512 * 1024 * 1024;

struct Locked(HGLOBAL);
impl Drop for Locked {
    fn drop(&mut self) {
        let _ = unsafe { GlobalUnlock(self.0) };
    }
}

// The borrowed bytes cannot escape the lock or the clipboard session.
unsafe fn inspect<T>(g: HGLOBAL, read: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
    unsafe {
        let size = GlobalSize(g);
        if size == 0 || size > isize::MAX as usize {
            return None;
        }
        let p = GlobalLock(g).cast::<u8>();
        if p.is_null() {
            return None;
        }
        let _lock = Locked(g);
        read(std::slice::from_raw_parts(p, size))
    }
}

/// Text in a block of memory that another program filled, with or without a zero at its end.
/// # Safety
/// `g` must be a live handle.
pub unsafe fn text_in(g: HGLOBAL) -> Option<String> {
    unsafe { inspect(g, decode_text) }
}

fn decode_text(bytes: &[u8]) -> Option<String> {
    let units = bytes.as_chunks::<2>().0.iter().take(LONGEST).map(|c| u16::from_le_bytes(*c)).take_while(|&c| c != 0);
    let mut text = String::new();
    for decoded in char::decode_utf16(units) {
        text.push(decoded.unwrap_or(char::REPLACEMENT_CHARACTER));
        if text.len() >= LONGEST {
            return None;
        }
    }
    (!text.trim().is_empty()).then_some(text)
}

fn with_data<T>(format: u32, read: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
    unsafe { inspect(HGLOBAL(GetClipboardData(format).ok()?.0), read) }
}

fn allow_history(data: &[u8]) -> Option<()> {
    // A malformed or unavailable opt-in is not consent to store a secret.
    data.starts_with(&1u32.to_le_bytes()).then_some(())
}

// A global allocation may have padding or unrelated data after IEND.
// Check the dimensions before copying it. WIC still validates the image.
fn png_payload(data: &[u8]) -> Option<&[u8]> {
    if data.len() > MAX_PNG_BYTES || !data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let number = |bytes: &[u8]| u32::from_be_bytes(bytes.try_into().unwrap());
    let header = data.get(8..33)?;
    if number(&header[..4]) != 13 || &header[4..8] != b"IHDR" {
        return None;
    }
    crate::image::pixel_bytes(number(&header[8..12]), number(&header[12..16]))?;
    let mut at = 33;
    while let Some(chunk) = data.get(at..at + 12) {
        let length = number(&chunk[..4]) as usize;
        if &chunk[4..8] == b"IEND" {
            return (length == 0).then_some(&data[..at + 12]);
        }
        at = (at + 12).checked_add(length)?;
        if at > data.len() {
            return None;
        }
    }
    None
}

fn png_data(data: &[u8]) -> Option<Vec<u8>> {
    let data = png_payload(data)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(data.len()).ok()?;
    bytes.extend_from_slice(data);
    Some(bytes)
}

pub fn read(owner: isize) -> Option<Clip> {
    read_changed(owner, &mut 0)
}

/// An edit field never needs an image conversion or a list of files.
pub fn read_text(owner: isize) -> Option<String> {
    let _open = Open::new(owner)?;
    read_open(true).and_then(|clip| match clip {
        Clip::Text(text) => Some(text),
        _ => None,
    })
}

/// Several notifications may refer to the same clipboard contents. Check while
/// open, before copying or decoding a potentially large bitmap. Zero is unknown.
pub fn read_changed(owner: isize, last: &mut u32) -> Option<Clip> {
    read_if_changed(owner, last, 0)
}

pub fn read_external(host: isize, last: &mut u32) -> Option<Clip> {
    read_if_changed(0, last, host)
}

fn read_if_changed(window: isize, last: &mut u32, host: isize) -> Option<Clip> {
    unsafe {
        let _open = Open::new(window)?;
        // A pending external notification may have been overtaken by
        // Opal's own copy, including a capture with history disabled.
        if host != 0 && owner() == host {
            return None;
        }
        let sequence = GetClipboardSequenceNumber();
        if sequence != 0 && sequence == *last {
            return None;
        }
        let clip = read_open(false)?;
        *last = GetClipboardSequenceNumber();
        Some(clip)
    }
}

fn read_open(text_only: bool) -> Option<Clip> {
    unsafe {
        let has = |f: u32| IsClipboardFormatAvailable(f).is_ok();
        for name in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("Clipboard Viewer Ignore")] {
            let format = RegisterClipboardFormatW(name);
            if format == 0 || has(format) {
                return None;
            }
        }
        let history = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
        if history == 0 {
            return None;
        }
        if has(history) {
            with_data(history, allow_history)?;
        }
        if !text_only && has(CF_HDROP.0 as u32) {
            let d = HDROP(GetClipboardData(CF_HDROP.0 as u32).ok()?.0);
            let files = dropped(d);
            return (!files.is_empty()).then_some(Clip::Files(files));
        }
        if has(CF_UNICODETEXT.0 as u32) {
            return text_in(HGLOBAL(GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?.0)).map(Clip::Text);
        }
        if text_only {
            return None;
        }
        // The usual bitmap knows nothing of transparency.
        let png = RegisterClipboardFormatW(PNG);
        if let Some(b) = has(png).then(|| with_data(png, png_data)).flatten() {
            return Some(Clip::Png(b));
        }
        if has(CF_DIB.0 as u32) {
            return with_data(CF_DIB.0 as u32, dib::decode).map(Clip::Image);
        }
        None
    }
}

/// Paths carried by a drag or a file copy.
pub fn dropped(d: HDROP) -> Vec<String> {
    unsafe {
        (0..DragQueryFileW(d, u32::MAX, None).min(500))
            .filter_map(|i| {
                let len = DragQueryFileW(d, i, None);
                if !(1..=32_767).contains(&len) {
                    return None;
                }
                let mut b = vec![0u16; len as usize + 1];
                (DragQueryFileW(d, i, Some(&mut b)) == len).then(|| crate::util::text(&b))
            })
            .collect()
    }
}

// Own a prepared clipboard block until Windows accepts it. Build the image
// before opening the clipboard, so decoding or allocation failure cannot
// clear the user's previous copy.
struct Block(HGLOBAL);

impl Drop for Block {
    fn drop(&mut self) {
        let _ = unsafe { GlobalFree(Some(self.0)) };
    }
}

impl Block {
    fn new(len: usize, fill: impl FnOnce(&mut [u8])) -> Option<Self> {
        if len == 0 || len > isize::MAX as usize {
            return None;
        }
        unsafe {
            let block = Self(GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, len).ok()?);
            let ptr = GlobalLock(block.0).cast::<u8>();
            if ptr.is_null() {
                return None;
            }
            let _lock = Locked(block.0);
            fill(std::slice::from_raw_parts_mut(ptr, len));
            Some(block)
        }
    }

    fn bytes(data: &[u8]) -> Option<Self> {
        Self::new(data.len(), |out| out.copy_from_slice(data))
    }

    fn image(p: &Pixels) -> Option<Self> {
        Self::new(dib::size(p)?, |out| dib::encode(p, out))
    }

    fn text(s: &str) -> Option<Self> {
        let len = s.encode_utf16().count().checked_add(1)?.checked_mul(2)?;
        Self::new(len, |out| {
            for (dst, unit) in out.as_chunks_mut::<2>().0.iter_mut().zip(s.encode_utf16()) {
                *dst = unit.to_le_bytes();
            }
        })
    }

    fn publish(self, format: u32) -> bool {
        if format == 0 || unsafe { SetClipboardData(format, Some(HANDLE(self.0 .0))) }.is_err() {
            return false;
        }
        std::mem::forget(self);
        true
    }
}

pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShotWrite {
    Both,
    Image,
    Changed,
    Failed,
}

/// The user may have copied something else while OCR was running. Check
/// again while holding the clipboard, then publish both formats in one go.
pub fn write_screenshot(owner: isize, p: &Pixels, text: Option<&str>, expected: u32) -> ShotWrite {
    if sequence() != expected {
        return ShotWrite::Changed;
    }
    let Some(image) = Block::image(p) else { return ShotWrite::Failed };
    let text = text.filter(|t| !t.trim().is_empty()).and_then(Block::text);
    let Some(_open) = Open::new(owner) else { return ShotWrite::Failed };
    publish_shot(expected, sequence(), image, text, || unsafe { EmptyClipboard() }.is_ok(), |kind, block| block.publish(kind))
}

fn publish_shot(expected: u32, current: u32, image: Block, text: Option<Block>, clear: impl FnOnce() -> bool, mut save: impl FnMut(u32, Block) -> bool) -> ShotWrite {
    if current != expected {
        return ShotWrite::Changed;
    }
    if !clear() || !save(CF_DIB.0 as u32, image) {
        return ShotWrite::Failed;
    }
    if text.is_some_and(|t| save(CF_UNICODETEXT.0 as u32, t)) {
        ShotWrite::Both
    } else {
        ShotWrite::Image
    }
}

fn prepare(c: &Clip) -> Option<(u32, Block, Option<Block>)> {
    let (format, block) = match c {
        Clip::Text(t) => (CF_UNICODETEXT, Block::text(t)?),
        Clip::Files(files) => {
            if files.is_empty() || files.iter().any(|f| f.is_empty() || f.contains('\0')) {
                return None;
            }
            // DROPFILES: offset 20, unicode names, a double zero at the end.
            let mut b = vec![0u8; 20];
            b[0] = 20;
            b[16] = 1;
            b.extend(files.iter().flat_map(|f| f.encode_utf16().chain([0])).chain([0]).flat_map(u16::to_le_bytes));
            (CF_HDROP, Block::bytes(&b)?)
        }
        Clip::Image(p) => (CF_DIB, Block::image(p)?),
        Clip::Png(b) => {
            let b = png_payload(b)?;
            let image = crate::image::decode(b, 0).ok()?;
            let plain = Block::image(&image);
            drop(image);
            let png = Block::bytes(b);
            if let Some(plain) = plain {
                return Some((CF_DIB.0 as u32, plain, png));
            }
            return Some((unsafe { RegisterClipboardFormatW(PNG) }, png?, None));
        }
    };
    Some((format.0 as u32, block, None))
}

pub fn write(owner: isize, c: &Clip) -> bool {
    let Some((format, block, png)) = prepare(c) else { return false };
    let Some(_open) = Open::new(owner) else { return false };
    if format == 0 || unsafe { EmptyClipboard() }.is_err() {
        return false;
    }
    let primary = block.publish(format);
    png.is_some_and(|p| p.publish(unsafe { RegisterClipboardFormatW(PNG) })) || primary
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_real_png_is_prepared_as_lossless_png_and_an_opaque_dib_without_opening_the_clipboard() -> Result<()> {
        let _apartment = crate::util::mta()?;
        let path = std::env::temp_dir().join(format!("Opal-clipboard-{}.png", std::process::id()));
        let p = Pixels { w: 2, h: 1, bgra: vec![0, 0, 0, 0, 20, 45, 80, 255] };
        crate::image::store_picture(&path, &p, None)?;
        let bytes = std::fs::read(&path);
        std::fs::remove_file(&path)?;
        let bytes = bytes?;
        let (kind, image, extra) = prepare(&Clip::Png(bytes.clone())).unwrap();
        assert_eq!(kind, CF_DIB.0 as u32);
        let plain = unsafe { inspect(image.0, dib::decode) }.unwrap();
        assert_eq!(plain.bgra, [255, 255, 255, 255, 20, 45, 80, 255]);
        let original = extra.unwrap();
        assert_eq!(unsafe { inspect(original.0, png_data) }.unwrap(), bytes);
        Ok(())
    }

    #[test]
    fn png_copy_stops_at_iend_and_rejects_bad_sizes_before_decoding() {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01".to_vec();
        bytes.resize(33, 0);
        bytes.extend_from_slice(b"\0\0\0\x01IDATx\0\0\0\0\0\0\0\0IEND\0\0\0\0");
        let len = bytes.len();
        for end in 0..len {
            assert!(png_data(&bytes[..end]).is_none());
        }
        bytes.extend_from_slice(b"private padding");
        assert_eq!(png_data(&bytes).unwrap(), &bytes[..len]);
        bytes[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(png_data(&bytes).is_none());
        bytes[16..20].copy_from_slice(&1u32.to_be_bytes());
        bytes[33..37].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(png_data(&bytes).is_none());
    }
    #[test]
    fn only_a_complete_history_opt_in_allows_a_marked_clip() {
        for data in [&[][..], &[1], &[0, 0, 0, 0], &[1, 1, 0, 0], &[2, 0, 0, 0]] {
            assert!(allow_history(data).is_none());
        }
        assert_eq!(allow_history(&[1, 0, 0, 0, 0, 0]), Some(()));
    }

    #[test]
    fn borrowed_text_stops_at_nul_and_respects_the_utf8_limit() {
        let block = Block::text("🔒 Łódź Привет\0hidden").unwrap();
        assert_eq!(unsafe { text_in(block.0) }.as_deref(), Some("🔒 Łódź Привет"));
        assert_eq!(decode_text(&[65, 0, 66, 0, 1]).as_deref(), Some("AB"));
        assert_eq!(decode_text(&[0x00, 0xd8]).as_deref(), Some("�"));
        assert!(decode_text(&[32, 0, 0, 0]).is_none());
        let oversized = Block::text(&"я".repeat(LONGEST / 2)).unwrap();
        assert!(unsafe { text_in(oversized.0) }.is_none());
        assert!(unsafe { text_in(oversized.0) }.is_none());
    }

    #[test]
    fn invalid_clipboard_data_is_rejected_before_publication() {
        assert!(prepare(&Clip::Image(Pixels { w: 0, h: 1, bgra: vec![] })).is_none());
        assert!(prepare(&Clip::Image(Pixels { w: 1, h: 1, bgra: vec![0; 3] })).is_none());
        assert!(prepare(&Clip::Files(vec!["first\0second".to_string()])).is_none());
        assert!(prepare(&Clip::Png(vec![0; 10])).is_none());
    }
    #[test]
    fn a_screenshot_is_one_clipboard_item_with_two_formats() {
        let p = Pixels { w: 1, h: 1, bgra: vec![10, 120, 35, 255] };
        let mut formats = Vec::new();
        let result = publish_shot(
            7,
            7,
            Block::image(&p).unwrap(),
            Block::text("Привет Opal"),
            || true,
            |kind, data| {
                let bytes = unsafe { inspect(data.0, |b| Some(b.to_vec())) }.unwrap();
                formats.push((kind, bytes));
                true
            },
        );
        assert_eq!(result, ShotWrite::Both);
        assert_eq!(formats.len(), 2);
        assert_eq!(formats[0].0, CF_DIB.0 as u32);
        assert_eq!(dib::decode(&formats[0].1), Some(p));
        assert_eq!(formats[1].0, CF_UNICODETEXT.0 as u32);
        assert_eq!(decode_text(&formats[1].1).as_deref(), Some("Привет Opal"));
    }

    #[test]
    fn slow_recognition_never_erases_a_newer_copy_and_missing_text_keeps_the_image() {
        assert_eq!(publish_shot(5, 6, Block::bytes(&[1]).unwrap(), Block::text("text"), || panic!("cleared"), |_, _| panic!("saved")), ShotWrite::Changed);
        for text in [None, Some(" "), Some("read but not copied")] {
            let result = publish_shot(5, 5, Block::bytes(&[1]).unwrap(), text.and_then(Block::text), || true, |kind, _| kind == CF_DIB.0 as u32);
            assert_eq!(result, ShotWrite::Image);
        }
    }

    #[test]
    fn transparent_pictures_lie_on_white() {
        // Clear, half red (premultiplied), solid blue, above a row of black.
        let top = [[0, 0, 0, 0], [0, 0, 128, 128], [255, 0, 0, 255]];
        let p = Pixels { w: 3, h: 2, bgra: top.into_iter().chain([[0, 0, 0, 255]; 3]).flatten().collect() };
        let image = Block::image(&p).unwrap();
        let back = unsafe { inspect(image.0, dib::decode) }.unwrap();
        let want = [[255, 255, 255, 255], [127, 127, 255, 255], [255, 0, 0, 255]];
        assert_eq!((back.w, back.h), (3, 2));
        assert_eq!(back.bgra, want.into_iter().chain([[0, 0, 0, 255]; 3]).flatten().collect::<Vec<u8>>());
    }
}
