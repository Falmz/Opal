//! Observe button transitions only while click highlights are enabled.
//! Raw input stays on the live toolbar's message loop. No system hooks.
use super::grab::Highlights;
use windows::Win32::{
    Foundation::*,
    System::SystemInformation::GetTickCount,
    UI::{
        Input::{KeyboardAndMouse::*, *},
        WindowsAndMessaging::*,
    },
};

const MOUSE: (u16, u16) = (1, 2); // Generic Desktop / Mouse
const DEVICE_SIZE: u32 = size_of::<RAWINPUTDEVICE>() as u32;
const DOWN: [u32; 3] = [RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_DOWN];

struct Registration(HWND);

impl Registration {
    fn device(flags: RAWINPUTDEVICE_FLAGS, target: HWND) -> RAWINPUTDEVICE {
        RAWINPUTDEVICE { usUsagePage: MOUSE.0, usUsage: MOUSE.1, dwFlags: flags, hwndTarget: target }
    }

    // Only one mouse target is allowed per process. Don't displace another
    // component's registration. An unreadable list also means use polling.
    fn matches_target(target: Option<HWND>) -> bool {
        let mut devices = [RAWINPUTDEVICE::default(); 16];
        let mut count = devices.len() as u32;
        let n = unsafe { GetRegisteredRawInputDevices(Some(devices.as_mut_ptr()), &mut count, DEVICE_SIZE) };
        let Some(list) = devices.get(..n as usize) else { return false };
        list.iter().find(|d| (d.usUsagePage, d.usUsage) == MOUSE).map(|d| d.hwndTarget) == target
    }

    fn start(hwnd: HWND) -> Option<Self> {
        if !Self::matches_target(None) {
            return None;
        }
        unsafe { RegisterRawInputDevices(&[Self::device(RIDEV_INPUTSINK, hwnd)], DEVICE_SIZE) }.ok()?;
        Some(Self(hwnd))
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        if Self::matches_target(Some(self.0)) {
            let _ = unsafe { RegisterRawInputDevices(&[Self::device(RIDEV_REMOVE, HWND::default())], DEVICE_SIZE) };
        }
    }
}

pub(super) struct Mouse {
    toolbar: HWND,
    area: RECT,
    raw: Option<Registration>,
    held: u32,
    pub(super) highlights: Highlights,
}

impl Mouse {
    pub(super) fn new(toolbar: HWND, area: RECT) -> Self {
        let raw = Registration::start(toolbar);
        let held = if raw.is_none() { buttons() } else { 0 };
        Self { toolbar, area, raw, held, highlights: Highlights::default() }
    }

    pub(super) fn input(&mut self, message: &MSG) {
        if self.raw.is_none() {
            return;
        }
        let mut packet = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let read = unsafe { GetRawInputData(HRAWINPUT(message.lParam.0 as _), RID_INPUT, Some((&raw mut packet).cast()), &mut size, size_of::<RAWINPUTHEADER>() as u32) };
        if read == size_of::<RAWINPUT>() as u32 {
            self.packet(message, &packet);
        }
    }

    fn packet(&mut self, message: &MSG, packet: &RAWINPUT) {
        if packet.header.dwType == RIM_TYPEMOUSE.0 {
            let flags = unsafe { packet.data.mouse.Anonymous.Anonymous.usButtonFlags };
            self.press(message.pt, message.time, u32::from(flags));
        }
    }

    fn press(&mut self, pt: POINT, time: u32, flags: u32) {
        if flags & (RI_MOUSE_LEFT_BUTTON_DOWN | RI_MOUSE_RIGHT_BUTTON_DOWN | RI_MOUSE_MIDDLE_BUTTON_DOWN) == 0 {
            return;
        }
        let mut toolbar = RECT::default();
        if unsafe { GetWindowRect(self.toolbar, &mut toolbar) }.is_ok() && (toolbar.left..toolbar.right).contains(&pt.x) && (toolbar.top..toolbar.bottom).contains(&pt.y) {
            return;
        }
        for button in DOWN {
            if flags & button != 0 {
                self.highlights.press(pt, self.area, time, button == RI_MOUSE_RIGHT_BUTTON_DOWN);
            }
        }
    }

