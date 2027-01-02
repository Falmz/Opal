//! The tint and bevel share the moving outline of the panel. Only the
//! reflection's centre changes on pointer motion, never the painted page.
use super::*;

pub(super) struct Reflection {
    sprite: SpriteVisual,
    brush: CompositionRadialGradientBrush,
    at: Cell<Option<Vector2>>,
}

impl Reflection {
    pub(super) fn opacity(&self, opacity: f32) -> Result<()> {
        self.sprite.StopAnimation(h!("Opacity"))?;
        self.sprite.SetOpacity(if self.at.get().is_some() { opacity } else { 0.0 })
    }
}

impl Glass {
    fn gradient(&self, stops: &[(f32, Color)], diagonal: bool) -> Result<CompositionLinearGradientBrush> {
        let c = &self.gfx.compositor;
        let brush = c.CreateLinearGradientBrush()?;
        brush.SetStartPoint(Vector2::default())?;
        brush.SetEndPoint(Vector2 { X: if diagonal { 1.0 } else { 0.0 }, Y: 1.0 })?;
        let colors = brush.ColorStops()?;
        for &(at, color) in stops {
            colors.Append(&c.CreateColorGradientStopWithOffsetAndColor(at, ui_color(color))?)?;
        }
        Ok(brush)
    }

    pub(super) fn finish(&self, p: &Palette, scale: f32) -> Result<()> {
        let shapes = self.rim.Shapes()?;
        if shapes.Size()? > 1 {
            shapes.RemoveAtEnd()?;
        }
        if let Some(old) = self.reflection.borrow_mut().take() {
            self.tint.Parent()?.Children()?.Remove(&old.sprite)?;
        }
        let edge = shapes.GetAt(0)?.cast::<CompositionSpriteShape>()?;
        if !p.liquid {
            self.tint.SetBrush(&self.gradient(&[(0., p.tint.0), (1., p.tint.1)], false)?)?;
            return edge.SetStrokeBrush(&self.gradient(&[(0., p.rim), (1., p.rim.alpha(p.rim.a * 0.3))], false)?);
        }
        self.tint.SetBrush(&self.gradient(&p.liquid_tint(), false)?)?;
        edge.SetStrokeBrush(&self.gradient(&p.liquid_edge(), true)?)?;

        let c = &self.gfx.compositor;
        let line = c.CreateRoundedRectangleGeometry()?;
        let width = 3.0 * scale;
        let inset = 1.0 + width / 2.0;
        let span = 2.0 * inset;
        let radius = format!("Max(Min(g.r, Min(g.w, g.h) / 2) - {inset}, 0)");
        line.StartAnimation(h!("Offset"), &self.expr(&HSTRING::from(format!("Vector2(g.px - g.w * g.ax + {inset}, g.py - g.h * g.ay + {inset})")))?)?;
        line.StartAnimation(h!("Size"), &self.expr(&HSTRING::from(format!("Vector2(Max(g.w - {span}, 0), Max(g.h - {span}, 0))")))?)?;
        line.StartAnimation(h!("CornerRadius"), &self.expr(&HSTRING::from(format!("Vector2({radius}, {radius})")))?)?;
        let bevel = c.CreateSpriteShapeWithGeometry(&line)?;
        bevel.SetStrokeThickness(width)?;
        bevel.SetStrokeBrush(&self.gradient(&p.liquid_bevel(), false)?)?;
        shapes.Append(&bevel)?;
        // Older compositors can still display the static material.
        self.reflection.replace(self.make_reflection(p, scale).ok());
        Ok(())
    }

    fn make_reflection(&self, p: &Palette, scale: f32) -> Result<Reflection> {
        let c = &self.gfx.compositor;
        let brush = c.CreateRadialGradientBrush()?;
        brush.SetMappingMode(CompositionMappingMode::Absolute)?;
        brush.SetEllipseRadius(Vector2 { X: 154.0 * scale, Y: 106.0 * scale })?;
        let colors = brush.ColorStops()?;
        let peak = p.rim.a * if p.dark { 0.13 } else { 0.28 };
        for (offset, gain) in [(0., 1.), (0.45, 0.42), (1., 0.)] {
            colors.Append(&c.CreateColorGradientStopWithOffsetAndColor(offset, ui_color(p.rim.alpha(peak * gain)))?)?;
        }
        let sprite = c.CreateSpriteVisual()?;
        sprite.SetBrush(&brush)?;
        sprite.SetOpacity(0.0)?;
        sprite.StartAnimation(h!("Offset"), &self.expr(h!("Vector3(g.px - g.w * g.ax, g.py - g.h * g.ay, 0)"))?)?;
        sprite.StartAnimation(h!("Size"), &self.expr(h!("Vector2(g.w, g.h)"))?)?;
        self.tint.Parent()?.Children()?.InsertAbove(&sprite, &self.tint)?;
        Ok(Reflection { sprite, brush, at: Cell::new(None) })
    }

