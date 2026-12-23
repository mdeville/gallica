//! Small pieces that several views share.

use egui::{Key, Modifiers, Ui};
use gallica_core::format;
use rust_i18n::t;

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
