//! The photo editor gets its own STA and compositor. Never run a modal file
//! picker or encode a large image on the taskbar's event loop.
mod files;
mod freehand;
mod gesture;
mod model;
mod reading;
mod replacement;
mod restore;
mod selection;
mod typeface;
mod view;
mod window;

use crate::jobs::{Link, Msg};
use model::{Document, Point, Tool};
use smooth_compose::{Bitmap, Gfx};
use smooth_core::{
    color::{rgb, Palette},
    i18n::tr,
    Rect,
};
use smooth_platform::image::{self, Pixels};
use std::{
    path::Path,
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
use windows::core::Result;
use windows::Win32::Foundation::E_INVALIDARG;

pub enum Source {
    File(String),
    Memory(Arc<Pixels>),
}
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
struct Session;
impl Drop for Session {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::SeqCst);
    }
}
pub fn busy() -> bool {
    ACTIVE.load(Ordering::SeqCst) > 0
}

pub fn open(source: Source, link: &Link, pal: Palette) {
    ACTIVE.fetch_add(1, Ordering::SeqCst);
    let session = Session;
    let sender = link.clone();
    let result = std::thread::Builder::new().name("Opal image editor".into()).spawn(move || {
        let _session = session;
        if window::run(Some(source), pal).is_err() {
            sender.send(Msg::CaptureStatus(tr("Image editor"), tr("Could not open the image")));
        }
    });
    if result.is_err() {
        link.send(Msg::CaptureStatus(tr("Image editor"), tr("Could not open an image editor")));
    }
}
pub fn standalone(path: Option<String>) -> Result<()> {
    use smooth_core::config::{Config, Theme};
    use smooth_platform::util;
    let sys = util::system_look();
    let look = Config::for_shell(&util::data_dir()).look;
    let dark = match look.theme {
        Theme::Dark => true,
        Theme::Light => false,
        Theme::Auto => sys.dark,
    };
    let pal = look.palette(dark, default_palette(dark).accent, None, sys.accent);
    window::run(path.map(Source::File), pal).inspect_err(|_| window::failed())
}

fn default_palette(dark: bool) -> Palette {
    Palette::wallpaper(dark, rgb(if dark { 0xa0a0a0 } else { 0x656565 }), 0.7)
}

