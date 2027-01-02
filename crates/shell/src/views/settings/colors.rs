//! The switches and the preview use the current palette. The reset action is
//! always readable, including when a user makes the foreground transparent.
use super::{List, ROW_RADIUS};
use crate::state::{Act, Field, Slide};
use crate::ui::{Kind, Role, Ui};
use smooth_core::color::{rgb, Color};
use smooth_core::i18n::tr;
use smooth_core::{rect, Rect};

fn roles() -> [(&'static str, &'static str); 18] {
    [
        ("accent", tr("Accent colour")),
        ("on_accent", tr("On accent")),
        ("rim", tr("Glass border")),
        ("tint_top", tr("Glass top")),
        ("tint_bottom", tr("Glass bottom")),
        ("solid", tr("Solid background")),
        ("text", tr("Main text")),
        ("dim", tr("Secondary text")),
        ("faint", tr("Hints")),
        ("card", tr("Cards")),
        ("track", tr("Buttons and sliders")),
        ("well", tr("Input fields")),
        ("raised", tr("Selection")),
        ("glow", tr("Hover")),
        ("line", tr("Dividers")),
        ("good", tr("Success")),
        ("warn", tr("Warning")),
        ("bad", tr("Error")),
    ]
}

/// Show both alpha and hue against a neutral checkerboard.
fn swatch(ui: &Ui, r: Rect, color: Color) {
    let radius = r.h * 0.26;
    ui.p.fill(r, radius, rgb(0x9ca1aa));
    for (x, y) in [(0.0, 0.0), (0.5, 0.5)] {
        let q = rect(r.x + r.w * x, r.y + r.h * y, r.w * 0.5, r.h * 0.5);
        ui.p.fill(q, radius * 0.6, rgb(0xe4e6eb));
    }
    ui.p.fill(r, radius, color);
    ui.p.stroke(r, radius, 1.0, Color::WHITE.alpha(0.23));
}

