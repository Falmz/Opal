//! Keep the entire control window reachable, including on a smaller
//! destination monitor. Screen coordinates are signed physical pixels.
use super::Page;
use windows::{
    core::{Error, Result},
    Win32::{Foundation::*, UI::WindowsAndMessaging::*},
};

#[derive(Clone, Copy)]
pub(super) enum Placement {
    Initial,
    Keep,
    Drag((f32, f32)), // grab point in the same logical units as the buttons
}

impl Placement {
    pub(super) fn apply(self, hwnd: HWND, page: &Page) -> Result<()> {
        unsafe {
            let mut current = RECT::default();
            GetWindowRect(hwnd, &mut current)?;
            let mut at = POINT { x: current.left, y: current.top };
            // A disconnected desktop can deny cursor access. Initial placement
            // can use the window's monitor, but never invent a drag position.
            let pointer = match self {
                Self::Initial => GetCursorPos(&mut at).ok().map(|_| at),
                Self::Keep => None,
                Self::Drag(_) => {
                    GetCursorPos(&mut at)?;
                    Some(at)
                }
            };
            let (work, dpi) = super::super::work_area(hwnd, pointer)?;
            let r = self.bounds(page, work, dpi, at)?;
            if r != current {
                SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_NOZORDER)?;
            }
            Ok(())
        }
    }

    fn bounds(self, page: &Page, work: RECT, dpi: u32, at: POINT) -> Result<RECT> {
        let (w, h) = (work.right - work.left, work.bottom - work.top);
        if w <= 0 || h <= 0 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let (width, height) = page.size();
        let margin = 12.min((w.min(h) - 1) / 2);
        let (max_w, max_h) = (w - 2 * margin, h - 2 * margin);
        let scale = (dpi.max(96) as f32 / 96.).min(max_w as f32 / width).min(max_h as f32 / height);
        let dx = ((scale * width).ceil() as i32).min(max_w);
        let dy = ((scale * height).ceil() as i32).min(max_h);
        let (x, y) = match self {
            Self::Initial if page.live() => (work.right - dx - margin, work.top + margin),
            Self::Initial => (work.left + (w - dx) / 2, work.top + (h - dy) / 2),
            Self::Keep => (at.x, at.y),
            Self::Drag((x, y)) => (at.x - (x * scale).round() as i32, at.y - (y * scale).round() as i32),
        };
        let left = x.clamp(work.left, work.right - dx);
        let top = y.clamp(work.top, work.bottom - dy);
        Ok(RECT { left, top, right: left + dx, bottom: top + dy })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live() -> Page {
        Page::Live { gpu: false, fps: 20, seconds: 0, paused: false }
    }

    #[test]
    fn drag_scales_the_anchor_and_keeps_stop_visible_on_an_offset_monitor() -> Result<()> {
        let work = RECT { left: -1280, top: -280, right: 0, bottom: 720 };
        let drag = Placement::Drag((40., 12.));
        let at = POINT { x: -900, y: 120 };
        let r = drag.bounds(&live(), work, 144, at)?;
        assert_eq!(r, RECT { left: -960, top: 102, right: -312, bottom: 204 });
        let edge = drag.bounds(&live(), work, 144, POINT { x: -1, y: 739 })?;
        assert_eq!(edge, RECT { left: -648, top: 618, right: 0, bottom: 720 });
        let corner = drag.bounds(&live(), work, 144, POINT { x: -1280, y: -280 })?;
        assert_eq!((corner.left, corner.top), (work.left, work.top));
        Ok(())
    }

    #[test]
    fn unplugging_a_monitor_refits_every_page_to_the_remaining_work_area() -> Result<()> {
        let work = RECT { left: 40, top: 80, right: 680, bottom: 480 };
        for page in [live(), Page::Setup(1920, 1080), Page::Saved(String::new())] {
            let r = Placement::Keep.bounds(&page, work, 192, POINT { x: -1400, y: 900 })?;
            assert_eq!((r.left, r.bottom), (work.left, work.bottom));
            assert!(r.top >= work.top && r.right <= work.right);
            assert_eq!(Placement::Keep.bounds(&page, work, 192, POINT { x: r.left, y: r.top })?, r);
        }
        assert!(Placement::Keep.bounds(&live(), RECT::default(), 96, POINT::default()).is_err());
        Ok(())
    }
}
