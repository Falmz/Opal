//! Fold a strip of the wallpaper back towards each edge. Live backdrop
//! brushes support colour effects only, so they use the same falloff for light.
use super::*;

/// Width in physical pixels, including the unpainted source half.
pub fn span(scale: f32, amount: u8) -> u32 {
    let depth = 5.0 + 0.1 * f32::from(amount.min(100));
    2 * (depth * scale).round().clamp(1.0, 96.0) as u32
}

/// Fade smoothly into the unrefracted centre. The far half stays clear.
pub fn weight(t: f32, amount: u8) -> f32 {
    let x = (1.0 - 2.0 * t).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x) * f32::from(amount.min(100)) / 100.0
}

#[test]
fn edge_falloff_is_bounded_and_fades_before_the_centre() {
    for scale in [1., 1.25, 1.5, 2., 3.] {
        for amount in [0, 20, 70, 100, 255] {
            let width = span(scale, amount);
            assert!(width.is_multiple_of(2));
            let mut last = 1.;
            for i in 0..width {
                let a = weight((i as f32 + 0.5) / width as f32, amount);
                assert!((0.0..=last).contains(&a));
                if i >= width / 2 || amount == 0 {
                    assert_eq!(a, 0.);
                }
                last = a;
            }
        }
    }
}

pub(super) struct Lens {
    span: f32,
    brushes: [CompositionBrush; 4],
    wallpaper: Option<CompositionDrawingSurface>,
}

impl Lens {
    pub(super) fn new(gfx: &Rc<Gfx>, scale: f32, amount: u8, backdrop: &Backdrop) -> Result<Self> {
        let c = &gfx.compositor;
        let n = span(scale, amount);
        let size = n as f32;
        let wallpaper = match backdrop {
            Backdrop::Wallpaper(b) => Some(b.cast::<CompositionSurfaceBrush>()?.Surface()?.cast()?),
            Backdrop::Live => None,
            Backdrop::Solid => return Err(windows::Win32::Foundation::E_INVALIDARG.into()),
        };
        let live = if wallpaper.is_none() {
            let src = CompositionEffectSourceParameter::Create(h!("scene"))?;
            let mask = CompositionEffectSourceParameter::Create(h!("falloff"))?;
            Some(c.CreateEffectFactory(&Effect::live_edge(src.cast()?, mask.cast()?)?)?)
        } else {
            None
        };
        let build = |vertical: bool| -> Result<_> {
            let side = |far: bool| -> Result<CompositionBrush> {
                let (w, h) = if vertical { (n, 1) } else { (1, n) };
                let mut pixels = Vec::with_capacity(n as usize * 4);
                for i in 0..n {
                    let index = if far { n - 1 - i } else { i };
                    let alpha = weight((index as f32 + 0.5) / size, amount);
                    pixels.extend_from_slice(&[(alpha * 255.).round() as u8; 4]);
                }
                let ramp = gfx.layer()?;
                ramp.paint(w as f32, h as f32, 1., |p| p.raw(w, h, &pixels))?;
                ramp.stretch()?;
                if let Some(factory) = &live {
                    let brush = factory.CreateBrush()?;
                    brush.SetSourceParameter(h!("scene"), &c.CreateBackdropBrush()?)?;
                    brush.SetSourceParameter(h!("falloff"), ramp.brush())?;
                    brush.cast()
                } else {
                    ramp.brush().cast()
                }
            };
            Ok((side(false)?, side(true)?))
        };
        let (left, right) = build(true)?;
        let (top, bottom) = build(false)?;
        Ok(Self { span: size, brushes: [left, right, top, bottom], wallpaper })
    }
}

impl Glass {
    fn reflected_wall(&self, wall: &CompositionDrawingSurface, mask: &CompositionBrush, side: usize, span: f32) -> Result<CompositionMaskBrush> {
        let c = &self.gfx.compositor;
        let image = c.CreateSurfaceBrushWithSurface(wall)?;
        image.SetStretch(CompositionStretch::None)?;
        image.SetHorizontalAlignmentRatio(0.)?;
        image.SetVerticalAlignmentRatio(0.)?;
        let (screen, bitmap) = (self.rim.Size()?, wall.Size()?);
        let sx = screen.X / bitmap.Width;
        let sy = screen.Y / bitmap.Height;
        // A negative axis mirrors the wallpaper. Its origin stays in
        // monitor coordinates as the island moves or expands into a panel.
        let (scale, offset) = match side {
            0 => (Vector2 { X: -sx, Y: sy }, format!("Vector2(g.px - g.w*g.ax + {span}, g.h*g.ay - g.py)")),
            1 => (Vector2 { X: -sx, Y: sy }, "Vector2(g.px - g.w*g.ax + g.w, g.h*g.ay - g.py)".into()),
            2 => (Vector2 { X: sx, Y: -sy }, format!("Vector2(g.w*g.ax - g.px, g.py - g.h*g.ay + {span})")),
            _ => (Vector2 { X: sx, Y: -sy }, "Vector2(g.w*g.ax - g.px, g.py - g.h*g.ay + g.h)".into()),
        };
        image.SetScale(scale)?;
        image.StartAnimation(h!("Offset"), &self.expr(&HSTRING::from(offset))?)?;
        let brush = c.CreateMaskBrush()?;
        brush.SetMask(mask)?;
        brush.SetSource(&image)?;
        Ok(brush)
    }

    pub(super) fn set_lens(&self, lens: Option<&Lens>) -> Result<()> {
        let mut current = self.lens.borrow_mut();
        if current.is_none() && lens.is_none() {
            return Ok(());
        }
        let children = self.tint.Parent()?.Children()?;
        if let Some(old) = current.take() {
            children.Remove(&old)?;
        }
        let Some(lens) = lens else { return Ok(()) };
        let c = &self.gfx.compositor;
        let group = c.CreateContainerVisual()?;
        group.SetOpacity(self.background_opacity.get())?;
        group.StartAnimation(h!("Offset"), &self.expr(h!("Vector3(g.px - g.w * g.ax, g.py - g.h * g.ay, 0)"))?)?;
        let size = lens.span;
        let vertical = self.expr(&HSTRING::from(format!("Vector2({size}, g.h)")))?;
        let horizontal = self.expr(&HSTRING::from(format!("Vector2(g.w, {size})")))?;
        for (i, brush) in lens.brushes.iter().enumerate() {
            let strip = c.CreateSpriteVisual()?;
            if let Some(wall) = &lens.wallpaper {
                strip.SetBrush(&self.reflected_wall(wall, brush, i, size)?)?;
            } else {
                strip.SetBrush(brush)?;
            }
            strip.StartAnimation(h!("Size"), if i < 2 { &vertical } else { &horizontal })?;
            if i == 1 {
                strip.StartAnimation(h!("Offset"), &self.expr(&HSTRING::from(format!("Vector3(g.w - {size}, 0, 0)")))?)?;
            } else if i == 3 {
                strip.StartAnimation(h!("Offset"), &self.expr(&HSTRING::from(format!("Vector3(0, g.h - {size}, 0)")))?)?;
            }
            group.Children()?.InsertAtTop(&strip)?;
        }
        // The parent already clips to the animated silhouette. The tint,
        // controls and text must all stay above the refracted backdrop.
        children.InsertBelow(&group, &self.tint)?;
        *current = Some(group);
        Ok(())
    }
}
