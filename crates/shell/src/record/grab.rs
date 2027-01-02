//! Per-recording GDI resources. The selector, desktop DC and cursor all use
//! physical pixels in the same signed, per-monitor-aware coordinate space.
use windows::{
    core::{Error, Result},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::SystemInformation::GetTickCount,
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::*,
        },
    },
};

pub(super) struct Grab {
    screen: HDC,
    area: RECT,
    surface: Dib,
    cursor: Option<Pointer>,
}

impl Grab {
    pub(super) fn new(area: RECT, cursor: bool) -> Result<Self> {
        let surface = Dib::new(area.right.saturating_sub(area.left), area.bottom.saturating_sub(area.top))?;
        let screen = unsafe { GetDC(None) };
        if screen.is_invalid() {
            return Err(Error::from(E_FAIL));
        }
        Ok(Self { screen, area, surface, cursor: cursor.then(Pointer::default) })
    }

    /// Top-down BGRA. MFVideoFormat_RGB32 ignores the high byte, so leave
    /// it untouched instead of walking the whole frame just to set alpha.
    pub(super) fn frame(&mut self, clicks: Option<&mut Highlights>) -> Result<&[u8]> {
        self.surface.copy(self.screen, self.area.left, self.area.top, SRCCOPY | CAPTUREBLT)?;
        if let Some(clicks) = clicks {
            clicks.paint(&mut self.surface, unsafe { GetTickCount() })?;
        }
        if let Some(cursor) = &mut self.cursor {
            let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
            if unsafe { GetCursorInfo(&mut info) }.is_ok() {
                cursor.paint(self.surface.dc, self.area, info);
            }
        }
        self.last_frame()
    }

