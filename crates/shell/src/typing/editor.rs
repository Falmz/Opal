//! Access only the focused, writable text field. No clipboard access and no raw key reconstruction.
use super::{fresh, Target};
use smooth_core::config::Typing;
use smooth_core::typing::Language;
use smooth_platform::{
    keys,
    util::{hwnd, id, process_path},
    wins,
};
use windows::core::Interface;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::{Com::*, Ole::*, Variant::*};
use windows::Win32::UI::{Accessibility::*, Controls::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*};

const LIMIT: usize = 96;
type Rect = [i32; 4];

fn info() -> Option<GUITHREADINFO> {
    #[cfg(test)]
    if FIXTURE.get() != 0 {
        let h = hwnd(FIXTURE.get());
        return Some(GUITHREADINFO { hwndFocus: h, hwndActive: h, hwndCaret: h, rcCaret: RECT { left: 0, top: 0, right: 1, bottom: 20 }, ..Default::default() });
    }
    let mut g = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    unsafe { GetGUIThreadInfo(0, &mut g) }.ok()?;
    (!g.hwndFocus.is_invalid() && !g.hwndActive.is_invalid() && g.hwndActive == unsafe { GetForegroundWindow() }).then_some(g)
}

impl Target {
    pub fn current() -> Option<Self> {
        let g = info()?;
        Some(Self { owner: id(g.hwndActive), focus: id(g.hwndFocus) })
    }

    fn permitted(&self, cfg: &Typing, games: &[String]) -> bool {
        #[cfg(test)]
        if FIXTURE.get() != 0 && self.focus == FIXTURE.get() {
            return true;
        }
        let pid = wins::pid(hwnd(self.focus));
        if pid == 0 || pid == std::process::id() || wins::pid(hwnd(self.owner)) != pid {
            return false;
        }
        let Some(path) = process_path(pid) else { return false };
        let path = path.to_lowercase();
        let name = path.rsplit('\\').next().unwrap_or("");
        !blocked(name, cfg, games) && !path.contains("\\steamapps\\common\\") && !wins::game_running() && !wins::listed_game(&path)
    }

    fn thread(&self) -> u32 {
        unsafe { GetWindowThreadProcessId(hwnd(self.focus), None) }
    }

    pub fn layout(&self) -> isize {
        unsafe { GetKeyboardLayout(self.thread()).0 as isize }
    }

    pub fn switch(&self, layout: isize) {
        if layout != 0 && Self::current() == Some(*self) && self.layout() != layout {
            unsafe {
                let _ = PostMessageW(Some(hwnd(self.focus)), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(layout));
            }
        }
    }

    pub fn language(&self, language: Language) -> Option<isize> {
        let mut layouts = [HKL::default(); 64];
        let count = unsafe { GetKeyboardLayoutList(Some(&mut layouts)) };
        layouts.iter().take(count.max(0) as usize).map(|k| k.0 as isize).find(|&k| lang(k) == Some(language))
    }
}

pub fn lang(layout: isize) -> Option<Language> {
    match layout & 0x3ff {
        9 => Some(Language::En),
        25 => Some(Language::Ru),
        _ => None,
    }
}

fn blocked(name: &str, cfg: &Typing, games: &[String]) -> bool {
    matches!(
        name,
        "" | "credentialuibroker.exe"
            | "consent.exe"
            | "logonui.exe"
            | "lockapp.exe"
            | "mstsc.exe"
            | "keepass.exe"
            | "keepassxc.exe"
            | "1password.exe"
            | "bitwarden.exe"
            | "dashlane.exe"
            | "nordpass.exe"
            | "windowsterminal.exe"
            | "conhost.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "cmd.exe"
            | "putty.exe"
            | "wezterm-gui.exe"
            | "anydesk.exe"
            | "teamviewer.exe"
            | "rustdesk.exe"
    ) || cfg.excluded.iter().any(|e| name == e)
        || games.iter().any(|e| e.rsplit(['/', '\\']).next().is_some_and(|n| n.to_lowercase() == name))
}