    pub(super) fn poll_fallback(&mut self) {
        if self.raw.is_some() {
            return;
        }
        let pressed = buttons();
        let down = pressed & !self.held;
        self.held = pressed;
        let mut pt = POINT::default();
        if down != 0 && unsafe { GetCursorPos(&mut pt) }.is_ok() {
            self.press(pt, unsafe { GetTickCount() }, down);
        }
    }
}

fn buttons() -> u32 {
    let mut mask = 0;
    for (key, flag) in [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].into_iter().zip(DOWN) {
        if unsafe { GetAsyncKeyState(key.0.into()) } < 0 {
            mask |= flag;
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_packets_preserve_every_press_and_ignore_releases_motion_and_wheel() {
        let area = RECT { left: -256, top: -64, right: 0, bottom: 64 };
        let mut mouse = Mouse { toolbar: HWND::default(), area, raw: None, held: 0, highlights: Highlights::default() };
        let pt = POINT { x: -90, y: 10 };
        let mut msg = MSG { pt, ..Default::default() };
        let mut packet = RAWINPUT::default();
        packet.header.dwType = RIM_TYPEMOUSE.0;
        for (time, flags) in [(10, RI_MOUSE_LEFT_BUTTON_DOWN), (15, RI_MOUSE_LEFT_BUTTON_UP), (20, 0), (30, RI_MOUSE_WHEEL), (35, RI_MOUSE_LEFT_BUTTON_DOWN), (40, RI_MOUSE_LEFT_BUTTON_UP)] {
            msg.time = time;
            packet.data.mouse = RAWMOUSE { Anonymous: RAWMOUSE_0 { ulButtons: flags }, ..Default::default() };
            mouse.packet(&msg, &packet);
        }
        assert_eq!(mouse.highlights.count(), 2);
        mouse.press(pt, 45, RI_MOUSE_RIGHT_BUTTON_DOWN | RI_MOUSE_MIDDLE_BUTTON_DOWN);
        packet.header.dwType = RIM_TYPEKEYBOARD.0;
        packet.data.mouse = RAWMOUSE { Anonymous: RAWMOUSE_0 { ulButtons: RI_MOUSE_LEFT_BUTTON_DOWN }, ..Default::default() };
        mouse.packet(&msg, &packet);
        assert_eq!(mouse.highlights.count(), 4);
    }

    #[test]
    fn registration_is_scoped_and_does_not_replace_another_target() {
        // No input pump or synthetic system clicks. Only check registration.
        let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE::default(), windows::core::w!("STATIC"), None, WS_POPUP, 0, 0, 32, 32, None, None, None, None) }.unwrap();
        struct Hidden(HWND);
        impl Drop for Hidden {
            fn drop(&mut self) {
                let _ = unsafe { DestroyWindow(self.0) };
            }
        }
        let _window = Hidden(hwnd);
        let area = RECT { left: -128, top: -128, right: 128, bottom: 128 };
        let mut mouse = Mouse::new(hwnd, area);
        assert!(mouse.raw.is_some());
        assert!(Registration::matches_target(Some(hwnd)));
        assert!(Registration::start(hwnd).is_none());
        mouse.press(POINT { x: 5, y: 5 }, 10, RI_MOUSE_LEFT_BUTTON_DOWN);
        assert_eq!(mouse.highlights.count(), 0);
        mouse.press(POINT { x: -5, y: 5 }, 20, RI_MOUSE_LEFT_BUTTON_DOWN);
        assert_eq!(mouse.highlights.count(), 1);
        drop(mouse);
        assert!(Registration::matches_target(None));
        let resumed = Mouse::new(hwnd, area);
        assert!(resumed.raw.is_some());
        assert_eq!(resumed.highlights.count(), 0);
    }
}