    /// Reuse the same DIB after a slow frame. Never read the desktop again
    /// in response to Pause or Stop.
    pub(super) fn last_frame(&mut self) -> Result<&[u8]> {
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

const LIFETIME_MS: u32 = 360;
const MAX_PULSES: usize = 32;

#[derive(Default)]
pub(super) struct Highlights {
    pending: Vec<Pulse>,
    active: Vec<Pulse>,
}

impl Highlights {
    pub(super) fn count(&self) -> usize {
        self.pending.len() + self.active.len()
    }

    pub(super) fn press(&mut self, pt: POINT, area: RECT, time: u32, right: bool) {
        let Some(pulse) = Pulse::new(pt, area, time, right) else { return };
        if self.pending.len() == MAX_PULSES {
            self.pending.remove(0);
        }
        self.pending.push(pulse);
    }

    fn paint(&mut self, dib: &mut Dib, now: u32) -> Result<()> {
        if self.count() > 0 {
            let (w, h) = (dib.w, dib.h);
            self.render(dib.pixels()?, w, h, now);
        }
        Ok(())
    }

    pub(super) fn render(&mut self, pixels: &mut [u8], w: i32, h: i32, now: u32) {
        self.active.retain(|p| p.age(now) < LIFETIME_MS);
        for mut pulse in self.pending.drain(..) {
            // A stalled encoder must not age a new press out before its
            // first frame. Keep at least half the fade for a late arrival.
            if pulse.age(now) > LIFETIME_MS / 2 {
                pulse.start = now.wrapping_sub(LIFETIME_MS / 2);
            }
            if self.active.len() == MAX_PULSES {
                self.active.remove(0);
            }
            // Even two presses with the same timestamp need a visible gap.
            // Leave a clear pixel between the two anti-aliased strokes
            // even when the crop is too small for the usual DPI scale.
            let gap = 3.0 + 2.0 / pulse.scale.min(1.0);
            let mut radius = pulse.radius(now);
            for old in self.active.iter_mut().rev() {
                if old.center.x.abs_diff(pulse.center.x) <= 2 && old.center.y.abs_diff(pulse.center.y) <= 2 {
                    old.offset = (old.offset + (radius + gap - old.radius(now)).max(0.0)).min(24.0);
                    radius = old.radius(now);
                }
            }
            self.active.push(pulse);
        }
        for pulse in &self.active {
            pulse.paint(pixels, w, h, now);
        }
    }
}

struct Pulse {
    start: u32,
    center: POINT,
    scale: f32,
    bgr: [u8; 3],
    offset: f32,
}

impl Pulse {
    fn new(pt: POINT, area: RECT, time: u32, right: bool) -> Option<Self> {
        if !(area.left..area.right).contains(&pt.x) || !(area.top..area.bottom).contains(&pt.y) {
            return None;
        }
        let (mut dx, mut dy) = (96, 96);
        unsafe {
            let _ = GetDpiForMonitor(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        }
        let center = POINT { x: pt.x - area.left, y: pt.y - area.top };
        let bgr = if right { [75, 163, 255] } else { [255, 206, 54] };
        let short_side = (area.right - area.left).min(area.bottom - area.top);
        let scale = (dx as f32 / 96.0).clamp(1.0, 5.0).min(short_side as f32 / 52.0);
        Some(Self { start: time, center, scale, bgr, offset: 0.0 })
    }

    fn age(&self, now: u32) -> u32 {
        // MSG.time and GetTickCount share a wrapping millisecond clock.
        (now.wrapping_sub(self.start) as i32).max(0) as u32
    }

    fn phase(&self, now: u32) -> f32 {
        self.age(now) as f32 / LIFETIME_MS as f32
    }

    fn radius(&self, now: u32) -> f32 {
        10.0 + 16.0 * self.phase(now) + self.offset
    }

    /// Fade a small antialiased ring at the original press position. The
    /// pointer is drawn last, even if it has moved away during the pulse.
    fn paint(&self, pixels: &mut [u8], w: i32, h: i32, now: u32) {
        let phase = self.phase(now);
        let radius = self.radius(now) * self.scale;
        let half = 1.5 * self.scale;
        let outer = (radius + half + 0.5).powi(2);
        let inner = (radius - half - 0.5).max(0.0).powi(2);
        let reach = (radius + half + 0.5).ceil() as i32;
        let (cx, cy) = (self.center.x, self.center.y);
        for y in (cy - reach).max(0)..=(cy + reach).min(h - 1) {
            // Clip each scanline to the two edges of the ring. Round outwards
            // for antialiasing and paint the centre column at most once.
            let dy2 = (y - cy).pow(2) as f32;
            let far = (outer - dy2).max(0.0).sqrt().ceil() as i32;
            let near = (inner - dy2).max(0.0).sqrt().floor() as i32;
            let left = (cx - far).max(0)..=cx - near.max(1);
            let right = cx + near..=(cx + far).min(w - 1);
            for x in left.chain(right) {
                let distance = ((x - cx).pow(2) as f32 + dy2).sqrt();
                let alpha = (half + 0.5 - (distance - radius).abs()).clamp(0.0, 1.0) * (1.0 - phase);
                if alpha > 0.0 {
                    let at = ((y * w + x) * 4) as usize;
                    for (channel, target) in pixels[at..at + 3].iter_mut().zip(self.bgr) {
                        *channel = (*channel as f32 + (target as f32 - *channel as f32) * alpha).round() as u8;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipped_ring_edges_match_full_frame_at_fractional_dpi() {
        let (w, h) = (127, 95);
        for (x, y, scale, offset) in [(0, 0, 1.25, 0.0), (63, 47, 1.75, 5.0), (126, 94, 2.0, 0.0), (9, 70, 0.625, 4.0)] {
            let pulse = Pulse { start: 0, center: POINT { x, y }, scale, bgr: [255, 206, 54], offset };
            let mut pixels = vec![0; (w * h * 4) as usize];
            pulse.paint(&mut pixels, w, h, 95);
            let radius = pulse.radius(95) * scale;
            for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
                let dx = i as i32 % w - x;
                let dy = i as i32 / w - y;
                let distance = ((dx * dx + dy * dy) as f32).sqrt();
                let coverage = (1.5 * scale + 0.5 - (distance - radius).abs()).clamp(0.0, 1.0);
                let alpha = coverage * (1.0 - pulse.phase(95));
                assert_eq!(pixel[..3], pulse.bgr.map(|value| (value as f32 * alpha).round() as u8));
                assert_eq!(pixel[3], 0);
            }
        }
    }

    #[test]
    fn two_presses_between_frames_leave_two_visible_rings() -> Result<()> {
        let area = RECT { left: -128, top: -64, right: 0, bottom: 64 };
        let center = POINT { x: -64, y: 0 };
        let mut dib = Dib::new(128, 128)?;
        for times in [&[10, 35][..], &[10, 10, 10]] {
            let mut highlights = Highlights::default();
            for &time in times {
                highlights.press(center, area, time, false);
            }
            // At 20 FPS the first frame after all these presses is at 50 ms.
            // Count distinct painted bands on the radius, including the gap.
            for pulse in &mut highlights.pending {
                pulse.scale = 1.0;
            }
            dib.pixels()?.fill(0);
            highlights.paint(&mut dib, 50)?;
            let row = &dib.pixels()?[(64 * 128 + 64) * 4..65 * 128 * 4];
            let rings = row.as_chunks::<4>().0.windows(2).filter(|w| w[0][0] == 0 && w[1][0] != 0).count();
            assert_eq!(rings, times.len());
            highlights.paint(&mut dib, 370)?;
            assert_eq!(highlights.count(), times.iter().filter(|&&t| t > 10).count());
            highlights.paint(&mut dib, 395)?;
            assert_eq!(highlights.count(), 0);
        }
        Ok(())
    }

    #[test]
    fn small_crop_keeps_both_waves_visible_after_a_stall() -> Result<()> {
        let area = RECT { left: 0, top: 0, right: 32, bottom: 32 };
        let mut highlights = Highlights::default();
        for time in [10, 35] {
            highlights.press(POINT { x: 16, y: 16 }, area, time, false);
        }
        let mut dib = Dib::new(32, 32)?;
        dib.pixels()?.fill(0);
        highlights.paint(&mut dib, 600)?;
        let row = &dib.pixels()?[(16 * 32 + 16) * 4..17 * 32 * 4];
        let rings = row.as_chunks::<4>().0.windows(2).filter(|w| w[0][0] == 0 && w[1][0] != 0).count();
        assert_eq!(rings, 2);
        highlights.paint(&mut dib, 780)?;
        assert_eq!(highlights.count(), 0);
        Ok(())
    }

    #[test]
    fn independent_positions_and_colours_survive_outside_click_and_tick_wrap() -> Result<()> {
        let area = RECT { left: -128, top: 0, right: 0, bottom: 64 };
        let mut highlights = Highlights::default();
        highlights.press(POINT { x: -96, y: 32 }, area, u32::MAX - 9, false);
        highlights.press(POINT { x: -32, y: 32 }, area, 5, true);
        highlights.press(POINT { x: 0, y: 32 }, area, 6, true);
        let mut dib = Dib::new(128, 64)?;
        dib.pixels()?.fill(0);
        for p in &mut highlights.pending {
            p.scale = 1.0;
        }
        highlights.paint(&mut dib, 10)?;
        assert_eq!(highlights.count(), 2);
        assert_eq!(highlights.active[0].age(10), 20);
        let row = &dib.pixels()?[32 * 128 * 4..33 * 128 * 4];
        let left = &row[43 * 4..44 * 4];
        let right = &row[106 * 4..107 * 4];
        assert!(left[0] > left[2] && right[2] > right[0]);
        Ok(())
    }

    #[test]
    fn reuses_top_down_crop_and_clips_clicks() -> Result<()> {
        let source = Dib::new(80, 80)?;
        let mut crop = Dib::new(64, 64)?;
        unsafe { SetPixelV(source.dc, 4, 5, COLORREF(0x112233)).ok()? };
        crop.copy(source.dc, 4, 5, SRCCOPY)?;
        let first = crop.pixels()?.to_vec();
        assert_eq!(&first[..3], &[0x11, 0x22, 0x33]);
        let area = RECT { left: -90, top: -80, right: -26, bottom: -16 };
        assert!(Pulse::new(POINT { x: -26, y: -80 }, area, 0, false).is_none());
        let mut pulse = Pulse::new(POINT { x: -90, y: -80 }, area, 0, false).unwrap();
        pulse.scale = 1.0;
        pulse.paint(crop.pixels()?, 64, 64, 0);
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