fn native_caret(target: Target) -> Option<Rect> {
    let g = info()?;
    if id(g.hwndCaret) != target.focus {
        return None;
    }
    let r = g.rcCaret;
    let mut pt = POINT { x: r.left, y: r.top };
    if r.bottom <= r.top || !unsafe { ClientToScreen(g.hwndCaret, &mut pt) }.as_bool() {
        return None;
    }
    Some([pt.x, pt.y, pt.x + (r.right - r.left).max(1), pt.y + r.bottom - r.top])
}

fn class(h: HWND) -> String {
    let mut name = [0; 128];
    let len = unsafe { GetClassNameW(h, &mut name) };
    String::from_utf16_lossy(&name[..len.max(0) as usize]).to_lowercase()
}

fn send(h: HWND, msg: u32, w: usize, l: isize) -> Option<usize> {
    let mut result = 0;
    unsafe { (SendMessageTimeoutW(h, msg, WPARAM(w), LPARAM(l), SMTO_ABORTIFHUNG | SMTO_BLOCK, 60, Some(&mut result)).0 != 0).then_some(result) }
}

fn protected(h: HWND) -> bool {
    let style = unsafe { GetWindowLongW(h, GWL_STYLE) };
    style & (ES_PASSWORD | ES_READONLY | WS_DISABLED.0 as i32) != 0 || send(h, EM_GETPASSWORDCHAR, 0, 0) != Some(0)
}

fn position(h: HWND) -> Option<usize> {
    let sel = send(h, EM_GETSEL, 0, 0)?;
    (sel < u32::MAX as usize && sel >> 16 == sel & 0xffff).then_some(sel >> 16)
}

/// Standard Win32 EDIT has a cross-process, bounded line read and an atomic replacement command.
fn classic(h: HWND) -> Option<(usize, String)> {
    if protected(h) {
        return None;
    }
    let pos = position(h)?;
    let line = send(h, EM_LINEFROMCHAR, pos, 0)?;
    let offset = pos.checked_sub(send(h, EM_LINEINDEX, line, 0)?)?;
    let mut buf = [0u16; 512];
    if offset >= buf.len() {
        return None;
    }
    buf[0] = buf.len() as u16;
    if offset == 0 && line > 0 && pos >= 2 {
        let n = send(h, EM_GETLINE, line - 1, buf.as_mut_ptr() as isize)?;
        if n >= buf.len() || send(h, EM_LINEINDEX, line - 1, 0)?.checked_add(n + 2)? != pos {
            return None;
        }
        return Some((pos, format!("{}\r\n", String::from_utf16_lossy(&buf[n.saturating_sub(LIMIT)..n]))));
    }
    let n = send(h, EM_GETLINE, line, buf.as_mut_ptr() as isize)?;
    if n > buf.len() || offset > n || (offset < n && !allows_after(buf[offset])) || position(h)? != pos {
        return None;
    }
    Some((pos, String::from_utf16_lossy(&buf[offset.saturating_sub(LIMIT)..offset])))
}

fn allows_after(c: u16) -> bool {
    char::from_u32(c.into()).is_some_and(|c| c.is_whitespace() || ".,!?;:…»)]}".contains(c))
}

fn edit(h: HWND, pos: usize, from: &str, to: &str) -> Option<()> {
    let start = pos.checked_sub(from.encode_utf16().count())?;
    let text: Vec<u16> = to.encode_utf16().chain([0]).collect();
    if protected(h) || position(h)? != pos {
        return None;
    }
    if start < pos {
        send(h, EM_SETSEL, start, pos as isize)?;
        if send(h, EM_GETSEL, 0, 0)? != (pos << 16 | start) {
            return None;
        }
    }
    send(h, EM_REPLACESEL, 1, text.as_ptr() as isize)?;
    Some(())
}

pub struct Editor {
    automation: Option<IUIAutomation>,
}

pub struct Snapshot {
    pub target: Target,
    pub text: String,
    pub caret: Option<Rect>,
    at: At,
}

enum At {
    Edit(usize),
    Range(IUIAutomationElement, IUIAutomationTextRange),
}

