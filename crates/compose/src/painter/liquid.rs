//! Small optical surfaces. The wallpaper lens stays in Composition. For a logo
//! the source is the icon itself, after its optional user-selected recolouring.
use super::*;
use smooth_shapes::color::Palette;

// Grow the plate gradually. Switching to a full inset at 22 px used to
// shrink a 21 px logo to 18 px when the user moved the size slider up.
fn plate_amount(side: f32) -> f32 {
    ((side - 16.) / 10.).clamp(0., 1.)
}

impl Painter<'_> {
    /// The same material on flat controls, sprite layers and editor chrome.
    /// Keep all highlights within the bounds used for hit testing and clipping.
    pub fn material(&self, a: Rect, radius: f32, color: Color, palette: &Palette) {
        if !palette.liquid || color.a <= 0.0 || !self.sees(a) || a.w.min(a.h) <= 2.0 {
            return self.fill(a, radius, color);
        }
        let rim = palette.rim;
        let strength = (color.a / 0.12).min(1.0) * rim.a;
        let highlight = |t: f32| color.mix(rim, t).alpha(color.a + (1.0 - color.a) * strength * t);
        let shadow = color.mix(Color::BLACK, 0.12).alpha(color.a);
        let top = if color.a < 0.5 { 0.14 } else { 0.23 };
        let stops = [(0., highlight(top)), (0.25, highlight(top * 0.28)), (0.55, color), (0.89, shadow), (1., highlight(0.085))];
        self.fill_gradient(a, radius, &stops, false);
        let light = |t| rim.alpha(strength * t);
        let edge = [(0., light(0.88)), (0.22, light(0.38)), (0.48, light(0.06)), (0.73, light(0.15)), (0.96, light(0.65)), (1., light(0.45))];
        self.stroke_gradient(a, radius, 0.94, &edge, true);
        if a.w.min(a.h) >= 20. {
            let shade = Color::BLACK.alpha(strength * if palette.dark { 0.13 } else { 0.075 });
            let bevel = [(0., light(0.14)), (0.35, light(0.)), (0.92, shade), (1., light(0.14))];
            self.stroke_gradient(a.inset(1., 1.), (radius - 1.).max(0.), 1.65, &bevel, false);
        }
    }

    /// DirectWrite masks this brush to the actual lines of each symbol.
    pub(super) fn glyph_light(&self, a: Rect, size: f32, col: Color) -> Option<ID2D1LinearGradientBrush> {
        let bright = col.r + col.g + col.b > 1.5;
        let light = col.mix(Color::WHITE, if bright { 0.52 } else { 0.26 }).alpha(col.a);
        let shade = col.mix(Color::BLACK, if bright { 0.22 } else { 0.38 }).alpha(col.a);
        let ramp = [(0., light), (0.35, col), (0.55, shade), (0.85, col), (1., light)];
        self.gradient(&ramp, (a.cx() - size * 0.15, a.cy() - size * 0.5), (a.cx() + size * 0.15, a.cy() + size * 0.5))
    }

    pub fn app_icon(&self, b: &Bitmap, a: Rect, opacity: f32, palette: &Palette) {
        if opacity <= 0. || !self.sees(a) || a.w.min(a.h) <= 0. {
            return;
        }
        if !palette.liquid {
            return self.image_fit(b, a, opacity);
        }
        let side = a.w.min(a.h);
        let tile = a.center(side, side);
        let plate = plate_amount(side);
        let pad = side * 0.085 * plate;
        // Never process large previews on the UI thread.
        let lens = b.w.max(b.h) <= 256;
        if pad == 0. {
            return self.fit(b, tile, opacity, lens);
        }
        self.icon_layer(tile, opacity, || {
            self.icon_plate(tile, palette, plate);
            self.fit(b, tile.inset(pad, pad), 1., lens);
        });
    }

    /// Fade one finished icon. Fading the plate, rim and logo separately
    /// makes the overlapping pixels more opaque than the slider requests.
    pub fn icon_layer(&self, a: Rect, opacity: f32, draw: impl FnOnce()) {
        if opacity <= 0. || !self.sees(a) {
            return;
        }
        if opacity >= 1. {
            return draw();
        }
        // Fractional device coordinates otherwise clip the antialiased rim a second time.
        let params = D2D1_LAYER_PARAMETERS1 { contentBounds: r(a.inset(-1., -1.)), opacity, ..Default::default() };
        unsafe { self.dc.PushLayer(&params, None) };
        draw();
        unsafe { self.dc.PopLayer() };
    }

    pub fn icon_plate(&self, a: Rect, palette: &Palette, opacity: f32) {
        if !palette.liquid || opacity <= 0. {
            return;
        }
        self.icon_layer(a, opacity, || self.material(a, a.h * 0.29, palette.card, palette));
    }
}

