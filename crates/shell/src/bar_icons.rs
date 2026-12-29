//! Taskbar-only icon styling. Keep the original bitmap for Start, search and notifications.
use crate::state::State;
use crate::ui::Drawn;
use smooth_compose::Bitmap;
use smooth_core::color::{rgb, Color};
use smooth_core::config::IconStyle;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

pub fn app_icon(st: &State, monitor: isize, id: &str, name: &str) -> Drawn {
    preview_icon(st, monitor, id, name, st.bar_for(monitor))
}
pub fn preview_icon(st: &State, monitor: isize, id: &str, name: &str, bar: &smooth_core::config::Bar) -> Drawn {
    let source = bar.icons.get(id).map_or(id, String::as_str);
    let tone = match bar.icon_style {
        IconStyle::Original => None,
        IconStyle::Smooth => Some(Tone { dark: st.pal.dark, hue: None }),
        IconStyle::Accent => {
            // The separate icon slider owns the alpha, including when accent fills are transparent.
            let ink = st.pal.accent.alpha(1.0);
            Some(Tone { dark: st.pal.dark, hue: Some(if st.pal.dark { smooth_core::color::readable(ink) } else { ink }) })
        }
        IconStyle::Wallpaper => {
            let engine = bar.wallpaper_engine.then(|| st.engine_accents.get(&monitor)).flatten();
            let hue = engine.or_else(|| st.icon_accents.get(&monitor)).copied().unwrap_or(Some(st.accent));
            Some(Tone { dark: st.pal.dark, hue })
        }
    };
    match st.icon(source) {
        Some(bitmap) => Drawn::Icon(
            match tone {
                None => bitmap,
                Some(tone) => st.bar_icons.get(&bitmap, tone),
            },
            bar.icon_opacity,
        ),
        None => Drawn::Letter(name.to_owned(), tone.map(|t| t.ramp()[1]), bar.icon_opacity),
    }
}

// Sprites compare bitmap identity on every redraw. A weak source also makes a
// new icon loaded at the same path a cache miss, without keeping the old pixels.
#[derive(Default)]
pub struct Cache(RefCell<VecDeque<Variant>>);

struct Variant {
    source: Weak<Bitmap>,
    tone: Tone,
    image: Rc<Bitmap>,
}

impl Cache {
    const CAPACITY: usize = 128;