pub(super) fn editor(l: &mut List) {
    let st = l.ui.st;
    let look = &st.cfg.look;
    let enabled = look.wallpaper_engine;
    let description = if !enabled {
        tr("Match the whole interface to the wallpaper")
    } else if st.engine_accents.contains_key(&st.main) {
        tr("Colour from the Wallpaper Engine preview")
    } else {
        tr("Using the Windows wallpaper")
    };
    let from = l.ui.out.spots.len();
    l.toggle(tr("Wallpaper Engine colours"), description, enabled, |c| c.look.wallpaper_engine ^= true);
    if let Some(spot) = l.ui.out.spots.get_mut(from) {
        spot.detail = description.into();
    }

    let mut head = l.a.cut_top(42.0).inset(3.0, 0.0);
    let mut grid = l.a.cut_top(6.0 * 35.0);
    l.a.cut_top(9.0);
    let card = l.a.cut_top(194.0);
    if l.dry {
        return;
    }
    let ui = &mut l.ui;
    let c = ui.c;
    let roles = roles();
    let reset = tr("Reset all");
    let reset_width = ui.p.measure(reset, 12.0, 600) + 24.0;
    let button = head.cut_right(reset_width).center(reset_width, 28.0);
    let saved = !look.colors.is_empty();
    if saved {
        let (bg, fg) = if c.dark { (rgb(0x41444e), Color::WHITE) } else { (rgb(0xe1e5eb), rgb(0x20232b)) };
        ui.material(button, 10.0, bg);
        ui.center(reset, button, 12.0, 600, fg);
    } else {
        ui.center(reset, button, 12.0, 600, c.faint);
    }
    ui.spot(button, reset, 10.0, Act::ResetPalette);
    ui.text(tr("Choose an interface element"), head, 12.5, 600, c.dim);

    let width = (grid.w - 12.0) / 3.0;
    let mut name = "";
    for row in roles.chunks(3) {
        let q = grid.cut_top(35.0);
        for (i, &(key, label)) in row.iter().enumerate() {
            let r = rect(q.x + (width + 6.0) * i as f32, q.y + 1.5, width, 32.0);
            let selected = st.color_key == key;
            if selected {
                name = label;
            }
            let col = st.pal.get(key).unwrap_or(c.accent);
            ui.material(r, 10.0, if selected { c.raised } else { c.card });
            if selected {
                ui.p.stroke(r, 10.0, 1.5, c.accent);
            }
            swatch(ui, rect(r.x + 9.0, r.cy() - 9.0, 18.0, 18.0), col);
            let label_area = rect(r.x + 36.0, r.y, r.w - 53.0, r.h);
            ui.text(label, label_area, 12.0, if selected { 600 } else { 400 }, c.text);
            if look.colors.contains_key(key) {
                ui.p.circle(r.right() - 10.0, r.cy(), 2.6, c.accent);
            }
            let spot = ui.spot(r, label, 10.0, Act::SelectColor(key));
            spot.role = Role::Radio(selected);
            spot.detail = col.hex_rgba();
        }
    }

    let col = st.selected_color();
    ui.material(card, ROW_RADIUS, c.card);
    let mut body = card.inset(16.0, 9.0);
    let mut header = body.cut_top(42.0);
    swatch(ui, header.cut_left(32.0).center(30.0, 30.0), col);
    header.cut_left(10.0);
    let reset = tr("Reset colour");
    let width = ui.p.measure(reset, 12.5, 600) + 32.0;
    ui.button(header.cut_right(width).center(width, 32.0), None, reset, Kind::Normal, Act::ResetColor);
    header.cut_right(10.0);
    let hex = header.cut_right(132.0).center(132.0, 32.0);
    ui.field(hex, Field::Hex, "HEX", None, 13.0);
    if st.field == Some(Field::Hex) && Color::parse_rgba(st.draft(Field::Hex)).is_none() {
        ui.p.stroke(hex, 14.0, 1.0, c.bad);
    }
    ui.center("HEX", header.cut_right(40.0), 11.5, 600, c.dim);
    ui.text(name, header, 14.0, 600, c.text);
    body.cut_top(5.0);
    let channels = [(tr("Red"), col.r), (tr("Green"), col.g), (tr("Blue"), col.b), (tr("Opacity"), col.a)];
    for (index, (label, value)) in channels.into_iter().enumerate() {
        let mut line = body.cut_top(32.0);
        ui.text(label, line.cut_left(133.0), 12.5, 400, c.dim);
        let number = if index == 3 { format!("{:.0}%", 100.0 * value) } else { format!("{:.0}", 255.0 * value) };
        ui.right(&number, line.cut_right(52.0), 12.5, 600, c.text);
        let channel = |v| match index {
            0 => Color { r: v, ..col.alpha(1.0) },
            1 => Color { g: v, ..col.alpha(1.0) },
            2 => Color { b: v, ..col.alpha(1.0) },
            _ => col.alpha(v),
        };
        let track = line.center(line.w, 10.0);
        ui.material(track, 5.0, c.track);
        ui.p.fill_gradient(track, 5.0, &[(0.0, channel(0.0)), (1.0, channel(1.0))], true);
        ui.p.stroke(track, 5.0, 1.0, Color::WHITE.alpha(0.14));
        let x = line.x + line.w * value;
        ui.p.circle(x, line.cy(), 8.0, Color::BLACK.alpha(0.34));
        ui.p.circle(x, line.cy(), 7.0, Color::WHITE);
        ui.p.circle(x, line.cy(), 4.3, col.alpha(1.0));
        let spot = ui.spot(line.center(line.w, 26.0), label, 8.0, Act::Slide(Slide::Channel(index)));
        spot.role = Role::Slider;
        spot.glow = None;
        spot.value = value;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn editor_covers_every_palette_role_once() {
        let mut keys = super::roles().map(|(key, _)| key);
        let mut palette = smooth_core::color::Palette::KEYS;
        keys.sort_unstable();
        palette.sort_unstable();
        assert_eq!(keys, palette);
    }
}
