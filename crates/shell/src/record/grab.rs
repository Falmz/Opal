//! Per-recording GDI resources. The selector, desktop DC and cursor all use
//! physical pixels in the same signed, per-monitor-aware coordinate space.
use std::time::Instant;
use windows::{
    core::{Error, Result},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON},
            WindowsAndMessaging::*,
        },
    },
};

pub(super) struct Grab {
    screen: HDC,
    area: RECT,
    surface: Dib,
    cursor: Option<Pointer>,
    clicks: bool,
    held: u8,
    pulse: Option<Pulse>,
}

impl Grab {
    pub(super) fn new(area: RECT, cursor: bool, clicks: bool) -> Result<Self> {
        let surface = Dib::new(area.right.saturating_sub(area.left), area.bottom.saturating_sub(area.top))?;
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return Err(Error::from(E_FAIL));
        }
        let mut grab = Self { screen, area, surface, cursor: cursor.then(Pointer::default), clicks, held: 0, pulse: None };
        grab.reset_clicks();
        Ok(grab)
    }

    pub(super) fn reset_clicks(&mut self) {
        self.pulse = None;
        if self.clicks {
            self.held = buttons();
        }
    }

    /// Top-down BGRA. MFVideoFormat_RGB32 ignores the high byte, so leave
    /// it untouched instead of walking the whole frame just to set alpha.
    pub(super) fn frame(&mut self) -> Result<&[u8]> {
        self.surface.copy(self.screen, self.area.left, self.area.top, SRCCOPY | CAPTUREBLT)?;
        let pressed = if self.clicks { buttons() } else { 0 };
        let down = pressed & !self.held;
        self.held = pressed;
        let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        let available = (down != 0 || self.cursor.is_some()) && unsafe { GetCursorInfo(&mut info) }.is_ok();
        if available && down != 0 {
            self.pulse = Pulse::new(info.ptScreenPos, self.area, down);
        }
        if let Some(pulse) = &self.pulse {
            let phase = pulse.start.elapsed().as_secs_f32() / 0.36;
            if phase < 1.0 {
                pulse.paint(&mut self.surface, phase)?;
            } else {
                self.pulse = None;
            }
        }
        if available {
            if let Some(cursor) = &mut self.cursor {
                cursor.paint(self.surface.dc, self.area, info);
            }
        }
        Ok(self.surface.pixels()?)
    }
}

impl Drop for Grab {
    fn drop(&mut self) {
        unsafe { ReleaseDC(None, self.screen) };
    }
}

/// One selected, top-down DIB for the entire session, including pauses.
struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Dib {
    fn new(w: i32, h: i32) -> Result<Self> {
        if !(1..=8192).contains(&w) || !(1..=8192).contains(&h) {
            return Err(Error::from(E_INVALIDARG));
        }
        let header = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() };
        let format = BITMAPINFO { bmiHeader: header, ..Default::default() };
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(Error::from(E_FAIL));
            }
            let mut dib = Self { dc, bitmap: HBITMAP::default(), previous: HGDIOBJ::default(), bits: std::ptr::null_mut(), w, h };
            let mut bits = std::ptr::null_mut();
            dib.bitmap = CreateDIBSection(Some(dc), &format, DIB_RGB_COLORS, &mut bits, None, 0)?;
            dib.bits = bits.cast();
            dib.previous = SelectObject(dc, dib.bitmap.into());
            if dib.previous.is_invalid() || dib.bits.is_null() {
                return Err(Error::from(E_FAIL));
            }
            Ok(dib)
        }
    }

    fn copy(&mut self, source: HDC, x: i32, y: i32, flags: ROP_CODE) -> Result<()> {
        unsafe { BitBlt(self.dc, 0, 0, self.w, self.h, Some(source), x, y, flags) }
    }

    fn pixels(&mut self) -> Result<&mut [u8]> {
        // Drain this thread's GDI batch before CPU access. A 32-bit row is
        // already DWORD aligned; the borrow ends before the next GDI call.
        unsafe {
            GdiFlush().ok()?;
            Ok(std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize))
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_invalid() {
                SelectObject(self.dc, self.previous);
            }
            let _ = DeleteDC(self.dc);
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
        }
    }
}

#[derive(Default)]
struct Pointer {
    handle: HCURSOR,
    hotspot: POINT,
}

impl Pointer {
    fn paint(&mut self, dc: HDC, area: RECT, info: CURSORINFO) {
        if info.flags != CURSOR_SHOWING || info.hCursor.is_invalid() {
            return;
        }
        unsafe {
            // The system owns the cursor. GetIconInfo gives us two bitmap
            // copies to release, so only query it when the shape changes.
            if self.handle != info.hCursor {
                let mut icon = ICONINFO::default();
                if GetIconInfo(info.hCursor.into(), &mut icon).is_err() {
                    return;
                }
                for bitmap in [icon.hbmMask, icon.hbmColor] {
                    if !bitmap.is_invalid() {
                        let _ = DeleteObject(bitmap.into());
                    }
                }
                self.handle = info.hCursor;
                self.hotspot = POINT { x: icon.xHotspot as i32, y: icon.yHotspot as i32 };
            }
            let x = info.ptScreenPos.x.saturating_sub(area.left).saturating_sub(self.hotspot.x);
            let y = info.ptScreenPos.y.saturating_sub(area.top).saturating_sub(self.hotspot.y);
            // Zero dimensions with DI_NORMAL preserve the cursor's actual
            // size. Let the DC clip icons straddling the edge of the crop.
            if DrawIconEx(dc, x, y, info.hCursor.into(), 0, 0, 0, None, DI_NORMAL).is_err() {
                self.handle = HCURSOR::default();
            }
        }
    }
}

