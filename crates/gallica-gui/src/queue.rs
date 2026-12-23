//! The items of the plan: which to download, and how far each is.

use std::collections::BTreeSet;

use egui::{Modifiers, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use gallica_core::{Action, ItemId, ItemStatus, Plan, layout};
use rust_i18n::t;

use crate::app::GuiApp;
use crate::panels::{BLUE, GREEN, RED, YELLOW};
use crate::thumbs::{self, Thumbnail};
use crate::{library, menu};

/// The rows selected.
#[derive(Debug, Default)]
pub struct Selection {
    rows: BTreeSet<ItemId>,
    /// Where a selection with Shift starts.
    anchor: Option<ItemId>,
    /// The one clicked last, whose images are shown.
    current: Option<ItemId>,
}

impl Selection {
    /// Forgets everything: the rows are others.
    pub fn clear(&mut self) {
        *self = Selection::default();
    }

    /// A click: alone, with Shift up to there, with Ctrl one more or less.
    fn click(&mut self, row: ItemId, modifiers: Modifiers) {
        self.current = Some(row);
        match self.anchor.filter(|_| modifiers.shift) {
            Some(anchor) => {
                if !modifiers.command {
                    self.rows.clear();
                }
                self.rows.extend(anchor.min(row)..=anchor.max(row));
            }
            None => {
                self.anchor = Some(row);
                if !modifiers.command {
                    self.rows = [row].into();
                } else if !self.rows.remove(&row) {
                    self.rows.insert(row);
                }
            }
        }
    }

    /// What an action on a row is about: the selection if it is in it, else
    /// the row alone.
    fn around(&self, row: ItemId) -> Vec<ItemId> {
        if self.rows.contains(&row) {
            self.rows.iter().copied().collect()
        } else {
            vec![row]
        }
    }
}

/// The queue.
pub fn queue_panel(app: &mut GuiApp, ui: &mut Ui) {
    egui::CentralPanel::default().show(ui, |ui| {
        let Some(plan) = app.core.state.plan.clone() else {
            ui.heading(t!("Queue"));
            ui.label(RichText::new(t!("The plan appears here once a target is resolved.")).weak());
            return;
        };
        let left_out = plan
            .items
            .iter()
            .filter(|item| app.core.state.is_left_out(item))
            .count();
        ui.horizontal(|ui| {
            ui.heading(t!("Queue (%{count} items)", count = plan.items.len()));
            if left_out > 0 {
                ui.label(RichText::new(t!("%{count} left out", count = left_out)).weak());
            }
        });
        let table_height = ui.available_height() * 0.7;
        let mut actions = vec![];
        egui::ScrollArea::horizontal()
            .id_salt("queue")
            .max_height(table_height)
            .show(ui, |ui| table(app, ui, &plan, left_out, &mut actions));
        for action in actions {
            app.dispatch(action);
        }
        ui.separator();
        if let Some(i) = app.gui.selection.current
            && let (Some(item), Some(st)) = (plan.items.get(i), app.core.state.run.items.get(i))
        {
            let done = is_there(st.status);
            ui.horizontal(|ui| {
                ui.strong(item.ark.name());
                ui.label(&item.label);
                if let Some(e) = &st.error {
                    ui.colored_label(RED, e);
                }
            });
            if done {
                thumbnails(app, ui, &plan, i);
            }
        }
    });
}

/// `true` when the images of an item are on disk.
fn is_there(status: ItemStatus) -> bool {
    matches!(status, ItemStatus::Done | ItemStatus::Skipped)
}

fn table(app: &mut GuiApp, ui: &mut Ui, plan: &Plan, left_out: usize, actions: &mut Vec<Action>) {
    let row_height = 20.0;
    // Otherwise clicks on the text select it and not the row.
    ui.style_mut().interaction.selectable_labels = false;
    let modifiers = ui.input(|i| i.modifiers);
    let everything = || (0..plan.items.len()).collect::<Vec<_>>();
    if ui.memory(|m| m.focused().is_none())
        && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, egui::Key::A))
    {
        app.gui.selection.rows = everything().into_iter().collect();
    }
    TableBuilder::new(ui)
        .striped(true)
        .sense(egui::Sense::click())
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(20.0))
        .column(Column::exact(90.0))
        .column(Column::exact(120.0))
        .column(Column::exact(70.0))
        .column(Column::exact(80.0))
        .column(Column::remainder().at_least(120.0))
        .header(row_height, |mut header| {
            header.col(|ui| {
                let mut all = left_out == 0;
                let some = left_out > 0 && left_out < plan.items.len();
                let checkbox = ui
                    .add(egui::Checkbox::without_text(&mut all).indeterminate(some))
                    .on_hover_text(t!("Download everything, or nothing"));
                if checkbox.changed() {
                    actions.push(Action::LeaveOut {
                        items: everything(),
                        out: !all,
                    });
                }
            });
            for h in [
                t!("date"),
                "ark".into(),
                t!("views"),
                t!("state"),
                t!("progress"),
            ] {
                header.col(|ui| {
                    ui.strong(h);
                });
            }
        })
        .body(|body| {
            body.rows(row_height, plan.items.len(), |mut row| {
                let i = row.index();
                let item = &plan.items[i];
                let state = &app.core.state;
                let st = state.run.items.get(i).cloned().unwrap_or_default();
                let out = state.is_left_out(item);
                row.set_selected(app.gui.selection.rows.contains(&i));
                let total = st.total_views.or(item.views);
                row.col(|ui| {
                    let mut wanted = !out;
                    let checkbox = egui::Checkbox::without_text(&mut wanted);
                    let enabled = st.status != ItemStatus::Fetching;
                    if ui.add_enabled(enabled, checkbox).changed() {
                        actions.push(Action::LeaveOut {
                            items: app.gui.selection.around(i),
                            out: !wanted,
                        });
                    }
                });
                row.col(|ui| {
                    ui.label(
                        item.date
                            .map(|d| d.to_string())
                            .or_else(|| item.year.map(|y| y.to_string()))
                            .unwrap_or_default(),
                    );
                });
                row.col(|ui| {
                    ui.label(item.ark.name());
                });
                row.col(|ui| {
                    ui.label(match total {
                        Some(t) => format!("{}/{}", st.done_views, t),
                        None => String::new(),
                    });
                });
                row.col(|ui| {
                    let color = match st.status {
                        ItemStatus::Pending => ui.visuals().weak_text_color(),
                        ItemStatus::Fetching => YELLOW,
                        ItemStatus::Done => GREEN,
                        ItemStatus::Skipped => BLUE,
                        ItemStatus::Failed => RED,
                    };
                    ui.colored_label(color, state.status_label(item));
                });
                row.col(|ui| {
                    if let Some(t) = total.filter(|t| *t > 0) {
                        ui.add(
                            egui::ProgressBar::new(st.done_views as f32 / t as f32)
                                .desired_width(ui.available_width().max(60.0)),
                        );
                    }
                });
                let response = row.response();
                if response.clicked() {
                    app.gui.selection.click(i, modifiers);
                }
                if response.secondary_clicked() && !app.gui.selection.rows.contains(&i) {
                    app.gui.selection.click(i, Modifiers::NONE);
                }
                response.context_menu(|ui| item_menu(app, ui, plan, i, actions));
            });
        });
}