    /// Physical pixels relative to the panel, or None on pointer exit.
    pub fn reflect(&self, point: Option<(f32, f32)>) -> Result<()> {
        let reflection = self.reflection.borrow();
        let Some(light) = reflection.as_ref() else { return Ok(()) };
        let at = point.map(|(x, y)| Vector2 { X: x.round(), Y: y.round() });
        let old = light.at.get();
        if at == old {
            return Ok(());
        }
        if let Some(center) = at {
            light.brush.SetEllipseCenter(center)?;
        }
        if old.is_some() != at.is_some() {
            let opacity = if at.is_some() { self.background_opacity.get() } else { 0.0 };
            fade(&light.sprite, None, opacity, Duration::from_millis(if at.is_some() { 110 } else { 180 }), Duration::ZERO)?;
        }
        light.at.set(at);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_shapes::color::rgb;
    use windows::Win32::System::WinRT::*;

    #[test]
    fn liquid_restyle_tracks_the_panel_and_releases_the_highlight() -> Result<()> {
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
        let glass = Glass::new(&gfx, (1280., 720.))?;
        glass.over()?;
        let layers = glass.tint.Parent()?.Children()?.Count()?;
        for (dark, scale) in [(true, 1.), (false, 1.25), (true, 2.)] {
            let style = GlassStyle::new(&gfx, Backdrop::Solid, scale, 0.6)?;
            let original = Palette::new(dark, rgb(0x67a8ff), 0.62);
            let mut liquid = original;
            liquid.liquid_glass();
            glass.move_to(Shape { rect: rect(10., 20., 180. * scale, 42. * scale), radius: 21. * scale }, None)?;
            let wall = gfx.layer()?;
            wall.paint(160., 90., 1., |p| p.fill(p.area(), 0., original.solid))?;
            wall.stretch()?;
            for mode in [Backdrop::Live, Backdrop::Wallpaper(wall.brush().cast()?)] {
                let mut refracted = GlassStyle::new(&gfx, mode, scale, 0.6)?;
                refracted.lens = Some(lens::Lens::new(&gfx, scale, 75, &refracted.backdrop)?);
                glass.style(&refracted, &liquid)?;
                assert_eq!(glass.lens.borrow().as_ref().unwrap().Children()?.Count()?, 4);
            }
            for material in [&original, &liquid] {
                for background in [Backdrop::Solid, Backdrop::Live, Backdrop::Wallpaper(wall.brush().cast()?)] {
                    let style = GlassStyle::new(&gfx, background, scale, 0.6)?.with_refraction(&gfx, 75);
                    glass.style(&style, material)?;
                    glass.reflect(Some((76., 24.)))?;
                    for opacity in [0., 0.25, 0.5, 0.75, 1.] {
                        glass.set_background_opacity(opacity)?;
                        assert_eq!(glass.backdrop.Opacity()?, opacity);
                        assert_eq!(glass.shadow.Opacity()?, opacity);
                        assert_eq!(glass.tint.Opacity()?, opacity);
                        assert_eq!(glass.rim.Opacity()?, opacity);
                        assert_eq!(glass.frost.borrow().as_ref().unwrap().Opacity()?, opacity);
                        if let Some(lens) = &*glass.lens.borrow() {
                            assert_eq!(lens.Opacity()?, opacity);
                        }
                        if let Some(light) = &*glass.reflection.borrow() {
                            assert_eq!(light.sprite.Opacity()?, opacity);
                        }
                        assert_eq!(glass.content.Opacity()?, 1.);
                        assert_eq!(glass.above.Opacity()?, 1.);
                    }
                }
            }
            glass.set_background_opacity(0.)?;
            assert_eq!(glass.lens.borrow().as_ref().unwrap().Opacity()?, 0.);
            glass.set_background_opacity(1.)?;
            glass.style(&style, &original)?;
            assert!(glass.lens.borrow().is_none());
            let style = style.with_refraction(&gfx, 100);
            assert!(style.lens.is_none());
            glass.style(&style, &liquid)?;
            glass.style(&style, &liquid)?;
            assert_eq!(glass.rim.Shapes()?.Size()?, 2);
            let supported = gfx.compositor.CreateRadialGradientBrush().is_ok();
            assert_eq!(glass.tint.Parent()?.Children()?.Count()?, layers + i32::from(supported));
            glass.reflect(Some((76.3, 25.8)))?;
            glass.set_background_opacity(0.)?;
            if let Some(light) = &*glass.reflection.borrow() {
                assert_eq!(light.brush.EllipseCenter()?, Vector2 { X: 76., Y: 26. });
                assert_eq!(light.sprite.Opacity()?, 0.);
            }
            glass.reflect(None)?;
            glass.set_background_opacity(1.)?;
            glass.style(&style, &original)?;
            assert_eq!(glass.tint.Parent()?.Children()?.Count()?, layers);
            assert_eq!(glass.rim.Shapes()?.Size()?, 1);
            assert!(glass.reflection.borrow().is_none());
        }
        Ok(())
    }
}
