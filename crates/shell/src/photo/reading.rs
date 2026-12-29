//! An editor owns at most one pending recognition task. The window receives
//! a wake-up only, never a pointer to an OCR result or to editor state.
use super::{selection::Selection, Editor, Tool, XY};
use smooth_core::{i18n::tr, rect, Rect};
use smooth_platform::{
    image::Pixels,
    screen::{self, TextWord},
};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};

pub(super) const READY: u32 = WM_APP + 4;

type ReadingResult = Result<Vec<TextWord>, &'static str>;

#[derive(Default)]
pub(super) struct Reading {
    pub words: Vec<TextWord>,
    pub selection: Selection,
    pub issue: Option<&'static str>,
    pending: Option<Receiver<ReadingResult>>,
    stale: bool,
    select_on_ready: bool,
}

fn read(mut image: Pixels) -> ReadingResult {
    crate::capture::flatten_on_white(&mut image);
    let words = screen::recognize_text(&image, smooth_core::i18n::language()).map_err(|_| tr("Text recognition is unavailable. Check your Windows language packs."))?;
    if words.is_empty() {
        Err(tr("No text found"))
    } else {
        Ok(words)
    }
}

impl Reading {
    pub(super) fn invalidate(&mut self) {
        self.words.clear();
        self.clear();
        self.issue = None;
        self.stale = self.pending.is_some();
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn select_all(&mut self) {
        self.select_on_ready = self.busy();
        self.selection.select_all(&self.words);
    }
    pub(super) fn has_selection(&self) -> bool {
        self.select_on_ready || self.selection.active()
    }
    pub(super) fn clear(&mut self) {
        self.select_on_ready = false;
        self.selection.clear();
    }
    pub(super) fn selected(&self) -> String {
        self.selection.text(&self.words)
    }
    fn install(&mut self, result: ReadingResult) {
        match result {
            Ok(words) => {
                self.words = words;
                if self.select_on_ready {
                    self.selection.select_all(&self.words);
                }
            }
            Err(message) => self.issue = Some(message),
        }
        self.select_on_ready = false;
    }
    pub(super) fn preview(&mut self, pixels: Pixels) {
        self.install(read(pixels));
        // Demonstrate selection on a real line of the input image.
        let line = &self.words;
        if line.is_empty() {
            return;
        }
        let middle = line.len() / 2;
        let start = line[..=middle].iter().rposition(|w| w.separator == "\r\n").unwrap_or(0);
        let end = line.iter().enumerate().skip(middle + 1).find(|(_, w)| w.separator == "\r\n").map_or(line.len(), |(i, _)| i);
        let (a, b) = (&line[start], &line[end - 1]);
        self.selection.start(line, (a.x + 0.1, a.y + a.h / 2.));
        self.selection.extend(line, (b.x + b.w - 0.1, b.y + b.h / 2.));
    }
}

impl Editor {
    pub(super) fn request_reading(&mut self, h: HWND) {
        if self.tool != Tool::SelectText || self.reading.busy() || !self.reading.words.is_empty() {
            return;
        }
        self.reading.issue = None;
        let pixels = self.doc.pixels().clone();
        let (tx, rx) = channel();
        let host = h.0 as isize;
        let task = std::thread::Builder::new().name("Opal editor OCR".into()).spawn(move || {
            let result = if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok() {
                let result = read(pixels);
                unsafe { RoUninitialize() };
                result
            } else {
                Err(tr("Text recognition is unavailable. Check your Windows language packs."))
            };
            if tx.send(result).is_ok() {
                unsafe {
                    let _ = PostMessageW(Some(HWND(host as _)), READY, WPARAM(0), LPARAM(0));
                }
            }
        });
        if task.is_ok() {
            self.reading.pending = Some(rx);
        } else {
            self.reading.issue = Some(tr("Text recognition is unavailable. Check your Windows language packs."));
        }
    }
    pub(super) fn finish_reading(&mut self, h: HWND) {
        let Some(rx) = &self.reading.pending else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(tr("Text recognition is unavailable. Check your Windows language packs.")),
        };
        self.reading.pending = None;
        if std::mem::take(&mut self.reading.stale) {
            self.request_reading(h);
        } else {
            self.reading.install(result);
        }
    }
    pub(super) fn reading_point(&self, frame: Rect, pos: XY) -> XY {
        let pixels = self.doc.pixels();
        ((pos.0 - frame.x) / frame.w * pixels.w as f32, (pos.1 - frame.y) / frame.h * pixels.h as f32)
    }
    pub(super) fn draw_reading(&self, p: &smooth_compose::Painter, frame: Rect, canvas: Rect) {
        let k = frame.w / self.doc.pixels().w as f32;
        let blue = smooth_core::color::rgb(0x3584fa);
        let to_screen = |b: Rect| rect(frame.x + b.x * k, frame.y + b.y * k, b.w * k, b.h * k);
        let mut index = 0;
        // Share a baseline and a single selection band across adjacent words.
        // Never bridge unrelated text in a neighbouring column.
        for line in self.reading.words.chunk_by(|a, b| b.separator != "\r\n" && b.x - a.x - a.w < a.h.max(b.h) * 1.5) {
            let start = index;
            index += line.len();
            let top = line.iter().map(|w| w.y).fold(f32::INFINITY, f32::min);
            let bottom = line.iter().map(|w| w.y + w.h).fold(0., f32::max);
            let left = line[0].x;
            let last = &line[line.len() - 1];
            let bounds = to_screen(rect(left, top, last.x + last.w - left, bottom - top));
            if bounds.bottom() < canvas.y || bounds.y > canvas.bottom() || bounds.right() < canvas.x || bounds.x > canvas.right() {
                continue;
            }
            p.fill(rect(bounds.x, bounds.bottom() + 1.5, bounds.w, 1.2), 0.6, blue.alpha(0.48));
            let mut selected = line.iter().enumerate().filter_map(|(i, word)| self.reading.selection.highlight(start + i, word));
            if let Some(first) = selected.next() {
                let right = selected.next_back().unwrap_or(first).right();
                let area = to_screen(rect(first.x, top, right - first.x, bottom - top)).inset(-1., -2.);
                p.fill(area, 3., blue.alpha(0.32));
                p.stroke(area, 3., 0.9, blue.alpha(0.74));
            }
        }
    }
}