/// What can be done to the items selected, from the row `at`.
fn item_menu(app: &mut GuiApp, ui: &mut Ui, plan: &Plan, at: ItemId, actions: &mut Vec<Action>) {
    let items = app.gui.selection.around(at);
    let (out, wanted): (Vec<ItemId>, Vec<ItemId>) = items.iter().partition(|i| {
        let item = plan.items.get(**i);
        item.is_some_and(|item| app.core.state.is_left_out(item))
    });
    for (items, leave) in [(wanted, true), (out, false)] {
        let count = items.len();
        let label = if leave {
            t!("Skip, do not download (%{count})", count = count)
        } else {
            t!("Download (%{count})", count = count)
        };
        if count > 0 && ui.button(label).clicked() {
            actions.push(Action::LeaveOut { items, out: leave });
        }
    }
    ui.separator();
    if let ([_], Some(item)) = (&*items, plan.items.get(at)) {
        let status = app.core.state.run.items.get(at).map(|it| it.status);
        let there = status.is_some_and(is_there);
        let button = egui::Button::new(t!("Open in the library"));
        if ui.add_enabled(there, button).clicked() {
            library::open_page(app, item.ark.clone(), 1);
        }
        let dir = item_dir(app, plan, at).filter(|dir| dir.is_dir());
        let button = egui::Button::new(t!("Open the folder"));
        if ui.add_enabled(dir.is_some(), button).clicked()
            && let Some(dir) = dir
        {
            menu::open_folder(&dir);
        }
    }
    let arks: Vec<_> = items
        .iter()
        .filter_map(|i| Some(&plan.items.get(*i)?.ark))
        .collect();
    menu::links(ui, &arks);
}