impl Snapshot {
    pub fn supports_break(&self) -> bool {
        matches!(self.at, At::Edit(_))
    }

    pub fn moved(&self) -> bool {
        (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 }) || self.caret.zip(native_caret(self.target)).is_some_and(|(a, b)| a != b)
    }

    pub fn same_field(&self, other: &Self, editor: &Editor) -> bool {
        self.target == other.target
            && match (&self.at, &other.at) {
                (At::Edit(_), At::Edit(_)) => true,
                (At::Range(a, _), At::Range(b, _)) => unsafe { editor.automation.as_ref().is_some_and(|ui| ui.CompareElements(a, b).is_ok_and(|v| v.as_bool())) },
                _ => false,
            }
    }

    pub fn same(&self, other: &Self, editor: &Editor) -> bool {
        self.text == other.text
            && self.same_field(other, editor)
            && match (&self.at, &other.at) {
                (At::Edit(a), At::Edit(b)) => a == b,
                (At::Range(_, x), At::Range(_, y)) => unsafe { x.CompareEndpoints(TextPatternRangeEndpoint_End, y, TextPatternRangeEndpoint_End).ok() == Some(0) },
                _ => false,
            }
    }
}

impl Editor {
    pub fn new() -> Self {
        unsafe {
            let automation: Option<IUIAutomation> = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok();
            if let Some(ui) = automation.as_ref().and_then(|u| u.cast::<IUIAutomation2>().ok()) {
                // Chromium can take several hundred ms to initialise a text provider or
                // acknowledge the first selection. This is a worker, never the hook thread.
                let _ = ui.SetConnectionTimeout(700);
                let _ = ui.SetTransactionTimeout(650);
            }
            Self { automation }
        }
    }

    pub fn read(&self, target: Target, cfg: &Typing, games: &[String]) -> Option<Snapshot> {
        if Target::current()? != target || !target.permitted(cfg, games) {
            return None;
        }
        let h = hwnd(target.focus);
        let class = class(h);
        let (text, caret, at) = if class == "edit" {
            let (pos, text) = classic(h)?;
            (text, native_caret(target), At::Edit(pos))
        } else {
            if class.starts_with("richedit") && protected(h) {
                return None;
            }
            self.accessible(target)?
        };
        (Target::current()? == target).then_some(Snapshot { target, text, caret, at })
    }