/// Approximate the normal from two samples of the alpha contour on each axis.
/// The centre stays sharp. Bend colour inwards without moving the silhouette,
/// then add a narrow key light and a weaker reflection on the opposing edge.
pub(super) fn refract(b: &Bitmap) -> Vec<u8> {
    let (w, h) = (b.w as usize, b.h as usize);
    let src = b.bgra.as_chunks::<4>().0;
    let mut out = b.bgra.clone();
    let depth = (w.min(h) / 18).max(1);
    let alpha = |x: usize, y: usize| if x < w && y < h { src[y * w + x][3] as f32 / 255. } else { 0. };
    for (index, dst) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let [_, _, _, a] = src[index];
        if a == 0 {
            continue;
        }
        let (x, y) = (index % w, index / w);
        let dx = alpha(x + depth, y) - alpha(x.wrapping_sub(depth), y);
        let dy = alpha(x, y + depth) - alpha(x, y.wrapping_sub(depth));
        let curve = (dx * dx + dy * dy).min(1.);
        if curve == 0. {
            continue;
        }
        let sample = |v: usize, n: f32, bound: usize| ((v as f32 + n * depth as f32 * 0.85).round() as usize).min(bound - 1);
        let behind = src[sample(y, dy, h) * w + sample(x, dx, w)];
        let key = (0.48 * dx + 0.78 * dy).clamp(-1., 1.);
        let sheen = 0.07 * curve + 0.44 * key.max(0.).powi(2) + 0.21 * (-key).max(0.).powi(4);
        let shade = 0.18 * (-key).max(0.);
        let a = a as f32;
        for ch in 0..3 {
            let base = dst[ch] as f32;
            let bent = behind[ch] as f32 * a / behind[3].max(1) as f32;
            let mix = if behind[3] == 0 { 0. } else { curve * (0.33 - ch as f32 * 0.035) };
            let color = (base + (bent - base) * mix) * (1. - shade);
            dst[ch] = (color + (a - color) * sheen).round().clamp(0., a) as u8;
        }
    }
    out
}

#[test]
fn liquid_logo_keeps_alpha_clear_padding_and_flat_centre() {
    let mut bytes = vec![0; 32 * 32 * 4];
    for y in 4..28 {
        for x in 4..28 {
            let i = (32 * y + x) * 4;
            bytes[i..i + 4].copy_from_slice(&[42, 75, 120, if x == 4 { 128 } else { 255 }]);
        }
    }
    let icon = Bitmap::new(32, 32, bytes);
    let glass = refract(&icon);
    assert_ne!(glass, icon.bgra);
    for (i, (plain, lens)) in icon.bgra.as_chunks::<4>().0.iter().zip(glass.as_chunks::<4>().0).enumerate() {
        assert_eq!(lens[3], plain[3]);
        assert!(lens[..3].iter().all(|v| *v <= lens[3]));
        if plain[3] == 0 || i == 16 * 32 + 16 {
            assert_eq!(lens, plain);
        }
    }
}

#[test]
fn glass_icons_grow_at_every_bar_size() {
    let width = |size| size * (1. - 0.17 * plate_amount(size));
    assert_eq!(width(16.), 16.);
    for n in 16..32 {
        assert!(width(n as f32 + 1.) > width(n as f32));
    }
    assert_eq!(plate_amount(26.), 1.);
}
