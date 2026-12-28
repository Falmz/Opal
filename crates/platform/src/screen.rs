//! One-shot screen tools. Run on a dedicated worker (`util::thread`).
//! The selector only shades the desktop. Pixel data is read after the user
//! confirms a rectangle and the window has left the compositor.
use crate::image::{self, Pixels};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::*;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const QR_NOTICE: &str = include_str!("quircs.txt");

/// The shell is per-monitor DPI aware. A monitor to the left of the primary
/// one has negative physical coordinates; keep that origin throughout.
fn bounds() -> RECT {
    unsafe {
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        RECT { left, top, right: left + GetSystemMetrics(SM_CXVIRTUALSCREEN), bottom: top + GetSystemMetrics(SM_CYVIRTUALSCREEN) }
    }
}
fn normalize(a: POINT, b: POINT, screen: RECT) -> RECT {
    RECT {
        left: a.x.min(b.x).clamp(screen.left, screen.right),
        top: a.y.min(b.y).clamp(screen.top, screen.bottom),
        right: a.x.max(b.x).clamp(screen.left, screen.right),
        bottom: a.y.max(b.y).clamp(screen.top, screen.bottom),
    }
}

const KEY: COLORREF = COLORREF(0x00ff00ff);
const CLASS: PCWSTR = w!("Opal.ScreenSelection");
const CANCEL: u32 = WM_APP + 1;
thread_local! {
    static HOLE: Cell<Option<RECT>> = const { Cell::new(None) };
}
unsafe extern "system" fn select_proc(window: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut ps);
                FillRect(dc, &ps.rcPaint, HBRUSH(GetStockObject(BLACK_BRUSH).0));
                if let Some(rect) = HOLE.get() {
                    let brush = CreateSolidBrush(KEY);
                    FillRect(dc, &rect, brush);
                    let _ = DeleteObject(brush.into());
                    let edge = RECT { left: rect.left - 2, top: rect.top - 2, right: rect.right + 2, bottom: rect.bottom + 2 };
                    FrameRect(dc, &edge, HBRUSH(GetStockObject(WHITE_BRUSH).0));
                }
                let _ = EndPaint(window, &ps);
            }
            WM_CLOSE | WM_CANCELMODE | WM_KILLFOCUS | WM_DISPLAYCHANGE | WM_CAPTURECHANGED => {
                let _ = PostMessageW(Some(window), CANCEL, WPARAM(0), LPARAM(0));
            }
            _ => return DefWindowProcW(window, msg, w, l),
        }
        LRESULT(0)
    }
}

/// The overlay has its own message loop. Never start a second picker over it.
static SELECTING: AtomicBool = AtomicBool::new(false);
struct Selector(HWND);
impl Drop for Selector {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_invalid() {
                if GetCapture() == self.0 {
                    let _ = ReleaseCapture();
                }
                let _ = DestroyWindow(self.0);
                let _ = DwmFlush();
            }
        }
        HOLE.set(None);
        SELECTING.store(false, Ordering::Release);
    }
}