const COLOURS: [u32; 9] = [0xff535c, 0xff993d, 0xffd23e, 0x3cd799, 0x31bfea, 0x4777ff, 0xac7aff, 0xffffff, 0x17191e];
const TOOLS: [Tool; 11] = [Tool::Pen, Tool::Marker, Tool::Arrow, Tool::Rect, Tool::Ellipse, Tool::Text, Tool::Mosaic, Tool::Crop, Tool::SelectText, Tool::Eraser, Tool::Move];
const ERASERS: [u32; 4] = [8, 16, 32, 64];
const SIZES: [u32; 4] = [2, 4, 8, 14];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Open,
    Save,
    Copy,
    SelectAll,
    CopyText,
    Style(replacement::Style),
    EditText,
    ApplyText,
    CancelText,
    Undo,
    Redo,
    Rotate,
    Tool(Tool),
    Ink(usize),
    Width(usize),
    Smooth(usize),
    ZoomIn,
    ZoomOut,
    Fit,
    Close,
}
type XY = (f32, f32);
#[derive(Default)]
struct Drag {
    points: Vec<Point>,
    pan: Option<XY>,
    middle: bool,
    object: Option<usize>,
    outside: Option<XY>,
}
struct Editor {
    doc: Document,
    reading: reading::Reading,
    edit: Option<replacement::Edit>,
    path: Option<String>,
    saved_copy: Option<files::SavedCopy>,
    bitmap: Option<Rc<Bitmap>>,
    transparent: bool,
    pal: Palette,
    tool: Tool,
    ink: usize,
    width: usize,
    eraser: usize,
    smoothing: usize,
    zoom: f32,
    pan: XY,
    drag: Option<Drag>,
    hover: Option<Action>,
    close_pressed: bool,
    keyboard: Option<Action>,
    notice: Option<&'static str>,
}
impl Editor {
    fn new(p: Pixels, path: Option<String>, pal: Palette) -> Self {
        Self {
            transparent: p.bgra.as_chunks::<4>().0.iter().any(|v| v[3] != 255),
            doc: Document::new(p),
            reading: reading::Reading::default(),
            edit: None,
            path,
            saved_copy: None,
            bitmap: None,
            pal,
            tool: Tool::Pen,
            ink: 0,
            width: 1,
            eraser: 2,
            smoothing: 1,
            zoom: 1.,
            pan: (0., 0.),
            drag: None,
            hover: None,
            close_pressed: false,
            keyboard: None,
            notice: None,
        }
    }
    fn from_source(src: Source, pal: Palette) -> Result<Self> {
        Ok(match src {
            Source::File(path) => Self::new(files::load(&path)?, Some(path), pal),
            Source::Memory(pixels) => Self::new(Arc::unwrap_or_clone(pixels), None, pal),
        })
    }
    fn name(&self) -> &str {
        self.saved_copy.as_ref().map(|copy| copy.path()).or_else(|| self.path.as_deref().map(Path::new)).and_then(|path| path.file_name()?.to_str()).unwrap_or_else(|| tr("Screenshot"))
    }
    fn enabled(&self, a: Action) -> bool {
        if self.edit.is_some() && !matches!(a, Action::Style(_) | Action::Save | Action::Close | Action::ApplyText | Action::CancelText | Action::ZoomIn | Action::ZoomOut | Action::Fit) {
            return false;
        }
        match a {
            Action::ApplyText => self.edit.as_ref().is_some_and(|e| e.error.is_none() && e.patch.is_some()),
            Action::CancelText => self.edit.is_some(),
            Action::SelectAll => self.tool == Tool::SelectText && (self.reading.busy() || !self.reading.words.is_empty()),
            Action::EditText | Action::CopyText => self.tool == Tool::SelectText && self.reading.selection.active(),
            Action::Undo => self.doc.can_undo(),
            Action::Redo => self.doc.can_redo(),
            Action::ZoomIn => self.zoom < 16.,
            Action::ZoomOut => self.zoom > 0.25,
            _ => true,
        }
    }
    fn thickness(&self) -> u32 {
        match self.tool {
            Tool::Eraser => ERASERS[self.eraser],
            Tool::Text => [18, 28, 44, 68][self.width],
            Tool::Marker => SIZES[self.width] * 4,
            _ => SIZES[self.width],
        }
    }
    fn reset_view(&mut self) {
        self.drag = None;
        self.zoom = 1.;
        self.pan = (0., 0.);
    }
    fn changed(&mut self) {
        self.reading.invalidate();
        self.bitmap = None;
        self.notice = None;
    }
    fn history(&mut self, a: Action) {
        let p = self.doc.pixels();
        let before = (p.w, p.h);
        match a {
            Action::Undo => self.doc.undo(),
            Action::Redo => self.doc.redo(),
            Action::Rotate => self.doc.rotate(),
            _ => return,
        }
        let p = self.doc.pixels();
        if before != (p.w, p.h) || a == Action::Rotate {
            self.reset_view();
        }
        self.changed();
    }
    fn apply(&mut self, points: &[Point], text: &str) -> bool {
        if !self.doc.apply(self.tool, points, COLOURS[self.ink], self.thickness(), text) {
            return false;
        }
        self.changed();
        if self.tool == Tool::Crop {
            self.reset_view();
        }
        true
    }
    fn frame(&self, canvas: Rect) -> Rect {
        let p = self.doc.pixels();
        let k = self.zoom * ((canvas.w - 36.).max(1.) / p.w as f32).min((canvas.h - 36.).max(1.) / p.h as f32).min(2.);
        let w = p.w as f32 * k;
        let h = p.h as f32 * k;
        let dx = ((w - canvas.w) * 0.5 + 18.).max(0.);
        let dy = ((h - canvas.h) * 0.5 + 18.).max(0.);
        canvas.center(w, h).offset(self.pan.0.clamp(-dx, dx), self.pan.1.clamp(-dy, dy))
    }
    fn image_point(&self, r: Rect, (x, y): XY) -> Point {
        let p = self.doc.pixels();
        (((x - r.x) / r.w * p.w as f32).floor().clamp(0., p.w as f32 - 1.) as i32, ((y - r.y) / r.h * p.h as f32).floor().clamp(0., p.h as f32 - 1.) as i32)
    }
    fn zoom_at(&mut self, canvas: Rect, at: XY, by: f32) {
        let old = self.frame(canvas);
        let z = (self.zoom * by).clamp(0.25, 16.);
        let k = z / self.zoom;
        self.zoom = z;
        self.pan = (at.0 + (old.cx() - at.0) * k - canvas.cx(), at.1 + (old.cy() - at.1) * k - canvas.cy());
        self.bound_pan(canvas);
    }
    fn bound_pan(&mut self, canvas: Rect) {
        let r = self.frame(canvas);
        self.pan = (r.cx() - canvas.cx(), r.cy() - canvas.cy());
    }
    /// Returns whether this movement needs another preview.
    fn move_drag(&mut self, canvas: Rect, pos: XY) -> bool {
        let frame = self.frame(canvas);
        if self.tool == Tool::SelectText && self.drag.as_ref().is_some_and(|d| d.pan.is_none()) {
            let at = self.reading_point(frame, pos);
            self.reading.selection.extend(&self.reading.words, at);
            return true;
        }
        if matches!(self.tool, Tool::Pen | Tool::Marker | Tool::Eraser) && self.drag.as_ref().is_some_and(|d| d.pan.is_none()) {
            return self.extend_stroke(frame, canvas, pos);
        }
        let pt = self.image_point(frame, pos);
        let Some(d) = &mut self.drag else { return false };
        if let Some(last) = d.pan {
            d.pan = Some(pos);
            self.pan.0 += pos.0 - last.0;
            self.pan.1 += pos.1 - last.1;
            self.bound_pan(canvas);
        } else {
            if d.points.last() == Some(&pt) {
                return false;
            }
            if d.points.len() > 1 {
                d.points.pop();
            }
            d.points.push(pt);
        }
        true
    }
}
pub enum Preview<'a> {
    Markup,
    Select,
    Replace { at: XY, text: &'a str, export: bool },
}

