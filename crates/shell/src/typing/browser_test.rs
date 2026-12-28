//! Opt-in integration test. The browser must belong to our isolated fixture. Do not send Enter.
use super::*;
use crate::typing::*;
use std::time::{Duration, Instant};

fn focused(pid: u32, editor: &Editor) -> Option<(Target, String)> {
    let target = Target::current()?;
    if wins::pid(hwnd(target.owner)) != pid || wins::pid(hwnd(target.focus)) != pid {
        return None;
    }
    unsafe {
        let el = editor.automation.as_ref()?.GetFocusedElement().ok()?;
        if el.CurrentProcessId().ok()? as u32 != pid {
            return None;
        }
        let name = el.CurrentName().ok()?.to_string();
        name.starts_with("Opal QA ").then_some((target, name))
    }
}

#[test]
#[ignore = "requires a dedicated Chromium test window (tests/typing-browser.ps1)"]
fn browser_fields() {
    let pid: u32 = std::env::var("OPAL_QA_BROWSER_PID").expect("test PID").parse().unwrap();
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
    }
    let cfg = Typing { enabled: true, ..Typing::default() };
    let editor = Editor::new();
    let palette = smooth_core::config::Config::default().look.palette(true, smooth_core::color::rgb(0x8877bb), None, None);
    configure(&cfg, &[], palette, false, Arc::new(|_| {}));
    let mut passed = Vec::new();
    let mut previous = String::new();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(14) {
        std::thread::sleep(Duration::from_millis(32));
        let Some((target, name)) = focused(pid, &editor) else {
            continue;
        };
        if name == previous {
            continue;
        }
        previous = name.clone();
        let kind = &name[8..];
        if kind == "end" {
            break;
        }
        let before = editor.read(target, &cfg, &[]);
        if matches!(kind, "password" | "readonly" | "selected") {
            assert!(before.is_none(), "unexpected access to {kind}");
            passed.push(kind.to_owned());
            continue;
        }
        let Some(before) = before else {
            eprintln!("{kind}: editor unavailable");
            continue;
        };
        let expected_input = match kind {
            "input" | "textarea" => "првиет ",
            "chat" | "rich" => "првиет\u{a0}",
            "hint" => "hel",
            _ => panic!("unexpected fixture field"),
        };
        assert!(before.text == expected_input, "field boundaries are wrong for {kind}");
        let gesture = if kind == "hint" { Gesture::Changed } else { Gesture::Space };
        if focused(pid, &editor) != Some((target, name.clone())) {
            continue;
        }
        let started_edit = Instant::now();
        signal(gesture);
        let mut accepted = kind != "hint";
        let expected = if kind == "hint" { "hello" } else { "Привет" };
        let mut applied = false;
        while started_edit.elapsed() < Duration::from_millis(1700) {
            std::thread::sleep(Duration::from_millis(45));
            if let Some((_, active)) = focused(pid, &editor) {
                if active != name {
                    break;
                }
            } else {
                continue;
            }
            if !accepted {
                let ready = ROUTE.lock().unwrap().as_ref().is_some_and(|r| r.effects.visible());
                if !ready {
                    continue;
                }
                accepted = signal(Gesture::Tab);
                continue;
            }
            if editor.read(target, &cfg, &[]).is_some_and(|s| s.text.trim_end() == expected) {
                applied = true;
                break;
            }
        }
        if !applied {
            eprintln!("{kind}: replacement not confirmed");
            continue;
        }
        eprintln!("{kind}: confirmed replacement in {:?}", started_edit.elapsed());
        std::thread::sleep(Duration::from_millis(225));
        if focused(pid, &editor) != Some((target, name.clone())) {
            continue;
        }
        signal(Gesture::Undo);
        let mut reverted = false;
        for _ in 0..16 {
            std::thread::sleep(Duration::from_millis(38));
            if focused(pid, &editor) != Some((target, name.clone())) {
                break;
            }
            if editor.read(target, &cfg, &[]).is_some_and(|s| s.text == before.text) {
                reverted = true;
                break;
            }
        }
        if !reverted {
            eprintln!("{kind}: undo not confirmed");
            continue;
        }
        eprintln!("{kind}: verified undo");
        passed.push(kind.to_string());
    }
    stop();
    assert_eq!(passed, ["input", "textarea", "chat", "rich", "hint", "password", "readonly", "selected"]);
}
