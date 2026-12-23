//! How the application looks: Nord when dark, and a reading room, paper and
//! binding red, when light.

use egui::style::ScrollStyle;
use egui::{Color32, CornerRadius, FontFamily, Shadow, Stroke, Ui, Visuals};

/// The colours of a mode.
pub struct Palette {
    /// Behind everything.
    panel: Color32,
    /// Behind windows and menus.
    window: Color32,
    /// In the fields.
    field: Color32,
    /// Every other row of a table.
    stripe: Color32,
    text: Color32,
    weak: Color32,
    button: Color32,
    hovered: Color32,
    pressed: Color32,
    /// Around the buttons and the fields.
    edge: Color32,
    /// Between the panels.
    line: Color32,
    /// What is selected, and the text on it.
    selected: Color32,
    on_selected: Color32,
    link: Color32,
    /// The part of a progress bar that is left.
    pub track: Color32,
    /// The part that is done, when it has no [`Tone`].
    pub bar: Color32,
    /// Text over the part that is done.
    pub on_bar: Color32,
    /// Around the image of a page.
    pub backdrop: Color32,
    good: Color32,
    care: Color32,
    bad: Color32,
    known: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// <https://www.nordtheme.com>, with some colours changed to be readable.
const NORD: Palette = Palette {
    panel: rgb(0x2e3440),
    window: rgb(0x3b4252),
    field: rgb(0x272c36),
    stripe: rgb(0x333a47),
    text: rgb(0xe5e9f0),
    weak: rgb(0xb4bdcc),
    button: rgb(0x434c5e),
    hovered: rgb(0x4c566a),
    pressed: rgb(0x5a657c),
    edge: rgb(0x5a657c),
    line: rgb(0x434c5e),
    selected: rgb(0x476a94),
    on_selected: rgb(0xeceff4),
    link: rgb(0x88c0d0),
    track: rgb(0x22262f),
    bar: rgb(0x81a1c1),
    on_bar: rgb(0x242933),
    backdrop: rgb(0x242933),
    good: rgb(0xa3be8c),
    care: rgb(0xebcb8b),
    bad: rgb(0xe59aa1),
    known: rgb(0x8fb4dc),
};

const READING_ROOM: Palette = Palette {
    panel: rgb(0xf6f0e2),
    window: rgb(0xfcf8ee),
    field: rgb(0xfffdf6),
    stripe: rgb(0xefe7d5),
    text: rgb(0x33291e),
    weak: rgb(0x6b5d4a),
    button: rgb(0xe9dec8),
    hovered: rgb(0xdfd1b5),
    pressed: rgb(0xd2c19f),
    edge: rgb(0xbfae8b),
    line: rgb(0xd6c8ab),
    selected: rgb(0x8a3b2a),
    on_selected: rgb(0xfff8ea),
    link: rgb(0x8a3b2a),
    track: rgb(0xdccfb4),
    bar: rgb(0x8a3b2a),
    on_bar: rgb(0xfff8ea),
    backdrop: rgb(0xe0d5bd),
    good: rgb(0x2f6426),
    care: rgb(0x7a4b00),
    bad: rgb(0xa81f1f),
    known: rgb(0x2a5a8a),
};

/// The palette in use.
pub fn palette(ui: &Ui) -> &'static Palette {
    if ui.visuals().dark_mode {
        &NORD
    } else {
        &READING_ROOM
    }
}

/// What the colour of a text or of a bar says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Done, complete, running.
    Good,
    /// Under way, incomplete, paused, a warning.
    Care,
    /// Failed, an error, missing.
    Bad,
    /// On disk already.
    Known,
    /// Nothing yet.
    Quiet,
}

impl Tone {
    /// Its colour; in a selected row, the one of the other texts, since no
    /// other can be read there.
    pub fn of(self, ui: &Ui) -> Color32 {
        let row = ui.visuals().override_text_color;
        row.unwrap_or_else(|| self.from(palette(ui)))
    }

    fn from(self, palette: &Palette) -> Color32 {
        match self {
            Tone::Good => palette.good,
            Tone::Care => palette.care,
            Tone::Bad => palette.bad,
            Tone::Known => palette.known,
            Tone::Quiet => palette.weak,
        }
    }
}

