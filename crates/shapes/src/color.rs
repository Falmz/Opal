//! Colours: the accent taken from the wallpaper and the palettes built from it.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

pub const fn rgb(hex: u32) -> Color {
    Color { r: ((hex >> 16) & 255) as f32 / 255.0, g: ((hex >> 8) & 255) as f32 / 255.0, b: (hex & 255) as f32 / 255.0, a: 1.0 }
}

impl Color {
    pub const WHITE: Color = rgb(0xffffff);
    pub const BLACK: Color = rgb(0);
    pub const fn alpha(self, a: f32) -> Color {
        Color { a, ..self }
    }
    pub fn mix(self, o: Color, t: f32) -> Color {
        let m = |a: f32, b: f32| a + (b - a) * t;
        Color { r: m(self.r, o.r), g: m(self.g, o.g), b: m(self.b, o.b), a: m(self.a, o.a) }
    }
    pub fn luminance(self) -> f32 {
        let f = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        0.2126 * f(self.r) + 0.7152 * f(self.g) + 0.0722 * f(self.b)
    }
    pub fn contrast(self, o: Color) -> f32 {
        let (a, b) = (self.luminance(), o.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    pub fn hsl(self) -> (f32, f32, f32) {
        let (mx, mn) = (self.r.max(self.g).max(self.b), self.r.min(self.g).min(self.b));
        let (l, d) = ((mx + mn) / 2.0, mx - mn);
        if d < 1e-5 {
            return (0.0, 0.0, l);
        }
        let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-5);
        let h = if mx == self.r {
            ((self.g - self.b) / d).rem_euclid(6.0)
        } else if mx == self.g {
            (self.b - self.r) / d + 2.0
        } else {
            (self.r - self.g) / d + 4.0
        };
        (h * 60.0, s.min(1.0), l)
    }
    pub fn from_hsl(h: f32, s: f32, l: f32) -> Color {
        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let hp = h.rem_euclid(360.0) / 60.0;
        let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
        let (r, g, b) = match hp as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = l - c / 2.0;
        Color { r: r + m, g: g + m, b: b + m, a: 1.0 }
    }
    pub fn hex(self) -> String {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02x}{:02x}{:02x}", q(self.r), q(self.g), q(self.b))
    }
    pub fn parse(s: &str) -> Option<Color> {
        let h = s.trim().trim_start_matches('#');
        (h.len() == 6).then(|| u32::from_str_radix(h, 16).ok()).flatten().map(rgb)
    }
    /// Settings use CSS channel order, with opacity last. Six digits imply an opaque colour.
    pub fn parse_rgba(s: &str) -> Option<Color> {
        let h = s.trim().strip_prefix('#')?;
        if !matches!(h.len(), 6 | 8) || !h.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(h, 16).ok()?;
        Some(if h.len() == 6 { rgb(value) } else { rgb(value >> 8).alpha((value & 255) as f32 / 255.0) })
    }
    pub fn hex_rgba(self) -> String {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02X}{:02X}{:02X}{:02X}", byte(self.r), byte(self.g), byte(self.b), byte(self.a))
    }
}

/// The hue covering the most of an image, weighted towards colours that read as colours.
/// `None` for a grey image.
pub fn accent(rgba: &[u8]) -> Option<Color> {
    let mut w = [0f32; 36];
    let mut sum = [(0f32, 0f32, 0f32); 36];
    let mut n = 0f32;
    for p in rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 128) {
        let c = Color { r: p[0] as f32 / 255.0, g: p[1] as f32 / 255.0, b: p[2] as f32 / 255.0, a: 1.0 };
        let (h, s, l) = c.hsl();
        n += 1.0;
        let k = s * (1.0 - (2.0 * l - 1.0).abs()).powf(0.7);
        if k < 0.06 {
            continue;
        }
        let i = (h / 10.0) as usize % 36;
        w[i] += k;
        sum[i].0 += c.r * k;
        sum[i].1 += c.g * k;
        sum[i].2 += c.b * k;
    }
    let smooth = |i: usize| w[i] + 0.6 * (w[(i + 1) % 36] + w[(i + 35) % 36]);
    let i = (0..36).max_by(|&a, &b| smooth(a).total_cmp(&smooth(b)))?;
    if w[i] < n * 0.004 || w[i] == 0.0 {
        return None;
    }
    let c = Color { r: sum[i].0 / w[i], g: sum[i].1 / w[i], b: sum[i].2 / w[i], a: 1.0 };
    Some(vivid(c))
}

