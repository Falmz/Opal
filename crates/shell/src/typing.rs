//! Opal Typing. Only opted-in editors are processed. Decisions run off the hook and UI threads.
mod editor;
use crate::typing_fx::Effects;
use editor::{Editor, Snapshot};
use smooth_core::color::Palette;
use smooth_core::config::{Typing, TypingAccept, TypingEffect};
use smooth_core::typing::{Engine, Language};
use smooth_platform::{
    keys::{self, Gesture},
    Post,
};
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{
    atomic::{AtomicU64, Ordering::SeqCst},
    mpsc::{self, Receiver, Sender},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

#[derive(Copy, Clone, PartialEq, Eq)]
struct Target {
    owner: isize,
    focus: isize,
}

struct Route {
    tx: Sender<Event>,
    effects: Arc<Effects>,
    accept: Option<(Target, Gesture)>,
    back: Option<Target>,
}

static ROUTE: Mutex<Option<Route>> = Mutex::new(None);
static SEQ: AtomicU64 = AtomicU64::new(0);

fn fresh(seq: u64) -> bool {
    keys::TYPING.load(SeqCst) && SEQ.load(SeqCst) == seq
}

struct Options {
    cfg: Typing,
    games: Vec<String>,
    pal: Palette,
    reduced: bool,
    learned: Post<String>,
}

enum Event {
    Setup(Box<Options>),
    Palette(Box<Palette>, bool),
    Action(Action),
}

#[derive(Clone, Copy)]
struct Action {
    seq: u64,
    target: Option<Target>,
    gesture: Gesture,
    consumed: bool,
}

fn signal(gesture: Gesture) -> bool {
    let seq = SEQ.fetch_add(1, SeqCst) + 1;
    let Ok(mut lock) = ROUTE.try_lock() else { return false };
    let Some(route) = lock.as_mut() else { return false };
    let target = Target::current();
    let consumed = route.accept.take().is_some_and(|(t, g)| gesture == g && target == Some(t) && route.effects.visible()) || gesture == Gesture::Back && target.is_some() && route.back == target;
    route.back = None;
    let action = Action { seq, target, gesture, consumed };
    route.tx.send(Event::Action(action)).is_ok() && consumed
}

pub fn configure(cfg: &Typing, games: &[String], pal: Palette, reduced: bool, learned: Post<String>) {
    keys::gestures(signal);
    let opts = Options { cfg: cfg.clone(), games: games.to_vec(), pal, reduced, learned };
    if let Ok(mut route) = ROUTE.lock() {
        SEQ.fetch_add(1, SeqCst);
        if let Some(r) = route.as_mut() {
            r.accept = None;
            r.back = None;
            let _ = r.tx.send(Event::Setup(Box::new(opts)));
        } else {
            let (tx, rx) = mpsc::channel();
            let effects = Arc::new(Effects::new());
            let fx = effects.clone();
            smooth_platform::util::thread("Opal Typing", move || Worker::new(opts, fx).run(rx));
            *route = Some(Route { tx, effects, accept: None, back: None });
        }
        keys::TYPING.store(true, SeqCst);
    }
}

pub fn palette(pal: Palette, reduced: bool) {
    if keys::TYPING.load(SeqCst) {
        if let Ok(lock) = ROUTE.lock() {
            if let Some(r) = lock.as_ref() {
                let _ = r.tx.send(Event::Palette(Box::new(pal), reduced));
            }
        }
    }
}

pub fn stop() {
    keys::TYPING.store(false, SeqCst);
    SEQ.fetch_add(1, SeqCst);
    if let Ok(mut route) = ROUTE.lock() {
        if let Some(r) = route.take() {
            r.effects.hide();
        }
    }
}

struct Change {
    from: String,
    to: String,
    layout: Option<isize>,
}

impl Change {
    fn label(&self) -> String {
        if self.from.is_empty() {
            self.to.clone()
        } else {
            format!("→ {}", self.to.trim_end())
        }
    }
}

struct Step {
    snapshot: Snapshot,
    change: Change,
    created: Instant,
    redo: bool,
}

struct Worker {
    options: Options,
    editor: Editor,
    engine: Engine,
    fx: Arc<Effects>,
    pending: Option<Step>,
    last: Option<Step>,
    rejected: HashSet<u64>,
}

fn delimiter(text: &str, g: Gesture, enter: bool) -> Option<(&str, &str)> {
    let mark = match g {
        Gesture::Enter if enter && text.ends_with("\r\n") => "\r\n",
        Gesture::Enter if enter && text.ends_with(['\r', '\n']) => &text[text.len() - 1..],
        Gesture::Space if text.ends_with([' ', '\u{a0}', '\u{202f}']) => &text[text.char_indices().next_back()?.0..],
        Gesture::Changed if text.ends_with(['.', ',', '!', '?', ':', ';']) => &text[text.len() - 1..],
        _ => return None,
    };
    let body = text.strip_suffix(mark)?;
    (!body.is_empty() && !body.ends_with(char::is_whitespace)).then_some((body, mark))
}

impl Worker {
    fn new(options: Options, fx: Arc<Effects>) -> Self {
        Self { options, fx, editor: Editor::new(), engine: Engine::default(), pending: None, last: None, rejected: HashSet::new() }
    }

    fn expire(&mut self) {
        let target = Target::current();
        let stale = |s: &Step| Some(s.snapshot.target) != target || s.created.elapsed() > Duration::from_secs(10) || s.snapshot.moved();
        if self.pending.as_ref().is_some_and(stale) || self.last.as_ref().is_some_and(stale) {
            self.clear();
        }
    }

    fn clear(&mut self) {
        self.fx.hide();
        self.pending = None;
        self.last = None;
        if let Ok(mut lock) = ROUTE.lock() {
            if let Some(r) = lock.as_mut().filter(|r| Arc::ptr_eq(&r.effects, &self.fx)) {
                r.accept = None;
                r.back = None;
            }
        }
    }

    fn run(mut self, rx: Receiver<Event>) {
        use mpsc::RecvTimeoutError::*;
        let mut next: Option<(Instant, Action)> = None;
        loop {
            let event = if let Some((deadline, _)) = next {
                rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            } else if self.pending.is_some() || self.last.is_some() {
                rx.recv_timeout(Duration::from_millis(100))
            } else {
                rx.recv().map_err(|_| Disconnected)
            };
            match event {
                Err(Disconnected) => return,
                Err(Timeout) => {
                    if let Some((_, a)) = next.take() {
                        self.handle(a);
                        // Let the correction flash finish, then offer a continuation after a space.
                        // A new physical key cancels this callback just like any other suggestion.
                        if fresh(a.seq) && a.gesture == Gesture::Space && self.options.cfg.suggestions && self.options.cfg.phrases && self.pending.is_none() {
                            let cfg = &self.options.cfg;
                            let wait = cfg.delay_ms.max(if self.last.is_some() && !cfg.eco && !self.options.reduced && cfg.effect != TypingEffect::Off {
                                450
                            } else if cfg.eco {
                                120
                            } else {
                                5
                            });
                            next = Some((Instant::now() + Duration::from_millis(wait.saturating_sub(10) as u64), Action { gesture: Gesture::Changed, ..a }));
                        }
                    } else {
                        self.expire();
                    }
                }
                Ok(Event::Setup(opts)) => {
                    self.clear();
                    self.rejected.clear();
                    next = None;
                    self.options = *opts;
                }
                Ok(Event::Palette(pal, reduced)) => {
                    self.options.pal = *pal;
                    self.options.reduced = reduced;
                }
                Ok(Event::Action(a)) => {
                    next = None;
                    self.fx.hide();
                    if !fresh(a.seq) {
                        continue;
                    }
                    if a.target.is_none() || a.gesture == Gesture::Reset {
                        self.clear();
                        continue;
                    }
                    let cfg = &self.options.cfg;
                    if a.consumed || matches!(a.gesture, Gesture::Undo | Gesture::Switch) {
                        self.handle(a);
                        continue;
                    }
                    self.pending = None;
                    self.last = None;
                    let ms = match a.gesture {
                        Gesture::Space | Gesture::Enter => 10,
                        Gesture::Changed | Gesture::Back => cfg.delay_ms.max(if cfg.eco { 120 } else { 5 }),
                        _ => continue,
                    };
                    next = Some((Instant::now() + Duration::from_millis(ms as u64), a));
                }
            }
        }
    }

    fn handle(&mut self, a: Action) {
        let Some(target) = a.target else { return };
        if !fresh(a.seq) {
            return;
        }
        let cfg = &self.options.cfg;
        if a.gesture == Gesture::Undo || a.consumed {
            let undo = a.gesture == Gesture::Undo || a.gesture == Gesture::Back;
            let step = if undo { self.last.take() } else { self.pending.take() };
            self.clear();
            if undo && a.gesture == Gesture::Undo && !self.options.cfg.undo {
                return;
            }
            if let Some(step) = step.filter(|s| s.snapshot.target == target && s.created.elapsed() < Duration::from_secs(10)) {
                self.apply(a.seq, step.snapshot, step.change, undo && !step.redo);
            }
            return;
        }
        if (a.gesture == Gesture::Enter && !cfg.on_enter) || (a.gesture == Gesture::Switch && !cfg.ctrl_switch) {
            return;
        }
        let Some(mut snapshot) = self.editor.read(target, cfg, &self.options.games) else { return };
        if a.gesture == Gesture::Space {
            // Accessibility updates can lag the physical key. Only accept the very same
            // field with the original prefix and exactly one new space at the caret.
            for delay in [12, 22, 32] {
                if snapshot.text.ends_with(char::is_whitespace) || !fresh(a.seq) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(delay));
                if !fresh(a.seq) {
                    return;
                }
                let Some(next) = self.editor.read(target, cfg, &self.options.games) else { return };
                if !next.same_field(&snapshot, &self.editor) {
                    return;
                }
                if next.text != snapshot.text {
                    if delimiter(&next.text, Gesture::Space, false).is_none_or(|(prefix, _)| prefix != snapshot.text) {
                        return;
                    }
                    snapshot = next;
                    break;
                }
            }
        }
        if !fresh(a.seq) {
            return;
        }
        if a.gesture == Gesture::Switch {
            let other = match editor::lang(target.layout()) {
                Some(Language::Ru) => Language::En,
                Some(Language::En) => Language::Ru,
                _ => return,
            };
            if let Some(layout) = target.language(other) {
                target.switch(layout);
            }
            return;
        }
        if let Some((body, mark)) = delimiter(&snapshot.text, a.gesture, cfg.on_enter && snapshot.supports_break()) {
            if let Some(fix) = self.engine.correct(body, cfg) {
                let change = Change { from: fix.original + mark, to: fix.replacement + mark, layout: fix.layout.and_then(|language| target.language(language)) };
                if cfg.confirm {
                    self.offer(a.seq, snapshot, change);
                } else {
                    self.apply(a.seq, snapshot, change, false);
                }
                return;
            }
        }
        if cfg.suggestions && !snapshot.text.is_empty() && !matches!(a.gesture, Gesture::Enter | Gesture::Space) {
            let rest = self.engine.predict(&snapshot.text, cfg).rest;
            if !rest.trim().is_empty() {
                self.offer(a.seq, snapshot, Change { from: String::new(), to: rest, layout: None });
            }
        }
    }

    fn offer(&mut self, seq: u64, snapshot: Snapshot, change: Change) {
        let Some(caret) = snapshot.caret else { return };
        // Prediction can finish after focus moves to another field on the same page.
        if !fresh(seq) || !snapshot.focused(&self.editor) || !fresh(seq) || Target::current() != Some(snapshot.target) {
            return;
        }
        let opt = &self.options;
        let key = match opt.cfg.accept {
            TypingAccept::Tab => Gesture::Tab,
            TypingAccept::Right => Gesture::Right,
            TypingAccept::RightAlt => Gesture::RightAlt,
        };
        let target = snapshot.target;
        let below = !change.from.is_empty() || snapshot.text.ends_with(char::is_whitespace);
        self.fx.show(target.owner, caret, below, change.label(), opt.cfg.accept, opt.pal, opt.cfg.eco || opt.reduced, opt.cfg.opacity);
        self.pending = Some(Step { snapshot, change, created: Instant::now(), redo: false });
        if let Ok(mut lock) = ROUTE.lock() {
            if let Some(r) = lock.as_mut().filter(|r| fresh(seq) && Arc::ptr_eq(&r.effects, &self.fx)) {
                r.accept = Some((target, key));
            }
        }
    }

    fn apply(&mut self, seq: u64, snapshot: Snapshot, change: Change, redo: bool) {
        let opt = &self.options;
        let cfg = &opt.cfg;
        let target = snapshot.target;
        let prev = target.layout();
        let prefix = match snapshot.text.strip_suffix(&change.from) {
            Some(p) => p,
            None => return,
        };
        if self.editor.replace(&snapshot, cfg, &opt.games, seq, &change.from, &change.to).is_none() {
            return;
        }
        if let Some(layout) = change.layout.filter(|_| fresh(seq)) {
            target.switch(layout);
        }
        if let Some([x, y, _, b]) = snapshot.caret {
            let span = |s: &str| (s.trim_end().chars().count() as i32 * (b - y) / 2).max(0);
            let left = x - span(&change.from);
            let rect = [left, y, left + span(&change.to).max(8), b];
            let effect = if cfg.eco || opt.reduced { TypingEffect::Off } else { cfg.effect };
            self.fx.flash(target.owner, rect, effect, opt.pal, cfg.opacity);
        }
        if !cfg.undo && !cfg.backspace_undo {
            return;
        }
        // Wait for the text provider to acknowledge the change; never assume a replacement succeeded.
        let expected = format!("{prefix}{}", change.to);
        let mut verified = None;
        // Browser accessibility trees may first report an intermediate prefix of the
        // typed replacement. Undo is armed only once the entire change is visible.
        for delay in [14, 18, 30, 40, 55, 60, 70, 90] {
            std::thread::sleep(Duration::from_millis(delay));
            if !fresh(seq) {
                return;
            }
            let Some(after) = self.editor.read(target, cfg, &opt.games) else { continue };
            if !fresh(seq) || !snapshot.same_field(&after, &self.editor) {
                return;
            }
            if after.text.ends_with(&change.to) && expected.ends_with(&after.text) {
                verified = Some(after);
                break;
            }
            if after.text != snapshot.text && !expected.starts_with(&after.text) {
                return;
            }
        }
        let Some(after) = verified else { return };
        if redo && cfg.learn && !change.from.is_empty() {
            let word = change.to.trim();
            if word.chars().count() >= 3 && word.chars().all(char::is_alphabetic) {
                let mut h = DefaultHasher::new();
                word.to_lowercase().hash(&mut h);
                if self.rejected.len() >= 128 {
                    self.rejected.clear();
                }
                if !self.rejected.insert(h.finish()) {
                    (opt.learned)(word.to_string());
                }
            }
        }
        let change = Change { from: change.to, to: change.from, layout: change.layout.map(|_| prev) };
        self.last = Some(Step { snapshot: after, change, created: Instant::now(), redo });
        if cfg.backspace_undo && !redo {
            if let Ok(mut lock) = ROUTE.lock() {
                if let Some(r) = lock.as_mut().filter(|r| fresh(seq) && Arc::ptr_eq(&r.effects, &self.fx)) {
                    r.back = Some(target);
                }
            }
        }
    }
}
