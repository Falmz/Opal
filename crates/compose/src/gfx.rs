//! Devices shared by the whole process, and surfaces to paint on.
use crate::painter::{Painter, Shared};
use smooth_shapes::{rect, Rect};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::core::*;
use windows::Foundation::Size;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Win32::Foundation::{HMODULE, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::WinRT::Composition::*;
use windows::UI::Composition::*;
use windows_numerics::{Matrix3x2, Vector2};

pub struct Gfx {
    pub compositor: Compositor,
    pub factory: ID2D1Factory1,
    device: RefCell<ID2D1Device>,
    d3d: RefCell<ID3D11Device>,
    surfaces: CompositionGraphicsDevice,
    pub shared: Rc<Shared>,
    /// Bumped when the graphics device is replaced; every surface must be painted again.
    generation: Cell<u64>,
}

/// Painting happens on the processor: a page is a few milliseconds of work, once, and every
/// movement after that belongs to the system compositor. A device on the graphics card paints no
/// faster and costs some 80 MB of driver memory, a dozen threads, and on laptops an awake card.
fn d3d_device() -> Result<ID3D11Device> {
    unsafe {
        let mut dev = None;
        let mut last = Error::empty();
        for kind in [D3D_DRIVER_TYPE_WARP, D3D_DRIVER_TYPE_HARDWARE] {
            match D3D11CreateDevice(None, kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut dev), None, None) {
                Ok(()) => break,
                Err(e) => last = e,
            }
        }
        dev.ok_or(last)
    }
}

impl Gfx {
    /// The calling thread needs a dispatcher queue.
    pub fn new() -> Result<Rc<Gfx>> {
        unsafe {
            let compositor = Compositor::new()?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d3d = d3d_device()?;
            let device = factory.CreateDevice(&d3d.cast::<IDXGIDevice>()?)?;
            let surfaces = compositor.cast::<ICompositorInterop>()?.CreateGraphicsDevice(&device)?;
            Ok(Rc::new(Gfx { compositor, shared: Rc::new(Shared::new(&factory)?), factory, device: RefCell::new(device), d3d: RefCell::new(d3d), surfaces, generation: Cell::new(1) }))
        }
    }
    /// Only what is needed to measure text.
    pub fn fonts() -> Result<Shared> {
        unsafe { Shared::new(&D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?) }
    }
    pub fn generation(&self) -> u64 {
        self.generation.get()
    }
    /// Call when the display changes or painting fails. Returns true when everything must be repainted.
    pub fn recover(&self) -> bool {
        unsafe {
            if self.d3d.borrow().GetDeviceRemovedReason().is_ok() {
                return false;
            }
            let made = (|| -> Result<()> {
                let d3d = d3d_device()?;
                let device = self.factory.CreateDevice(&d3d.cast::<IDXGIDevice>()?)?;
                self.surfaces.cast::<ICompositionGraphicsDeviceInterop>()?.SetRenderingDevice(&device)?;
                *self.d3d.borrow_mut() = d3d;
                *self.device.borrow_mut() = device;
                Ok(())
            })();
            if made.is_ok() {
                self.generation.set(self.generation.get() + 1);
            }
            made.is_ok()
        }
    }
    /// Give back memory kept for speed; called when nothing is open.
    pub fn trim(&self) {
        unsafe {
            self.device.borrow().ClearResources(0);
            if let Ok(d) = self.d3d.borrow().cast::<IDXGIDevice3>() {
                d.Trim();
            }
        }
    }
    pub fn layer(self: &Rc<Self>) -> Result<Layer> {
        Ok(Layer {
            visual: self.compositor.CreateSpriteVisual()?,
            brush: self.compositor.CreateSurfaceBrush()?,
            gfx: self.clone(),
            surface: RefCell::new(None),
            size: Cell::new((0, 0)),
            painted: Cell::new(0),
        })
    }
    /// Paint into memory instead of on screen. Pixels are premultiplied BGRA.
    pub fn offscreen(&self, w: u32, h: u32, scale: f32, draw: impl FnOnce(&mut Painter)) -> Result<Vec<u8>> {
        unsafe {
            let dc = self.device.borrow().CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };
            let mut props = D2D1_BITMAP_PROPERTIES1 { pixelFormat: format, dpiX: 96.0, dpiY: 96.0, bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET, ..Default::default() };
            let size = D2D_SIZE_U { width: w, height: h };
            let target = dc.CreateBitmap(size, None, 0, &props)?;
            props.bitmapOptions = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
            let read = dc.CreateBitmap(size, None, 0, &props)?;
            dc.SetTarget(&target);
            dc.BeginDraw();
            dc.Clear(None);
            let base = Matrix3x2 { M11: scale, M12: 0.0, M21: 0.0, M22: scale, M31: 0.0, M32: 0.0 };
            draw(&mut Painter::new(&dc, self, base, scale, (w as f32 / scale, h as f32 / scale)));
            dc.EndDraw(None, None)?;
            read.CopyFromBitmap(None, &target, None)?;
            let m = read.Map(D2D1_MAP_OPTIONS_READ)?;
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h as usize {
                out.extend_from_slice(std::slice::from_raw_parts(m.bits.add(y * m.pitch as usize), w as usize * 4));
            }
            read.Unmap()?;
            Ok(out)
        }
    }
}