/// Gives both modes their look.
pub fn install(ctx: &egui::Context) {
    for (theme, palette) in [
        (egui::Theme::Dark, &NORD),
        (egui::Theme::Light, &READING_ROOM),
    ] {
        ctx.style_mut_of(theme, |style| {
            style.visuals = visuals(theme, palette);
            for (kind, font) in &mut style.text_styles {
                font.size = match kind {
                    egui::TextStyle::Heading => 19.0,
                    egui::TextStyle::Small => 11.5,
                    egui::TextStyle::Monospace => 13.0,
                    _ => 14.5,
                };
                if *kind != egui::TextStyle::Monospace {
                    font.family = FontFamily::Proportional;
                }
            }
            let spacing = &mut style.spacing;
            spacing.button_padding = egui::vec2(9.0, 3.0);
            spacing.item_spacing = egui::vec2(8.0, 5.0);
            spacing.interact_size.y = 24.0;
            // Beside what scrolls and not over it.
            spacing.scroll = ScrollStyle {
                foreground_color: false,
                bar_width: 8.0,
                ..ScrollStyle::solid()
            };
        });
    }
}

fn visuals(theme: egui::Theme, p: &Palette) -> Visuals {
    let mut v = theme.default_visuals();
    let shadow = |y, blur, alpha| Shadow {
        offset: [0, y],
        blur,
        spread: 0,
        color: Color32::from_black_alpha(alpha),
    };
    v.panel_fill = p.panel;
    v.window_fill = p.window;
    v.extreme_bg_color = p.field;
    v.text_edit_bg_color = Some(p.field);
    v.faint_bg_color = p.stripe;
    v.weak_text_color = Some(p.weak);
    v.hyperlink_color = p.link;
    v.warn_fg_color = p.care;
    v.error_fg_color = p.bad;
    v.window_stroke = Stroke::new(1.0, p.line);
    v.window_corner_radius = CornerRadius::same(7);
    v.menu_corner_radius = CornerRadius::same(5);
    v.window_shadow = shadow(6, 24, 70);
    v.popup_shadow = shadow(3, 12, 60);
    v.selection.bg_fill = p.selected;
    v.selection.stroke = Stroke::new(1.0, p.on_selected);
    let widgets = &mut v.widgets;
    // `small` is for the checkboxes and the scroll bars, `fill` for buttons.
    for (state, fill, small, edge) in [
        (&mut widgets.noninteractive, p.panel, p.panel, p.line),
        (&mut widgets.inactive, p.button, p.pressed, p.edge),
        (&mut widgets.hovered, p.hovered, p.edge, p.edge),
        (&mut widgets.active, p.pressed, p.edge, p.edge),
        (&mut widgets.open, p.hovered, p.edge, p.edge),
    ] {
        state.bg_fill = small;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, edge);
        state.fg_stroke = Stroke::new(1.0, p.text);
        state.corner_radius = CornerRadius::same(5);
        state.expansion = 0.0;
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How well two colours can be told apart, as WCAG 2 counts it: 4.5 for
    /// a text, 3 for a shape.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let light = |c: Color32| {
            let c = egui::Rgba::from(c);
            0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b() + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn everything_can_be_read() {
        for (mode, p) in [("dark", &NORD), ("light", &READING_ROOM)] {
            let tones = [Tone::Good, Tone::Care, Tone::Bad, Tone::Known, Tone::Quiet]
                .map(|tone| tone.from(p));
            let mut texts = vec![
                ("selected", p.on_selected, p.selected),
                ("button", p.text, p.pressed),
                ("bar", p.on_bar, p.bar),
                ("left", p.text, p.track),
                ("image", p.care, p.backdrop),
            ];
            let mut shapes = vec![
                ("bar", p.bar, p.track),
                ("bar selected", p.on_selected, p.selected),
            ];
            for tone in tones {
                for behind in [p.panel, p.stripe, p.window, p.field] {
                    texts.push(("tone", tone, behind));
                }
            }
            for tone in &tones[..3] {
                texts.push(("tone of a bar", p.on_bar, *tone));
                shapes.push(("tone of a bar", *tone, p.track));
            }
            for (pairs, least) in [(texts, 4.5), (shapes, 3.0)] {
                for (what, a, b) in pairs {
                    let found = contrast(a, b);
                    assert!(found >= least, "{mode}, {what}: {a:?} on {b:?}, {found:.2}");
                }
            }
        }
    }
}