fn buttons() -> u8 {
    let mut mask = 0;
    for (i, key) in [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().enumerate() {
        if unsafe { GetAsyncKeyState(key.0.into()) } < 0 {
            mask |= 1 << i;
        }
    }
    mask
}

struct Pulse {
    start: Instant,
    center: POINT,
    scale: f32,
    bgr: [u8; 3],
}

impl Pulse {
    fn new(pt: POINT, area: RECT, buttons: u8) -> Option<Self> {
        if !(area.left..area.right).contains(&pt.x) || !(area.top..area.bottom).contains(&pt.y) {
            return None;
        }
        let (mut dx, mut dy) = (96, 96);
        unsafe {
            let _ = GetDpiForMonitor(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        }
        let center = POINT { x: pt.x - area.left, y: pt.y - area.top };
        let bgr = if buttons & 2 != 0 { [75, 163, 255] } else { [255, 206, 54] };
        Some(Self { start: Instant::now(), center, scale: (dx as f32 / 96.0).clamp(1.0, 5.0), bgr })
    }

    /// Fade a small antialiased ring at the original press position. The
    /// pointer is drawn last, even if it has moved away during the pulse.
    fn paint(&self, dib: &mut Dib, phase: f32) -> Result<()> {
        let radius = (10.0 + 16.0 * phase) * self.scale;
        let half = 1.5 * self.scale;
        let reach = (radius + half + 1.0).ceil() as i32;
        let (cx, cy) = (self.center.x, self.center.y);
        let (w, h) = (dib.w, dib.h);
        let pixels = dib.pixels()?;
        for y in (cy - reach).max(0)..=(cy + reach).min(h - 1) {
            for x in (cx - reach).max(0)..=(cx + reach).min(w - 1) {
                let distance = (((x - cx).pow(2) + (y - cy).pow(2)) as f32).sqrt();
                let alpha = (half + 0.5 - (distance - radius).abs()).clamp(0.0, 1.0) * (1.0 - phase);
                if alpha > 0.0 {
                    let at = ((y * w + x) * 4) as usize;
                    for (channel, target) in pixels[at..at + 3].iter_mut().zip(self.bgr) {
                        *channel = (*channel as f32 + (target as f32 - *channel as f32) * alpha).round() as u8;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuses_top_down_crop_and_clips_clicks() -> Result<()> {
        let source = Dib::new(80, 80)?;
        let mut crop = Dib::new(64, 64)?;
        unsafe { SetPixelV(source.dc, 4, 5, COLORREF(0x112233)).ok()? };
        crop.copy(source.dc, 4, 5, SRCCOPY)?;
        let first = crop.pixels()?.to_vec();
        assert_eq!(&first[..3], &[0x11, 0x22, 0x33]);
        let area = RECT { left: -90, top: -80, right: -26, bottom: -16 };
        assert!(Pulse::new(POINT { x: -26, y: -80 }, area, 1).is_none());
        let mut pulse = Pulse::new(POINT { x: -90, y: -80 }, area, 1).unwrap();
        pulse.scale = 1.0;
        pulse.paint(&mut crop, 0.0)?;
        assert_eq!(&crop.pixels()?[40..43], &pulse.bgr);
        assert_eq!(&crop.pixels()?[..4], &first[..4]);
        crop.copy(source.dc, 4, 5, SRCCOPY)?;
        assert_eq!(crop.pixels()?, first.as_slice());
        Ok(())
    }

    #[test]
    fn draws_only_visible_cursor_at_its_hotspot() -> Result<()> {
        let mut dib = Dib::new(64, 64)?;
        dib.pixels()?.fill(0);
        let area = RECT { left: -120, top: -75, right: -56, bottom: -11 };
        // A private monochrome white square. Never install a system cursor.
        let and = [0u8; 128];
        let xor = [255u8; 128];
        let handle = unsafe { CreateCursor(None, 3, 5, 32, 32, and.as_ptr().cast(), xor.as_ptr().cast())? };
        let mut info = CURSORINFO { hCursor: handle, flags: CURSOR_SUPPRESSED, ptScreenPos: POINT { x: -107, y: -60 }, ..Default::default() };
        let mut pointer = Pointer::default();
        pointer.paint(dib.dc, area, info);
        let hidden = dib.pixels()?.iter().all(|&v| v == 0);
        info.flags = CURSOR_SHOWING;
        pointer.paint(dib.dc, area, info);
        unsafe { DestroyCursor(handle)? };
        assert!(hidden);
        let first = dib.pixels()?.as_chunks::<4>().0.iter().position(|pixel| pixel[..3] == [255; 3]);
        assert_eq!(first, Some(10 * 64 + 10));
        Ok(())
    }
}
