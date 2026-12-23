//! Small pieces that several views share.

use egui::{Color32, Key, Modifiers, Response, Ui};
use gallica_core::format;
use rust_i18n::t;

use crate::gallery::SMALL;
use crate::theme::{self, Tone};

/// Asks a question over the rest. Returns the answer once there is one.
/// Escape says no; Enter says yes, unless `deletes`: what does not come back
/// takes a click.
pub fn confirm(ctx: &egui::Context, id: &str, question: &str, deletes: bool) -> Option<bool> {
    let mut answer = None;
    // Unless the key is for a field, or for a button chosen with Tab.
    if ctx.memory(|m| m.focused().is_none()) {
        let pressed = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        if pressed(Key::Escape) {
            answer = Some(false);
        } else if !deletes && pressed(Key::Enter) {
            answer = Some(true);
        }
    }
    egui::Window::new(t!("Confirm"))
        .id(egui::Id::unique(id))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.label(question);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(t!("Yes")).clicked() {
                    answer = Some(true);
                }
                if ui.button(t!("No")).clicked() {
                    answer = Some(false);
                }
            });
        });
    answer
}

/// Another page of results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// The one before.
    Previous,
    /// The one after.
    Next,
}

/// Which results are shown, of how many, with buttons for the others that
/// there are.
pub fn pager(
    ui: &mut Ui,
    total: u64,
    (first, last): (u64, u64),
    previous: bool,
    next: bool,
) -> Option<Turn> {
    ui.label(t!(
        "%{count} results, %{first}–%{last}",
        count = format::count(total),
        first = first,
        last = last
    ));
    let mut turn = None;
    let button = egui::Button::new(t!("◀ Previous"));
    if ui.add_enabled(previous, button).clicked() {
        turn = Some(Turn::Previous);
    }
    let button = egui::Button::new(t!("Next ▶"));
    if ui.add_enabled(next, button).clicked() {
        turn = Some(Turn::Next);
    }
    turn
}

/// A field of one line. Returns it, and whether Enter was pressed in it.
pub fn entry(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> (Response, bool) {
    let field = egui::TextEdit::singleline(text).hint_text(hint);
    let field = ui.add(field.desired_width(width));
    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    (field, entered)
}

/// The width that is left to a field when these buttons are beside it: their
/// texts have another length in every language.
pub fn width_beside(ui: &Ui, buttons: &[&str]) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let spacing = ui.spacing();
    let around = 2.0 * spacing.button_padding.x + spacing.item_spacing.x + 2.0;
    let texts = buttons.iter().map(|text| {
        let text = ui.fonts_mut(|f| f.layout_no_wrap((*text).into(), font.clone(), Color32::BLACK));
        text.size().x + around
    });
    let buttons: f32 = texts.sum();
    (ui.available_width() - buttons).max(200.0)
}

/// A row of the list at the left of a view: a name, and smaller details
/// under it.
pub fn side_row(ui: &mut Ui, name: &str, details: &str, selected: bool) -> Response {
    let style = ui.style();
    let visuals = &style.visuals;
    let (color, weak) = if selected {
        let color = visuals.selection.stroke.color;
        (color, color)
    } else {
        (visuals.text_color(), visuals.weak_text_color())
    };
    let plain = egui::TextFormat::simple(egui::TextStyle::Body.resolve(style), color);
    let small = egui::FontId::proportional(SMALL);
    let weak = egui::TextFormat::simple(small, weak);
    let mut lines = egui::text::LayoutJob::default();
    lines.append(name, 0.0, plain);
    lines.append(&format!("\n{details}"), 0.0, weak);
    let button = egui::Button::selectable(selected, lines).wrap();
    let layout = egui::Layout::top_down_justified(egui::Align::Min);
    ui.with_layout(layout, |ui| ui.add(button)).inner
}

/// How far something is, with `text` over it if it is not empty. In a
/// selected row it takes the colour of the texts, to stand out of it.
pub fn progress(
    ui: &mut Ui,
    fraction: f32,
    width: f32,
    tone: Option<Tone>,
    text: &str,
) -> Response {
    let height = if text.is_empty() { 10.0 } else { 22.0 };
    let size = egui::vec2(width, height);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let fraction = fraction.clamp(0.0, 1.0);
    response.widget_info(|| {
        let percent = format!("{:.0} %", fraction * 100.0);
        let label = if text.is_empty() { &percent } else { text };
        egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, label)
    });
    let palette = theme::palette(ui);
    let (track, bar) = match ui.visuals().override_text_color {
        Some(text) => (Color32::from_black_alpha(100), text),
        None => (palette.track, tone.map_or(palette.bar, |tone| tone.of(ui))),
    };
    let mut done = rect;
    done.set_width(rect.width() * fraction);
    let mut left = rect;
    left.min.x = done.max.x;
    let radius = height / 2.0;
    ui.painter().rect_filled(rect, radius, track);
    // Cut and not narrowed, which would change its shape when it is short.
    let painter = ui.painter_at(rect);
    painter
        .with_clip_rect(done.intersect(ui.clip_rect()))
        .rect_filled(rect, radius, bar);
    if !text.is_empty() {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let at = rect.left_center() + egui::vec2(10.0, 0.0);
        for (part, color) in [(done, palette.on_bar), (left, ui.visuals().text_color())] {
            painter.with_clip_rect(part.intersect(ui.clip_rect())).text(
                at,
                egui::Align2::LEFT_CENTER,
                text,
                font.clone(),
                color,
            );
        }
    }
    response
}