/// The folder of an item.
fn item_dir(app: &GuiApp, plan: &Plan, index: ItemId) -> Option<std::path::PathBuf> {
    let state = &app.core.state;
    let resolved = state.target.resolved.as_ref()?;
    let target_dir = layout::target_dir(&state.settings.output_dir, resolved);
    Some(layout::item_dir(
        &target_dir,
        resolved,
        plan.items.get(index)?,
    ))
}

/// The images of an item. A click opens one in the library.
fn thumbnails(app: &mut GuiApp, ui: &mut Ui, plan: &Plan, index: ItemId) {
    let Some(dir) = item_dir(app, plan, index) else {
        return;
    };
    let item = &plan.items[index];
    let variant = app.core.state.settings.image_variant();
    let total = app.core.state.run.items[index]
        .total_views
        .or(item.views)
        .unwrap_or(0)
        .min(40);
    let ctx = ui.ctx().clone();
    app.gui.thumbnails.poll(&ctx);
    let mut open = None;
    egui::ScrollArea::horizontal()
        .id_salt("thumbs")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for view in 1..=total {
                    let path = dir.join(layout::view_file_name(&variant, view));
                    match app.gui.thumbnails.get(&ctx, &app.handle, &path) {
                        Thumbnail::Ready(texture) => {
                            let image = egui::Image::new(&texture)
                                .fit_to_exact_size(thumbs::SIZE)
                                .alt_text(format!("f{view}"))
                                .sense(egui::Sense::click());
                            let image = ui
                                .add(image)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(t!("f%{view}: open in the library", view = view));
                            if image.clicked() {
                                open = Some(view);
                            }
                        }
                        Thumbnail::Loading => {
                            ui.add_sized(thumbs::SIZE, egui::Spinner::new());
                        }
                        Thumbnail::Missing => {}
                    }
                }
            });
        });
    if let Some(view) = open {
        library::open_page(app, item.ark.clone(), view);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(selection: &Selection) -> Vec<ItemId> {
        selection.rows.iter().copied().collect()
    }

    #[test]
    fn selects_rows() {
        let mut s = Selection::default();
        s.click(2, Modifiers::SHIFT);
        assert_eq!(rows(&s), [2], "nothing to start from");
        s.click(5, Modifiers::SHIFT);
        assert_eq!(rows(&s), [2, 3, 4, 5]);
        s.click(1, Modifiers::SHIFT);
        assert_eq!(rows(&s), [1, 2], "from the same row");
        s.click(7, Modifiers::COMMAND);
        s.click(1, Modifiers::COMMAND);
        assert_eq!(rows(&s), [2, 7]);
        assert_eq!(s.around(7), [2, 7]);
        assert_eq!(s.around(4), [4]);
        s.click(3, Modifiers::NONE);
        assert_eq!(rows(&s), [3]);
    }
}