/// Returns None for Escape, right click, focus loss, or an empty selection.
pub fn select_rect() -> Result<Option<RECT>> {
    if SELECTING.swap(true, Ordering::Acquire) {
        return Ok(None);
    }
    let mut guard = Selector(HWND::default());
    let screen = bounds();
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = WNDCLASSW { lpfnWndProc: Some(select_proc), hInstance: instance, hCursor: LoadCursorW(None, IDC_CROSS)?, lpszClassName: CLASS, ..Default::default() };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(Error::from_thread());
        }
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            CLASS,
            w!("Opal"),
            WS_POPUP,
            screen.left,
            screen.top,
            screen.right - screen.left,
            screen.bottom - screen.top,
            None,
            None,
            Some(instance),
            None,
        )?;
        guard.0 = window;
        SetLayeredWindowAttributes(window, KEY, 104, LWA_ALPHA | LWA_COLORKEY)?;
        let _ = ShowWindow(window, SW_SHOW);
        let _ = SetForegroundWindow(window);
        let mut start = None;
        let mut msg = MSG::default();
        loop {
            match GetMessageW(&mut msg, None, 0, 0).0 {
                -1 => return Err(Error::from_thread()),
                0 => return Ok(None),
                _ => {}
            }
            if msg.hwnd != window {
                DispatchMessageW(&msg);
                continue;
            }
            match msg.message {
                CANCEL | WM_RBUTTONDOWN => return Ok(None),
                WM_KEYDOWN if msg.wParam.0 == VK_ESCAPE.0 as usize => return Ok(None),
                WM_LBUTTONDOWN => {
                    start = Some(msg.pt);
                    let _ = SetCapture(window);
                    if GetCapture() != window {
                        return Err(Error::from(E_FAIL));
                    }
                }
                WM_MOUSEMOVE | WM_LBUTTONUP => {
                    let Some(origin) = start else { continue };
                    let rect = normalize(origin, msg.pt, screen);
                    if msg.message == WM_LBUTTONUP {
                        return Ok((rect.right > rect.left && rect.bottom > rect.top).then_some(rect));
                    }
                    HOLE.set(Some(RECT { left: rect.left - screen.left, top: rect.top - screen.top, right: rect.right - screen.left, bottom: rect.bottom - screen.top }));
                    let _ = InvalidateRect(Some(window), None, false);
                }
                _ => {
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

pub fn select() -> Result<Option<Pixels>> {
    select_rect()?.map(capture).transpose()
}
pub fn desktop() -> Result<Pixels> {
    capture(bounds())
}

/// Return opaque BGRA pixels, including layered windows, with no disk I/O.
pub fn capture(rect: RECT) -> Result<Pixels> {
    let width = rect.right.checked_sub(rect.left).ok_or(Error::from(E_INVALIDARG))?;
    let height = rect.bottom.checked_sub(rect.top).ok_or(Error::from(E_INVALIDARG))?;
    if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > 128 * 1024 * 1024 {
        return Err(Error::from(E_INVALIDARG));
    }
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err(Error::from(E_FAIL));
        }
        let dc = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let copied = if dc.is_invalid() || bitmap.is_invalid() {
            Err(Error::from(E_FAIL))
        } else {
            let old = SelectObject(dc, bitmap.into());
            if old.is_invalid() {
                Err(Error::from(E_FAIL))
            } else {
                let res = BitBlt(dc, 0, 0, width, height, Some(screen), rect.left, rect.top, SRCCOPY | CAPTUREBLT);
                SelectObject(dc, old);
                res
            }
        };
        if !dc.is_invalid() {
            let _ = DeleteDC(dc);
        }
        ReleaseDC(None, screen);
        let pixels = copied.and_then(|()| image::from_hbitmap(bitmap).ok_or(Error::from(E_FAIL)));
        if !bitmap.is_invalid() {
            let _ = DeleteObject(bitmap.into());
        }
        let mut pixels = pixels?;
        for p in pixels.bgra.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        Ok(pixels)
    }
}

fn valid(p: &Pixels) -> bool {
    p.w > 0 && p.h > 0 && u64::from(p.w) * u64::from(p.h) == (p.bgra.len() / 4) as u64 && p.bgra.len().is_multiple_of(4)
}

fn luminance(p: &Pixels) -> Vec<u8> {
    p.bgra.as_chunks::<4>().0.iter().map(|v| ((29 * u16::from(v[0]) + 150 * u16::from(v[1]) + 77 * u16::from(v[2])) >> 8) as u8).collect()
}

/// Return a string, never navigate to the payload or treat it as a command.
pub fn qr(p: &Pixels) -> Option<String> {
    if !valid(p) || p.w < 21 || p.h < 21 {
        return None;
    }
    let mut gray = luminance(p);
    let mut scanner = quircs::Quirc::default();
    for invert in [false, true] {
        // Light modules on a dark background.
        if invert {
            for x in &mut gray {
                *x = 255 - *x;
            }
        }
        for code in scanner.identify(p.w as usize, p.h as usize, &gray).flatten() {
            if let Some(value) = code.decode().ok().and_then(|data| String::from_utf8(data.payload).ok()) {
                if !value.trim().is_empty() && !value.contains('\0') {
                    return Some(value);
                }
            }
        }
    }
    None
}

/// Optical character recognition via the installed Windows language packs.
/// Prefer the interface language, then the other supported language, then
/// the system profile. Preserve line breaks when copying paragraphs.
pub fn text(p: &Pixels, russian: bool) -> Result<String> {
    if !valid(p) {
        return Err(Error::from(E_INVALIDARG));
    }
    let languages = if russian { ["ru-RU", "en-US"] } else { ["en-US", "ru-RU"] };
    let engine = languages
        .iter()
        .find_map(|s| {
            let language = Language::CreateLanguage(&HSTRING::from(*s)).ok()?;
            OcrEngine::TryCreateFromLanguage(&language).ok()
        })
        .map_or_else(OcrEngine::TryCreateFromUserProfileLanguages, Ok)?;
    let limit = OcrEngine::MaxImageDimension()?;
    let large = p.w.max(p.h);
    let small;
    let p = if large > limit {
        let scale = |size: u32| (u64::from(size) * u64::from(limit) / u64::from(large)) as u32;
        small = p.shrink(scale(p.w), scale(p.h));
        &small
    } else {
        p
    };
    let writer = DataWriter::new()?;
    writer.WriteBytes(&luminance(p))?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&writer.DetachBuffer()?, BitmapPixelFormat::Gray8, p.w as i32, p.h as i32)?;
    let result = engine.RecognizeAsync(&bitmap)?.join()?;
    let mut lines = Vec::new();
    for line in result.Lines()? {
        let value = line.Text()?.to_string_lossy();
        if !value.trim().is_empty() {
            lines.push(value);
        }
    }
    Ok(lines.join("\r\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backwards_drag_keeps_negative_coordinates_and_clips_to_desktop() {
        let screen = RECT { left: -1920, top: -540, right: 1920, bottom: 1080 };
        let r = normalize(POINT { x: 72, y: 35 }, POINT { x: -1930, y: -128 }, screen);
        assert_eq!(r, RECT { left: -1920, top: -128, right: 72, bottom: 35 });
        let point = POINT { x: -12, y: 0 };
        assert!(capture(normalize(point, point, screen)).is_err());
        assert!(capture(RECT { left: i32::MIN, right: i32::MAX, top: 0, bottom: 1 }).is_err());
    }

    /// A synthetic bitmap in a memory DC. Never access the desktop or clipboard.
    fn sample(label: &str) -> Pixels {
        let (w, h) = (520, 100);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        unsafe {
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let dc = CreateCompatibleDC(None);
            let font = CreateFontW(-48, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI"));
            let old_bitmap = SelectObject(dc, bitmap.into());
            let old_font = SelectObject(dc, font.into());
            FillRect(dc, &RECT { left: 0, top: 0, right: w, bottom: h }, HBRUSH(GetStockObject(WHITE_BRUSH).0));
            let drawn = TextOutW(dc, 20, 16, &label.encode_utf16().collect::<Vec<_>>());
            let _ = GdiFlush();
            let bgra = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
            SelectObject(dc, old_font);
            SelectObject(dc, old_bitmap);
            let _ = DeleteObject(font.into());
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            assert!(drawn.as_bool());
            Pixels { w: w as u32, h: h as u32, bgra }
        }
    }
    #[test]
    fn windows_ocr_recognizes_synthetic_text_in_installed_languages() {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        }
        for (tag, label, ru) in [("ru-RU", "Привет мир", true), ("en-US", "Hello world", false)] {
            let Ok(lang) = Language::CreateLanguage(&HSTRING::from(tag)) else { continue };
            if !OcrEngine::IsLanguageSupported(&lang).unwrap_or(false) {
                continue;
            }
            let found = text(&sample(label), ru).unwrap();
            eprintln!("{tag} OCR: {found}");
            assert_eq!(found.to_lowercase(), label.to_lowercase());
        }
        unsafe {
            CoUninitialize();
        }
    }
    #[test]
    fn reads_text_from_an_offline_qr_in_both_polarities() {
        // Version 1-L "OPAL", four modules of quiet zone.
        let matrix: [u32; 21] = [
            0x1fc57f, 0x104141, 0x17545d, 0x17415d, 0x174b5d, 0x104e41, 0x1fd57f, 0x1400, 0x1df5c4, 0x1ebaa8, 0x1d66e7, 0x41fb1, 0x12d6e6, 0x184a, 0x1fd91f, 0x105c42, 0x175957, 0x1742a6, 0x175ee5,
            0x105bba, 0x1fd2e7,
        ];
        let mut p = Pixels { w: 116, h: 116, bgra: Vec::new() };
        for y in 0..116 {
            for x in 0..116 {
                let bit = (16..100).contains(&x) && (16..100).contains(&y) && matrix[y / 4 - 4] & (1 << (24 - x / 4)) != 0;
                let g = if bit { 0 } else { 255 };
                p.bgra.extend_from_slice(&[g, g, g, 255]);
            }
        }
        assert_eq!(qr(&p).as_deref(), Some("OPAL"));
        for v in p.bgra.as_chunks_mut::<4>().0 {
            for c in &mut v[..3] {
                *c = 255 - *c;
            }
        }
        assert_eq!(qr(&p).as_deref(), Some("OPAL"));
        p.bgra.fill(255);
        assert_eq!(qr(&p), None);
    }
}
