//! Fit both the client area and the native caption to the target display.
//! Keep the existing controls so that moving never resets the selection.
use super::{invalid, replace_image, Dialog};
use crate::record::work_area;
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{HiDpi::AdjustWindowRectExForDpi, WindowsAndMessaging::*},
    },
};

pub(super) const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0);

fn bounds(work: RECT, dpi: u32, anchor: Option<POINT>) -> Result<(RECT, f64)> {
    let mut frame = RECT::default();
    unsafe { AdjustWindowRectExForDpi(&mut frame, STYLE, false, WS_EX_APPWINDOW, dpi)? };
    let (border_w, border_h) = (frame.right - frame.left, frame.bottom - frame.top);
    let (w, h) = (work.right - work.left, work.bottom - work.top);
    let scale = (dpi as f64 / 96.).min((w - border_w - 16) as f64 / 688.).min((h - border_h - 16) as f64 / 382.);
    if scale <= 0. {
        return Err(invalid());
    }
    let dx = (688. * scale).round() as i32 + border_w;
    let dy = (382. * scale).round() as i32 + border_h;
    let pt = anchor.unwrap_or(POINT { x: work.left + (w - dx) / 2, y: work.top + (h - dy) / 2 });
    let left = pt.x.clamp(work.left, work.right - dx);
    let top = pt.y.clamp(work.top, work.bottom - dy);
    Ok((RECT { left, top, right: left + dx, bottom: top + dy }, scale))
}

impl Dialog {
    pub(super) fn fit(&mut self, center: bool) -> Result<bool> {
        unsafe {
            if IsIconic(self.h).as_bool() {
                return Ok(false);
            }
            let mut current = RECT::default();
            GetWindowRect(self.h, &mut current)?;
            let mut at = POINT { x: current.left, y: current.top };
            // Center on the window's monitor if the desktop has no pointer.
            let pointer = (center && GetCursorPos(&mut at).is_ok()).then_some(at);
            let (work, dpi) = work_area(self.h, pointer)?;
            let (r, scale) = bounds(work, dpi, (!center).then_some(at))?;
            if r != current {
                SetWindowPos(self.h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE)?;
            }
            self.scale_controls(scale)
        }
    }

    fn scale_controls(&mut self, scale: f64) -> Result<bool> {
        let px = |v: i32| (v as f64 * scale).round() as i32;
        let size = [px(316), px(178)];
        if size == self.size {
            return Ok(false);
        }
        unsafe {
            for &(h, [x, y, w, height]) in &self.controls {
                SetWindowPos(h, None, px(x), px(y), px(w), px(height), SWP_NOZORDER | SWP_NOACTIVATE)?;
            }
            let font = CreateFontW(-px(15), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
            if font.is_invalid() {
                return Err(Error::from_hresult(E_FAIL));
            }
            for &(h, _) in &self.controls {
                SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            }
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
            }
            self.font = font;
            self.size = size;
            for h in self.frames {
                replace_image(h, HBITMAP::default());
            }
            let _ = InvalidateRect(Some(self.h), None, true);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_and_actions_fit_a_small_or_offset_work_area() -> Result<()> {
        for work in [RECT { left: -1080, top: -700, right: 0, bottom: 1150 }, RECT { left: 40, top: 0, right: 840, bottom: 540 }] {
            for dpi in [96, 120, 144, 192, 240] {
                let (r, scale) = bounds(work, dpi, Some(POINT { x: -3400, y: 2100 }))?;
                assert_eq!((r.left, r.bottom), (work.left, work.bottom));
                assert!(r.right <= work.right && r.top >= work.top);
                assert!(scale > 0. && scale <= dpi as f64 / 96.);
                assert_eq!(bounds(work, dpi, Some(POINT { x: r.left, y: r.top }))?.0, r);
            }
        }
        Ok(())
    }

    #[test]
    fn rescaling_the_hidden_editor_keeps_both_typed_times() -> Result<()> {
        let mut dlg = Dialog::new(2000, smooth_core::video::FrameRate::new(120, 1))?;
        unsafe {
            SetWindowTextW(dlg.edits[0], w!("0,25"))?;
            SetWindowTextW(dlg.edits[1], w!("1.75"))?;
        }
        for scale in [2., 1., 1.25] {
            dlg.scale_controls(scale)?;
            assert!(!dlg.scale_controls(scale)?);
            assert_eq!(dlg.selection(), Some([250, 1750]));
        }
        assert_eq!(dlg.size, [395, 223]);
        assert!(!unsafe { IsWindowVisible(dlg.h) }.as_bool());
        Ok(())
    }
}