    fn accessible(&self, target: Target) -> Option<(String, Option<Rect>, At)> {
        use TextPatternRangeEndpoint_End as End;
        use TextPatternRangeEndpoint_Start as Start;
        unsafe {
            let ui = self.automation.as_ref()?;
            let el = ui.GetFocusedElement().ok()?;
            if el.CurrentIsPassword().ok()?.as_bool()
                || !el.CurrentHasKeyboardFocus().ok()?.as_bool()
                || !el.CurrentIsEnabled().ok()?.as_bool()
                || el.CurrentProcessId().ok()? as u32 != wins::pid(hwnd(target.focus))
                || ![UIA_EditControlTypeId, UIA_DocumentControlTypeId, UIA_GroupControlTypeId].contains(&el.CurrentControlType().ok()?)
            {
                return None;
            }
            let name = format!("{} {}", el.CurrentName().ok()?, el.CurrentAutomationId().ok()?).to_lowercase();
            if [
                "password",
                "парол",
                "pin code",
                "пин-код",
                "address and search",
                "адресная строка",
                "omnibox",
                "credit card",
                "security code",
                "verification code",
                "код подтверждения",
                "terminal",
                "терминал",
            ]
            .iter()
            .any(|s| name.contains(s))
            {
                return None;
            }
            let pattern = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok()?;
            let selection = pattern.GetSelection().ok()?;
            if selection.Length().ok()? != 1 {
                return None;
            }
            let range = selection.GetElement(0).ok()?;
            if range.CompareEndpoints(Start, &range, End).ok()? != 0 {
                return None;
            }
            let mut writable = None;
            if let Ok(value) = el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
                writable = Some(!value.CurrentIsReadOnly().ok()?.as_bool());
            }
            if let Ok(mut attr) = range.GetAttributeValue(UIA_IsReadOnlyAttributeId) {
                if attr.Anonymous.Anonymous.vt == VT_BOOL {
                    writable = Some(writable != Some(false) && !attr.Anonymous.Anonymous.Anonymous.boolVal.as_bool());
                }
                let _ = VariantClear(&mut attr);
            }
            if writable != Some(true) {
                return None;
            }
            // Chromium exposes editable divs as writable groups. A TextPattern range can
            // walk out of an input and across the *whole page*, even into other fields.
            // Never call GetText on the unbounded range. Keep the actual caret for writes.
            let field = pattern.DocumentRange().ok()?;
            if range.CompareEndpoints(End, &field, End).ok()? < 0 {
                let after = range.Clone().ok()?;
                if after.MoveEndpointByUnit(End, TextUnit_Character, 1).ok()? == 1 {
                    if after.CompareEndpoints(End, &field, End).ok()? > 0 {
                        after.MoveEndpointByRange(End, &field, End).ok()?;
                    }
                    if after.GetText(2).ok()?.first().is_some_and(|&c| !allows_after(c)) {
                        return None;
                    }
                }
            }
            let prev = range.Clone().ok()?;
            prev.MoveEndpointByUnit(Start, TextUnit_Character, -(LIMIT as i32)).ok()?;
            if prev.CompareEndpoints(Start, &field, Start).ok()? < 0 {
                prev.MoveEndpointByRange(Start, &field, Start).ok()?;
            }
            if prev.CompareEndpoints(End, &field, End).ok()? > 0 {
                prev.MoveEndpointByRange(End, &field, End).ok()?;
            }
            let value = prev.GetText(2 * LIMIT as i32 + 1).ok()?;
            if value.len() > LIMIT * 2 {
                return None;
            }
            let caret = native_caret(target).or_else(|| rect(&range, false)).or_else(|| rect(&prev, true));
            Some((value.to_string(), caret, At::Range(el, range)))
        }
    }

    pub fn replace(&self, old: &Snapshot, cfg: &Typing, games: &[String], seq: u64, from: &str, to: &str) -> Option<()> {
        if !old.text.ends_with(from) || from == to || to.contains('\0') || !fresh(seq) {
            return None;
        }
        let now = self.read(old.target, cfg, games)?;
        if !old.same(&now, self) || !fresh(seq) || Target::current()? != old.target {
            return None;
        }
        match now.at {
            At::Edit(pos) => edit(hwnd(old.target.focus), pos, from, to),
            At::Range(el, range) => unsafe {
                // Never synthesize Enter, which could send a message in a chat.
                if to.contains(['\n', '\r']) || from.contains(['\n', '\r']) {
                    return None;
                }
                // Only select the exact, verified suffix. Never delete text by guessing a count of Backspaces.
                let start = TextPatternRangeEndpoint_Start;
                let n = from.chars().count() as i32;
                if n != 0 && (range.MoveEndpointByUnit(start, TextUnit_Character, -n).ok()? != -n || range.GetText(201).ok()? != from) {
                    return None;
                }
                let valid = || {
                    fresh(seq)
                        && Target::current() == Some(old.target)
                        && el.CurrentHasKeyboardFocus().is_ok_and(|v| v.as_bool())
                        && el.CurrentIsPassword().is_ok_and(|v| !v.as_bool())
                        && [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, VK_SHIFT].iter().all(|v| GetAsyncKeyState(v.0 as i32) >= 0)
                };
                if !valid() {
                    return None;
                }
                let mut inputs = Vec::new();
                for unit in to.encode_utf16().chain(to.is_empty().then_some(0)) {
                    for up in [false, true] {
                        let mut key = KEYBDINPUT { dwExtraInfo: keys::OURS, ..Default::default() };
                        if to.is_empty() {
                            key.wVk = VK_BACK;
                        } else {
                            key.wScan = unit;
                            key.dwFlags = KEYEVENTF_UNICODE;
                        }
                        if up {
                            key.dwFlags |= KEYEVENTF_KEYUP;
                        }
                        inputs.push(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: key } });
                    }
                }
                if !valid() || inputs.is_empty() {
                    return None;
                }
                if n == 0 {
                    return (SendInput(&inputs, size_of::<INPUT>() as i32) as usize == inputs.len()).then_some(());
                }
                // Restore a collapsed caret if this provider selected the word but cannot accept input.
                let pattern = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok()?;
                let collapsed = range.Clone().ok()?;
                collapsed.MoveEndpointByRange(start, &range, TextPatternRangeEndpoint_End).ok()?;
                if !valid() {
                    return None;
                }
                let requested = range.Select().is_ok();
                let selected = || {
                    let check = pattern.GetSelection().ok()?;
                    let same = check.Length().ok()? == 1 && check.GetElement(0).ok()?.Compare(&range).ok()?.as_bool() && check.GetElement(0).ok()?.GetText(201).ok()? == from;
                    Some(same)
                };
                // Chromium acknowledges Select before publishing the new selection.
                // Wait only on the worker, and only while this exact edit still owns focus.
                for delay in [0, 5, 10, 15, 20, 30, 40, 50, 70, 100] {
                    if delay > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(delay));
                    }
                    if !valid() {
                        break;
                    }
                    if requested && selected() == Some(true) && valid() {
                        let sent = SendInput(&inputs, size_of::<INPUT>() as i32) as usize;
                        if sent > 0 {
                            return (sent == inputs.len()).then_some(());
                        }
                        break;
                    }
                }
                if Target::current() == Some(old.target) && el.CurrentHasKeyboardFocus().is_ok_and(|v| v.as_bool()) && selected() == Some(true) {
                    let _ = collapsed.Select();
                }
                None
            },
        }
    }
}