/// Same hue, in the range where it works as an accent on dark and light glass.
pub fn vivid(c: Color) -> Color {
    let (h, s, l) = c.hsl();
    readable(Color::from_hsl(h, s.clamp(0.55, 0.85), l.clamp(0.58, 0.68)))
}
/// Same colour, only lighter where it would be lost on dark glass. A grey one stays grey.
pub fn readable(mut out: Color) -> Color {
    // Blues and violets look darker than their lightness says.
    for _ in 0..8 {
        if out.contrast(rgb(0x131318)) >= 5.0 {
            break;
        }
        out = out.mix(Color::WHITE, 0.08);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub liquid: bool,
    pub text: Color,
    pub dim: Color,
    pub faint: Color,
    pub card: Color,
    /// Buttons and the empty part of sliders, rings and switches.
    pub track: Color,
    /// What fields and pickers sit in, and what lies on top there: the chosen item.
    pub well: Color,
    pub raised: Color,
    /// Under the pointer.
    pub glow: Color,
    pub line: Color,
    pub accent: Color,
    pub on_accent: Color,
    /// Glass tint, top and bottom.
    pub tint: (Color, Color),
    /// The opaque fallback when Windows' transparency effects are off.
    pub solid: Color,
    pub rim: Color,
    pub good: Color,
    pub warn: Color,
    pub bad: Color,
}

// Keep the order, labels and accessors of the editable colours in one place.
macro_rules! palette_fields {
    ($($key:literal => $field:ident $(.$index:tt)?),+ $(,)?) => {
        /// Apply overrides in this order so an explicit foreground takes precedence over its automatic value.
        pub const KEYS: [&'static str; 18] = [$($key),+];

        pub fn get(&self, key: &str) -> Option<Color> {
            match key {
                $($key => Some(self.$field$(.$index)?),)+
                _ => None,
            }
        }
        pub fn set(&mut self, key: &str, color: Color) {
            match key {
                $($key => self.$field$(.$index)? = color,)+
                _ => return,
            }
            if key == "accent" {
                self.on_accent = if color.contrast(Color::BLACK) >= color.contrast(Color::WHITE) { Color::BLACK } else { Color::WHITE };
            }
        }
    };
}

impl Palette {
    /// Keep the hue, status colours and accent of the selected palette.
    /// User overrides are applied after this material is selected.
    pub fn liquid_glass(&mut self) {
        self.liquid = true;
        let dark = self.dark;
        let ice = self.accent.mix(Color::WHITE, 0.78);
        self.rim = ice.mix(Color::WHITE, 0.65).alpha(if dark { 0.78 } else { 0.97 });
        let (top, bottom) = self.tint;
        self.tint = (top.mix(ice, if dark { 0.075 } else { 0.20 }).alpha(top.a), bottom.mix(self.accent, if dark { 0.045 } else { 0.07 }).alpha(bottom.a));
        self.dim = self.dim.alpha(self.dim.a.max(0.82));
        self.faint = self.faint.alpha(self.faint.a.max(0.68));
        self.card = self.card.mix(ice, 0.24).alpha(if dark { 0.088 } else { 0.41 });
        self.track = self.track.alpha(if dark { 0.16 } else { 0.105 });
        self.well = if dark { self.solid.alpha(0.34) } else { self.well.alpha(0.095) };
        self.raised = ice.alpha(if dark { 0.25 } else { 0.90 });
        self.glow = if dark { ice.alpha(0.14) } else { self.accent.alpha(0.105) };
        self.line = self.line.alpha(if dark { 0.15 } else { 0.13 });
    }

    /// The same optical layers are used by Composition and the offline renderer.
    pub fn liquid_tint(&self) -> [(f32, Color); 5] {
        let (a, b) = self.tint;
        let highlight = |c: Color, amount| c.mix(Color::WHITE, amount).alpha(c.a);
        [
            (0., highlight(a, if self.dark { 0.19 } else { 0.72 })),
            (0.13, highlight(a, if self.dark { 0.045 } else { 0.35 })),
            (0.46, a.mix(b, 0.55)),
            (0.85, b),
            (1., highlight(b, if self.dark { 0.09 } else { 0.49 })),
        ]
    }

    /// Opposing glints follow the rounded silhouette, even as it stretches.
    pub fn liquid_edge(&self) -> [(f32, Color); 6] {
        let light = |opacity| self.rim.alpha(self.rim.a * opacity);
        [(0., light(0.74)), (0.12, self.rim), (0.37, light(0.36)), (0.59, light(0.19)), (0.87, light(0.93)), (1., light(0.56))]
    }

    pub fn liquid_bevel(&self) -> [(f32, Color); 4] {
        let light = |opacity| self.rim.alpha(self.rim.a * opacity);
        let shade = self.solid.mix(Color::BLACK, 0.65).alpha(self.rim.a * if self.dark { 0.24 } else { 0.13 });
        [(0., light(0.20)), (0.38, light(0.02)), (0.80, shade), (1., light(0.28))]
    }

    palette_fields! {
        "text" => text,
        "dim" => dim,
        "faint" => faint,
        "card" => card,
        "track" => track,
        "well" => well,
        "raised" => raised,
        "glow" => glow,
        "line" => line,
        "accent" => accent,
        "on_accent" => on_accent,
        "tint_top" => tint.0,
        "tint_bottom" => tint.1,
        "solid" => solid,
        "rim" => rim,
        "good" => good,
        "warn" => warn,
        "bad" => bad,
    }

    /// Give the glass, controls and text a common hue. Keep status colours and the
    /// user's choice of opacity, including the extra body of the light glass.
    pub fn wallpaper(dark: bool, accent: Color, strength: f32) -> Self {
        let mut p = Self::new(dark, accent, strength);
        let (h, s, l) = accent.hsl();
        // HSL saturation alone can be high for nearly black or white pixels.
        // Fade the whole family to neutral when there is too little colour to identify a hue.
        let chroma = s * (1.0 - (2.0 * l - 1.0).abs());
        let amount = (s * 1.35).min(1.0) * (chroma / 0.18).min(1.0);
        let tone = |saturation, lightness| Color::from_hsl(h, saturation * amount, lightness);
        let (top, bottom) = (p.tint.0.a, p.tint.1.a);
        if dark {
            p.tint = (tone(0.54, 0.137).alpha(top), tone(0.58, 0.067).alpha(bottom));
            p.solid = tone(0.50, 0.103);
            p.rim = tone(0.72, 0.84).alpha(0.27);
            p.text = tone(0.63, 0.966);
            p.dim = tone(0.36, 0.825);
            p.faint = tone(0.28, 0.677);
            p.card = tone(0.62, 0.67).alpha(0.10);
            p.track = tone(0.69, 0.68).alpha(0.19);
            p.well = tone(0.55, 0.032).alpha(0.40);
            p.raised = tone(0.71, 0.78).alpha(0.23);
            p.glow = tone(0.67, 0.75).alpha(0.12);
            p.line = tone(0.58, 0.82).alpha(0.15);
        } else {
            p.tint = (tone(0.60, 0.966).alpha(top), tone(0.66, 0.90).alpha(bottom));
            p.solid = tone(0.58, 0.945);
            p.rim = tone(0.72, 0.989).alpha(0.82);
            p.text = tone(0.57, 0.10);
            p.dim = tone(0.42, 0.23);
            p.faint = tone(0.27, 0.33);
            p.card = tone(0.86, 0.975).alpha(0.62);
            p.track = tone(0.60, 0.39).alpha(0.145);
            p.well = tone(0.60, 0.27).alpha(0.11);
            p.raised = tone(0.70, 0.982).alpha(0.94);
            p.glow = tone(0.70, 0.43).alpha(0.085);
            p.line = tone(0.60, 0.27).alpha(0.16);
        }
        // Accent text has to stand out even on the lightest dark card or the darkest light glass.
        let backdrop = if dark { p.tint.0.mix(p.card, p.card.a) } else { p.tint.1 };
        let mut highlight = tone(0.85, if dark { 0.625 } else { 0.38 });
        for _ in 0..16 {
            if highlight.contrast(backdrop) >= 4.5 {
                break;
            }
            highlight = highlight.mix(if dark { Color::WHITE } else { Color::BLACK }, 0.06);
        }
        p.set("accent", highlight);
        p
    }

    pub fn new(dark: bool, accent: Color, strength: f32) -> Self {
        let (h, _, _) = accent.hsl();
        let strength = strength.clamp(0.3, 0.95);
        let on_accent = if accent.contrast(rgb(0x101014)) >= accent.contrast(Color::WHITE) { rgb(0x101014) } else { Color::WHITE };
        if dark {
            let base = Color::from_hsl(h, 0.16, 0.075);
            let deep = Color::from_hsl(h, 0.20, 0.055);
            Self {
                dark,
                liquid: false,
                text: rgb(0xf6f6f8),
                dim: Color::WHITE.alpha(0.66),
                faint: Color::WHITE.alpha(0.42),
                card: Color::WHITE.alpha(0.065),
                track: Color::WHITE.alpha(0.12),
                well: Color::WHITE.alpha(0.065),
                raised: Color::WHITE.alpha(0.17),
                glow: Color::WHITE.alpha(0.065),
                line: Color::WHITE.alpha(0.09),
                accent,
                on_accent,
                tint: (base.alpha(strength), deep.alpha((strength + 0.08).min(0.97))),
                solid: Color::from_hsl(h, 0.10, 0.09),
                rim: Color::WHITE.alpha(0.16),
                good: rgb(0x4ade80),
                warn: rgb(0xfbbf24),
                bad: rgb(0xf87171),
            }
        } else {
            // White glass needs more body than black, or a dark wallpaper makes it look dirty.
            let strength = 1.0 - (1.0 - strength) * 0.62;
            let base = Color::from_hsl(h, 0.30, 0.97);
            let mut accent = accent;
            while accent.contrast(Color::WHITE) < 4.5 {
                accent = accent.mix(Color::BLACK, 0.06);
            }
            Self {
                dark,
                liquid: false,
                text: rgb(0x16161a),
                dim: Color::BLACK.alpha(0.62),
                faint: Color::BLACK.alpha(0.44),
                card: Color::WHITE.alpha(0.46),
                track: Color::BLACK.alpha(0.08),
                well: Color::BLACK.alpha(0.055),
                raised: Color::WHITE.alpha(0.88),
                glow: Color::BLACK.alpha(0.045),
                line: Color::BLACK.alpha(0.08),
                accent,
                on_accent: Color::WHITE,
                tint: (base.alpha(strength), base.mix(Color::from_hsl(h, 0.35, 0.9), 0.6).alpha((strength + 0.06).min(0.97))),
                solid: Color::from_hsl(h, 0.16, 0.95),
                rim: Color::WHITE.alpha(0.7),
                good: rgb(0x16a34a),
                warn: rgb(0xb45309),
                bad: rgb(0xdc2626),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn liquid_glass_keeps_tint_strength_and_readable_text_in_both_modes() {
        for dark in [false, true] {
            for tint in [0.3, 0.62, 0.95] {
                let mut p = Palette::new(dark, rgb(0x529cfa), tint);
                let original = p;
                p.liquid_glass();
                assert_eq!((original.tint.0.a, original.tint.1.a), (p.tint.0.a, p.tint.1.a));
                assert_eq!((original.accent, original.good, original.warn, original.bad), (p.accent, p.good, p.warn, p.bad));
                for (_, color) in p.liquid_tint() {
                    assert!(p.text.contrast(color) >= 4.5);
                }
                for stops in [&p.liquid_tint()[..], &p.liquid_bevel(), &p.liquid_edge()] {
                    assert!(stops.windows(2).all(|s| s[0].0 < s[1].0));
                    assert!(stops.iter().all(|(_, c)| (0.0..=1.0).contains(&c.a)));
                }
                p.rim = Color::WHITE.alpha(0.);
                assert!(p.liquid_edge().iter().chain(&p.liquid_bevel()).all(|(_, c)| c.a == 0.));
            }
        }
    }

    #[test]
    fn rgba_preserves_all_opacity_values_and_keeps_rgb_compatible() {
        assert_eq!(Color::parse_rgba(" #04AdFe "), Some(rgb(0x04adfe)));
        assert_eq!(rgb(0x04adfe).alpha(0.5).hex_rgba(), "#04ADFE80");
        for alpha in 0..=255 {
            let c = rgb(0x04adfe).alpha(alpha as f32 / 255.0);
            assert_eq!(Color::parse_rgba(&c.hex_rgba()), Some(c));
        }
        for bad in ["", "#123", "001122FF", "##001122", "#+01122", "#1234567", "#001122GG", "#FF00😄"] {
            assert_eq!(Color::parse_rgba(bad), None);
        }
        assert_eq!(Color::parse("04AdFe"), Some(rgb(0x04adfe)));
        assert_eq!(Color::parse("#04ADFE80"), None);
        assert_eq!(rgb(0x04adfe).alpha(0.5).hex(), "#04adfe");
    }

    #[test]
    fn overrides_are_independent_and_explicit_accent_text_wins() {
        let mut p = Palette::new(true, rgb(0x4156af), 0.62);
        let value = |i: usize| rgb(0x113344 + i as u32).alpha(0.375);
        for (i, key) in Palette::KEYS.into_iter().enumerate() {
            p.set(key, value(i));
        }
        for (i, key) in Palette::KEYS.into_iter().enumerate() {
            assert_eq!(p.get(key), Some(value(i)), "{key}");
        }
        let saved = p;
        p.set("unknown", Color::WHITE);
        assert_eq!(p, saved);
        assert_eq!(p.get("unknown"), None);
        p.set("accent", Color::WHITE);
        assert_eq!(p.on_accent, Color::BLACK);
        p.set("accent", Color::BLACK);
        assert_eq!(p.on_accent, Color::WHITE);
    }

    #[test]
    fn wallpaper_neutrals_have_no_hue_and_keep_status_colours_and_opacity() {
        for dark in [true, false] {
            for grey in [Color::BLACK, rgb(0x888888), Color::WHITE] {
                for strength in [0.0, 0.62, 1.0] {
                    let p = Palette::wallpaper(dark, grey, strength);
                    let base = Palette::new(dark, grey, strength);
                    assert_eq!((p.good, p.warn, p.bad), (base.good, base.warn, base.bad));
                    assert_eq!((p.tint.0.a, p.tint.1.a), (base.tint.0.a, base.tint.1.a));
                    for key in Palette::KEYS {
                        if !matches!(key, "good" | "warn" | "bad") {
                            let c = p.get(key).unwrap();
                            assert_eq!((c.r, c.g), (c.g, c.b), "{key}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn wallpaper_contrast_on_glass_cards_and_controls() {
        let over = |fg: Color, bg: Color| bg.mix(fg, fg.a);
        for dark in [true, false] {
            for h in (0..360).step_by(5) {
                for saturation in [0.0, 0.4, 1.0] {
                    let p = Palette::wallpaper(dark, Color::from_hsl(h as f32, saturation, 0.5), 0.62);
                    assert!(p.on_accent.contrast(p.accent) >= 4.5);
                    for base in [p.solid, p.tint.0, p.tint.1] {
                        let card = over(p.card, base);
                        let well = over(p.well, card);
                        assert!(p.accent.contrast(base) >= 4.5 && p.accent.contrast(card) >= 4.5, "hue {h}, dark {dark}");
                        for surface in [base, card, over(p.track, card), well, over(p.raised, well)] {
                            assert!(p.text.contrast(surface) >= 4.5 && p.dim.contrast(surface) >= 4.5, "hue {h}, dark {dark}");
                        }
                        assert!(p.faint.contrast(well) >= 4.5);
                    }
                }
            }
        }
    }

    #[test]
    fn hsl_round_trip() {
        for c in [0x336699, 0xffcc00, 0x10ff80, 0x7f7f7f, 0xd76689] {
            let (h, s, l) = rgb(c).hsl();
            assert_eq!(Color::from_hsl(h, s, l).hex(), rgb(c).hex());
        }
    }
    #[test]
    fn a_dull_colour_becomes_readable_and_keeps_its_hue() {
        let c = readable(rgb(0x7b797d));
        assert!(c.contrast(rgb(0x131318)) >= 5.0);
        assert!(c.hsl().1 < 0.1, "grey stays grey");
        assert_eq!(readable(Color::WHITE), Color::WHITE);
    }
    #[test]
    fn accent_follows_the_image() {
        let img = |hex: u32, n: usize| [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255].repeat(n);
        let mut px = img(0x808080, 600);
        px.extend(img(0xd05070, 300));
        px.extend(img(0x3060c0, 100));
        let (h, ..) = accent(&px).unwrap().hsl();
        assert!(!(20.0..=330.0).contains(&h), "{h}");
        assert_eq!(accent(&img(0x404040, 100)), None);
        assert_eq!(accent(&[]), None);
    }
    #[test]
    fn text_is_readable_on_every_accent() {
        for h in (0..360).step_by(15) {
            for dark in [true, false] {
                let p = Palette::new(dark, vivid(Color::from_hsl(h as f32, 0.9, 0.4)), 0.7);
                assert!(p.text.contrast(p.solid) > 7.0);
                assert!(p.on_accent.contrast(p.accent) > 3.0, "hue {h} dark {dark}: {}", p.on_accent.contrast(p.accent));
            }
        }
    }
}