/// A piece of painted content: one visual, one surface.
pub struct Layer {
    pub visual: SpriteVisual,
    brush: CompositionSurfaceBrush,
    gfx: Rc<Gfx>,
    surface: RefCell<Option<CompositionDrawingSurface>>,
    size: Cell<(i32, i32)>,
    painted: Cell<u64>,
}

impl Layer {
    /// Paint `w`×`h` DIPs at `scale`. The surface is reused while the size stays the same.
    pub fn paint(&self, w: f32, h: f32, scale: f32, draw: impl FnOnce(&mut Painter)) -> Result<()> {
        self.paint_region(w, h, scale, None, draw)
    }
    /// Rebuild only the damaged DIPs, keeping the painter in full-layer coordinates.
    /// On allocation, resize or device recovery the callback paints the entire layer.
    pub fn paint_region(&self, w: f32, h: f32, scale: f32, damage: Option<Rect>, draw: impl FnOnce(&mut Painter)) -> Result<()> {
        let px = ((w * scale).ceil().max(1.0) as i32, (h * scale).ceil().max(1.0) as i32);
        let update = damage.filter(|_| self.size.get() == px && !self.stale()).map(|r| RECT {
            left: (r.x * scale).floor().max(0.) as i32,
            top: (r.y * scale).floor().max(0.) as i32,
            right: ((r.right() * scale).ceil() as i32).min(px.0),
            bottom: ((r.bottom() * scale).ceil() as i32).min(px.1),
        });
        if update.is_some_and(|r| r.left >= r.right || r.top >= r.bottom) {
            return Ok(());
        }
        unsafe {
            let mut slot = self.surface.borrow_mut();
            if slot.is_none() {
                let s = self.gfx.surfaces.CreateDrawingSurface(Size { Width: px.0 as f32, Height: px.1 as f32 }, DirectXPixelFormat::B8G8R8A8UIntNormalized, DirectXAlphaMode::Premultiplied)?;
                self.brush.SetSurface(&s)?;
                self.brush.SetStretch(CompositionStretch::None)?;
                self.brush.SetHorizontalAlignmentRatio(0.0)?;
                self.brush.SetVerticalAlignmentRatio(0.0)?;
                self.visual.SetBrush(&self.brush)?;
                *slot = Some(s);
                self.size.set(px);
            }
            let interop: ICompositionDrawingSurfaceInterop = slot.as_ref().unwrap().cast()?;
            if self.size.get() != px {
                interop.Resize(windows::Win32::Foundation::SIZE { cx: px.0, cy: px.1 })?;
                self.size.set(px);
            }
            if update.is_none() {
                self.visual.SetSize(Vector2 { X: px.0 as f32, Y: px.1 as f32 })?;
            }
            let mut at = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(update.as_ref().map(std::ptr::from_ref), &mut at)?;
            // BeginDraw returns the atlas location of the update's top-left pixel.
            if let Some(r) = update {
                at.x -= r.left;
                at.y -= r.top;
            }
            dc.SetDpi(96.0, 96.0);
            let base = Matrix3x2 { M11: scale, M12: 0.0, M21: 0.0, M22: scale, M31: at.x as f32, M32: at.y as f32 };
            dc.SetTransform(&base);
            let mut painter = Painter::new(&dc, &self.gfx, base, scale, (w, h));
            if let Some(r) = update {
                painter.clip(rect(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32).scale(1. / scale));
            }
            dc.Clear(None);
            draw(&mut painter);
            if update.is_some() {
                painter.unclip();
            }
            interop.EndDraw()?;
            self.painted.set(self.gfx.generation());
            Ok(())
        }
    }
    /// Pixels that scale with the visual, for things that get magnified.
    pub fn stretch(&self) -> Result<()> {
        self.brush.SetStretch(CompositionStretch::Fill)
    }
    /// The device was replaced since this was painted.
    pub fn stale(&self) -> bool {
        self.painted.get() != self.gfx.generation()
    }
    pub fn brush(&self) -> &CompositionSurfaceBrush {
        &self.brush
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_shapes::color::Color;
    use windows::Win32::System::WinRT::*;

    // Read the actual composition surface, including the pixels retained from earlier updates.
    fn pixels(layer: &Layer) -> Result<Vec<u8>> {
        let (w, h) = layer.size.get();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w as u32,
            Height: h as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        unsafe {
            let dev = layer.gfx.d3d.borrow();
            let mut tex = None;
            dev.CreateTexture2D(&desc, None, Some(&mut tex))?;
            let tex = tex.unwrap();
            let surface: ICompositionDrawingSurfaceInterop2 = layer.surface.borrow().as_ref().unwrap().cast()?;
            surface.CopySurface(&tex, 0, 0, None)?;
            let dc = dev.GetImmediateContext()?;
            let mut data = D3D11_MAPPED_SUBRESOURCE::default();
            dc.Map(&tex, 0, D3D11_MAP_READ, 0, Some(&mut data))?;
            let mut out = Vec::new();
            for y in 0..h as usize {
                out.extend_from_slice(std::slice::from_raw_parts(data.pData.cast::<u8>().add(y * data.RowPitch as usize), w as usize * 4));
            }
            dc.Unmap(&tex, 0);
            Ok(out)
        }
    }

    #[test]
    fn incremental_marker_matches_full_render_at_crossings_and_fractional_dpi() -> Result<()> {
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                unsafe { RoUninitialize() }
            }
        }
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
        let _apt = Apartment;
        let _queue =
            unsafe { CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA })? };
        let gfx = Gfx::new()?;
        let layer = gfx.layer()?;
        let path = [(9., 40.), (96., 40.), (96., 8.), (54., 8.), (54., 68.), (30., 68.), (0., 46.)];
        for scale in [1., 1.25, 1.5, 2.] {
            for i in 1..path.len() {
                let ((x, y), (a, b)): ((f32, f32), (f32, f32)) = (path[i - 1], path[i]);
                let damage = rect(x.min(a), y.min(b), (x - a).abs(), (y - b).abs()).inset(-7., -7.);
                layer.paint_region(112., 80., scale, Some(damage), |p| p.polyline(&path[..=i], 10., Color::WHITE.alpha(96. / 255.)))?;
            }
            let partial = pixels(&layer)?;
            layer.paint(112., 80., scale, |p| p.polyline(&path, 10., Color::WHITE.alpha(96. / 255.)))?;
            let full = pixels(&layer)?;
            let at = |x: f32, y: f32| 4 * ((y * scale) as usize * (112. * scale) as usize + (x * scale) as usize) + 3;
            assert_eq!(partial[at(54., 40.)], 96);
            assert_eq!(partial[at(9., 40.)], 96);
            assert_eq!(partial[at(30., 68.)], 96);
            let changed = partial.iter().zip(&full).filter(|(a, b)| a.abs_diff(**b) > 1).count();
            assert_eq!(changed, 0, "DPI scale {scale}");
        }
        Ok(())
    }
}