fn rect(range: &IUIAutomationTextRange, end: bool) -> Option<Rect> {
    unsafe {
        let a = range.GetBoundingRectangles().ok()?;
        if a.is_null() {
            return None;
        }
        let last = (|| {
            if SafeArrayGetDim(a) != 1 || SafeArrayGetElemsize(a) != 8 {
                return None;
            }
            let n = SafeArrayGetUBound(a, 1).ok()? - SafeArrayGetLBound(a, 1).ok()? + 1;
            if n < 4 || n % 4 != 0 {
                return None;
            }
            let mut p = std::ptr::null_mut();
            SafeArrayAccessData(a, &mut p).ok()?;
            let [x, y, w, h] = *p.cast::<[f64; 4]>().add(n as usize / 4 - 1);
            let _ = SafeArrayUnaccessData(a);
            let x = if end { x + w } else { x };
            (h > 0. && h < 1000. && x.abs() < 1e6 && y.abs() < 1e6).then_some([x as i32, y as i32, x as i32 + 1, (y + h) as i32])
        })();
        let _ = SafeArrayDestroy(a);
        last
    }
}

// Exercise the real edit control without taking focus, installing hooks or sending system input.
#[cfg(test)]
thread_local! {
    static FIXTURE: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::typing::*;
    use windows::core::{w, PCWSTR};

    struct Field(HWND);
    impl Drop for Field {
        fn drop(&mut self) {
            FIXTURE.set(0);
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
    impl Field {
        fn new(style: i32) -> Self {
            let h = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), None, WS_POPUP | WINDOW_STYLE(style as u32), 0, 0, 500, 140, None, None, None, None) }.unwrap();
            assert!(!unsafe { IsWindowVisible(h) }.as_bool());
            FIXTURE.set(id(h));
            Self(h)
        }
        fn put(&self, value: &str) {
            let units: Vec<_> = value.encode_utf16().chain([0]).collect();
            unsafe {
                SetWindowTextW(self.0, PCWSTR(units.as_ptr())).unwrap();
            }
            let pos = units.len() - 1;
            send(self.0, EM_SETSEL, pos, pos as isize).unwrap();
        }
        fn text(&self) -> String {
            let mut s = [0; 512];
            let n = unsafe { GetWindowTextW(self.0, &mut s) };
            String::from_utf16_lossy(&s[..n as usize])
        }
    }

    #[test]
    fn protected_and_selected_fields_are_skipped() {
        for style in [ES_PASSWORD, ES_READONLY] {
            let f = Field::new(style);
            f.put("Example");
            assert!(classic(f.0).is_none());
        }
        let f = Field::new(0);
        f.put("Example");
        send(f.0, EM_SETSEL, 0, 3).unwrap();
        assert!(classic(f.0).is_none());
        send(f.0, EM_SETSEL, 3, 3).unwrap();
        assert!(classic(f.0).is_none());
        let mut cfg = Typing::default();
        cfg.add_exclusion("Example.exe");
        for name in ["example.exe", "keepassxc.exe", "bitwarden.exe", "game.exe", "cmd.exe"] {
            assert!(blocked(name, &cfg, &["C:\\Games\\Game.exe".to_string()]));
        }
        assert!(!blocked("notepad.exe", &cfg, &[]));
    }

    #[test]
    fn private_editor_workflow() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                keys::TYPING.store(false, SeqCst);
            }
        }
        let field = Field::new(ES_MULTILINE);
        let cfg = Typing { enabled: true, learn: true, effect: TypingEffect::Off, ..Default::default() };
        let (tx, rx) = mpsc::channel();
        let options = Options {
            cfg,
            games: vec![],
            pal: smooth_core::config::Config::default().look.palette(true, smooth_core::color::rgb(0x8877bb), None, None),
            reduced: true,
            learned: Arc::new(move |w| tx.send(w).unwrap()),
        };
        let mut worker = Worker::new(options, Arc::new(Effects::new()));
        let _reset = Reset;
        keys::TYPING.store(true, SeqCst);
        let act = |gesture| Action { seq: SEQ.fetch_add(1, SeqCst) + 1, target: Target::current(), gesture, consumed: gesture == Gesture::Tab };
        for _ in 0..2 {
            field.put("првиет ");
            worker.handle(act(Gesture::Space));
            assert_eq!(field.text(), "Привет ");
            worker.handle(act(Gesture::Undo));
            assert_eq!(field.text(), "првиет ");
            worker.handle(act(Gesture::Undo));
            assert_eq!(field.text(), "Привет ");
        }
        assert_eq!(rx.try_recv().unwrap(), "првиет");
        assert!(rx.try_recv().is_err());
        for gap in ['\u{a0}', '\u{202f}'] {
            let original = format!("првиет{gap}");
            field.put(&original);
            worker.handle(act(Gesture::Space));
            assert_eq!(field.text(), format!("Привет{gap}"));
            worker.handle(act(Gesture::Undo));
            assert_eq!(field.text(), original);
        }
        field.put("Я е знаю ");
        worker.handle(act(Gesture::Space));
        assert_eq!(field.text(), "Я не знаю ");
        field.put("првиет\r\n");
        worker.handle(act(Gesture::Enter));
        assert_eq!(field.text(), "Привет\r\n");
        field.put("Огромное спа");
        worker.handle(act(Gesture::Changed));
        assert_eq!(worker.pending.as_ref().unwrap().change.to, "сибо");
        worker.handle(act(Gesture::Tab));
        assert_eq!(field.text(), "Огромное спасибо");
        worker.handle(act(Gesture::Undo));
        assert_eq!(field.text(), "Огромное спа");
        worker.options.cfg.confirm = true;
        field.put("I will recieve ");
        worker.handle(act(Gesture::Space));
        assert_eq!(field.text(), "I will recieve ");
        field.put("another field ");
        worker.handle(act(Gesture::Tab));
        assert_eq!(field.text(), "another field ");
        field.put("I will recieve ");
        worker.handle(act(Gesture::Space));
        worker.handle(act(Gesture::Tab));
        assert_eq!(field.text(), "I will receive ");
        let stale = act(Gesture::Undo);
        let _newer = act(Gesture::Changed);
        worker.handle(stale);
        assert_eq!(field.text(), "I will receive ");
    }
}

#[cfg(test)]
#[path = "browser_test.rs"]
mod browser_test;