/// Render the actual editor to a PNG for release documentation.
pub fn preview(gfx: &Gfx, out: &str, path: Option<&str>, dark: bool, scale: f32, liquid: bool, mode: Preview<'_>) -> Result<()> {
    if !(0.5..=3.).contains(&scale) {
        return Err(E_INVALIDARG.into());
    }
    let mut palette = default_palette(dark);
    if liquid {
        palette.liquid_glass();
    }
    let mut e = Editor::from_source(Source::File(path.ok_or(E_INVALIDARG)?.into()), palette)?;
    let (w, h) = ((1080. * scale) as u32, (720. * scale) as u32);
    let p = e.doc.pixels();
    let (x, y) = (p.w as i32, p.h as i32);
    if !matches!(mode, Preview::Markup) {
        e.tool = Tool::SelectText;
        e.reading.preview(p.clone());
        if let Preview::Replace { at, text, export } = mode {
            e.reading.selection.start(&e.reading.words, at);
            if !e.start_edit() {
                return Err(E_INVALIDARG.into());
            }
            let edit = e.edit.as_mut().unwrap();
            edit.update(e.doc.pixels(), text.to_owned());
            if let Some(problem) = edit.error {
                eprintln!("{problem}");
                return Err(E_INVALIDARG.into());
            }
            if export {
                println!("{}", edit.style());
                if !e.commit_edit() {
                    return Err(E_INVALIDARG.into());
                }
                return files::write_copy(Path::new(out), e.doc.pixels(), false);
            }
        }
    } else {
        e.tool = Tool::Arrow;
        e.apply(&[(x * 6 / 10, y / 4), (x * 4 / 10, y * 33 / 100)], "");
    }
    let bgra = gfx.offscreen(w, h, scale, |p| e.paint(p, scale))?;
    image::save_png(Path::new(out), &Pixels { w, h, bgra })
}