    fn get(&self, source: &Rc<Bitmap>, tone: Tone) -> Rc<Bitmap> {
        let mut entries = self.0.borrow_mut();
        let key = Rc::downgrade(source);
        if let Some(i) = entries.iter().position(|v| v.source.ptr_eq(&key) && v.tone == tone) {
            let hit = entries.remove(i).unwrap();
            let image = hit.image.clone();
            entries.push_front(hit);
            return image;
        }
        let image = tone.paint(source);
        entries.retain(|v| v.source.strong_count() > 0);
        entries.truncate(Self::CAPACITY - 1);
        entries.push_front(Variant { source: key, tone, image: image.clone() });
        image
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Tone {
    dark: bool,
    hue: Option<Color>,
}

impl Tone {
    /// Keep a distinct shadow and highlight even on black, white or very bright desktops.
    fn ramp(self) -> [Color; 3] {
        let Some(accent) = self.hue else {
            return match self.dark {
                true => [rgb(0x505c73), rgb(0xc5d1e4), Color::WHITE],
                false => [rgb(0x101725), rgb(0x40516a), rgb(0x9caec5)],
            };
        };
        let (h, s, _) = accent.hsl();
        let shade = |l| Color::from_hsl(h, s, l);
        if self.dark {
            [shade(0.28), accent.mix(Color::WHITE, 0.15), shade(0.94)]
        } else {
            let mut mid = shade(0.43);
            while mid.contrast(Color::WHITE) < 4.0 {
                mid = mid.mix(Color::BLACK, 0.1);
            }
            [shade(0.11), mid, mid.mix(Color::WHITE, 0.46)]
        }
    }

    fn paint(self, source: &Bitmap) -> Rc<Bitmap> {
        let (w, h) = (source.w as usize, source.h as usize);
        let mut out = source.bgra.clone();
        let pixels = source.bgra.as_chunks::<4>().0;
        // Normalise brightness within each logo so that two coloured regions
        // remain distinguishable after tinting. Ignore transparent padding.
        let mut range = (1.0_f32, 0.0_f32);
        let mut levels: Vec<f32> = pixels
            .iter()
            .map(|&[b, g, r, a]| {
                let v = (0.24 * r as f32 + 0.66 * g as f32 + 0.10 * b as f32) / a.max(1) as f32;
                if a >= 128 {
                    range = (range.0.min(v), range.1.max(v));
                }
                v
            })
            .collect();
        let center = (range.0 + range.1) / 2.0;
        let extent = (range.1 - range.0).max(0.42);
        for v in &mut levels {
            *v = ((*v - center) / extent).clamp(-0.5, 0.5);
        }
        let [shadow, body, light] = self.ramp();
        let step = (w.min(h) / 36).max(1);
        let height = |x: usize, y: usize| {
            if x >= w || y >= h {
                return 0.0;
            }
            let i = y * w + x;
            (0.65 + levels[i] * 0.55) * pixels[i][3] as f32 / 255.0
        };
        for (i, p) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let alpha = p[3] as f32;
            if alpha == 0.0 {
                *p = [0; 4];
                continue;
            }
            let (x, y) = (i % w, i / w);
            let slope = height(x + step, y + step) - height(x.wrapping_sub(step), y.wrapping_sub(step));
            let sheen = 0.5 - (x + y) as f32 / (w + h) as f32;
            let surface = if self.hue.is_some() { levels[i] * 1.55 + sheen * 0.53 + slope * 0.22 } else { levels[i] * 1.5 + sheen * 0.8 + slope * 0.58 };
            let edge = if surface < 0.0 { shadow } else { light };
            let color = body.mix(edge, surface.abs().min(1.0));
            // Direct2D consumes premultiplied BGRA, including along anti-aliased edges.
            let channel = |v: f32| (v.clamp(0.0, 1.0) * alpha).round() as u8;
            *p = [channel(color.b), channel(color.g), channel(color.r), p[3]];
        }
        Bitmap::new(source.w, source.h, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_core::config::{Config, Lang};
    use smooth_platform::util::SystemLook;

    fn example() -> Rc<Bitmap> {
        Bitmap::new(3, 2, vec![0, 0, 0, 0, 15, 0, 64, 64, 0, 0, 0, 255, 255, 255, 255, 255, 0, 255, 0, 255, 30, 30, 30, 50])
    }

    #[test]
    fn preserve_silhouette_and_translucent_edges_in_both_themes() {
        let icon = example();
        for dark in [false, true] {
            for hue in [None, Some(rgb(0xf8c324)), Some(rgb(0x5987ec))] {
                let tone = Tone { dark, hue };
                let painted = tone.paint(&icon);
                assert_eq!((painted.w, painted.h), (3, 2));
                for (a, b) in painted.bgra.as_chunks::<4>().0.iter().zip(icon.bgra.as_chunks::<4>().0) {
                    assert_eq!(a[3], b[3]);
                    assert!(a[..3].iter().all(|&v| v <= a[3]));
                }
                assert_ne!(&painted.bgra[8..12], &painted.bgra[12..16]);
                let background = if dark { rgb(0x181821) } else { rgb(0xf0f0f3) };
                assert!(tone.ramp()[1].contrast(background) >= 3.0);
            }
        }
    }

    #[test]
    fn single_colour_marks_stay_visible_and_have_relief() {
        for value in [0, 255] {
            let flat = Bitmap::new(8, 8, [value, value, value, 255].repeat(64));
            let dark = Tone { dark: true, hue: None }.paint(&flat);
            let light = Tone { dark: false, hue: None }.paint(&flat);
            assert!(dark.bgra[0] > dark.bgra[252]);
            assert!(dark.bgra[128] > light.bgra[128]);
        }
    }

    #[test]
    fn taskbar_uses_original_custom_art_and_each_monitors_wallpaper() {
        let look = SystemLook { dark: true, transparency: true, animations: true, h24: true, language: Lang::Ru, accent: None };
        let mut st = State::new(Config::default(), look);
        let original = example();
        st.cfg.bar.icons.insert("app".into(), "custom.png".into());
        st.icons.borrow_mut().insert("custom.png".into(), Some(original.clone()));
        let get = |st: &State, screen| match app_icon(st, screen, "app", "App") {
            Drawn::Icon(pic, _) => pic,
            _ => panic!("missing icon"),
        };
        assert!(Rc::ptr_eq(&get(&st, 1), &original));
        st.pal.accent = rgb(0x11ee11);
        st.cfg.bar.icon_style = IconStyle::Accent;
        let green = get(&st, 1);
        assert!(green.bgra[17] > green.bgra[16] && green.bgra[17] > green.bgra[18]);
        st.pal.accent = st.pal.accent.alpha(0.1);
        assert!(Rc::ptr_eq(&get(&st, 1), &green));
        st.icon_accents.insert(1, Some(rgb(0xec5151)));
        st.icon_accents.insert(2, Some(rgb(0x5151ec)));
        st.icon_accents.insert(3, None);
        st.cfg.bar.icon_style = IconStyle::Wallpaper;
        let red = get(&st, 1);
        assert!(Rc::ptr_eq(&red, &get(&st, 1)));
        assert_ne!(red.bgra, get(&st, 2).bgra);
        assert!(red.bgra[18] > red.bgra[16]);
        let blue = get(&st, 2);
        st.engine_accents.insert(1, Some(rgb(0x5151ec)));
        assert!(Rc::ptr_eq(&get(&st, 1), &blue));
        st.engine_accents.insert(1, None);
        assert_eq!(get(&st, 1).bgra, get(&st, 3).bgra);
        st.cfg.bar.wallpaper_engine = false;
        assert!(Rc::ptr_eq(&get(&st, 1), &red));
        st.cfg.bar.wallpaper_engine = true;
        st.engine_accents.clear();
        assert!(Rc::ptr_eq(&get(&st, 1), &red));
        st.icon_accents.insert(1, Some(rgb(0x5151ec)));
        assert_eq!(get(&st, 1).bgra, get(&st, 2).bgra);
        let grey = get(&st, 3);
        st.cfg.bar.icon_style = IconStyle::Smooth;
        assert_eq!(get(&st, 1).bgra, grey.bgra);
        assert!(Rc::ptr_eq(&st.icon("custom.png").unwrap(), &original));
        let replacement = Bitmap::new(1, 1, vec![255; 4]);
        st.icons.borrow_mut().insert("custom.png".into(), Some(replacement.clone()));
        assert_eq!(get(&st, 1).w, 1);
        st.cfg.bar.icon_style = IconStyle::Original;
        assert!(Rc::ptr_eq(&get(&st, 1), &replacement));
    }

    #[test]
    fn opacity_changes_the_sprite_without_repainting_its_source() {
        let look = SystemLook { dark: true, transparency: true, animations: true, h24: true, language: Lang::Ru, accent: None };
        let mut st = State::new(Config::default(), look);
        let original = example();
        st.cfg.bar.icons.insert("app".into(), "custom.png".into());
        st.icons.borrow_mut().insert("custom.png".into(), Some(original.clone()));
        for style in IconStyle::ALL.iter().copied() {
            st.cfg.bar.icon_style = style;
            st.cfg.bar.icon_opacity = 1.0;
            let full = app_icon(&st, 1, "app", "App");
            let fallback = app_icon(&st, 1, "missing", "App");
            let Drawn::Icon(ref source, 1.0) = full else { panic!("missing icon") };
            for opacity in [0.0, 0.37] {
                st.cfg.bar.icon_opacity = opacity;
                let picture = app_icon(&st, 1, "app", "App");
                let letter = app_icon(&st, 1, "missing", "App");
                assert!(picture != full && letter != fallback);
                assert!(matches!(picture, Drawn::Icon(pic, a) if Rc::ptr_eq(&pic, source) && a == opacity));
                assert!(matches!(letter, Drawn::Letter(_, _, a) if a == opacity));
            }
        }
        assert!(Rc::ptr_eq(&st.icon("custom.png").unwrap(), &original));
    }

    #[test]
    fn cached_variants_are_bounded_and_do_not_hold_source_pixels() {
        let cache = Cache::default();
        let source = example();
        for i in 0..200 {
            cache.get(&source, Tone { dark: true, hue: Some(rgb(0x776600 + i)) });
        }
        assert_eq!(cache.0.borrow().len(), Cache::CAPACITY);
        assert_eq!(Rc::strong_count(&source), 1);
        drop(source);
        cache.get(&example(), Tone { dark: true, hue: None });
        assert_eq!(cache.0.borrow().len(), 1);
    }
}
