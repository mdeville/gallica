//! The items of the plan: which to download, and how far each is.

use egui::{RichText, Ui};
use egui_extras::Column;
use gallica_core::gallica::Ark;
use gallica_core::{Action, ItemId, ItemState, ItemStatus, Plan, PlanItem, layout};
use rust_i18n::t;

use crate::app::GuiApp;
use crate::gallery::{Gallery, Page};
use crate::list::{List, Tick};
use crate::panels::{BLUE, GREEN, RED, YELLOW};
use crate::{library, menu};

/// The queue.
pub fn queue_panel(app: &mut GuiApp, ui: &mut Ui) {
    let Some(plan) = app.core.state.plan.clone() else {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading(t!("Queue"));
            ui.label(RichText::new(t!("The plan appears here once a target is resolved.")).weak());
        });
        return;
    };
    item_panel(app, ui, &plan);
    egui::CentralPanel::default().show(ui, |ui| {
        let state = &app.core.state;
        let left_out = plan.items.iter().filter(|item| state.is_left_out(item));
        let left_out = left_out.count();
        ui.horizontal(|ui| {
            ui.heading(t!("Queue (%{count} items)", count = plan.items.len()));
            if left_out > 0 {
                ui.label(RichText::new(t!("%{count} left out", count = left_out)).weak());
            }
            let present = state.present_count();
            if present > 0 {
                let present = t!("%{count} already downloaded", count = present);
                ui.label(RichText::new(present).weak());
            }
        });
        egui::ScrollArea::horizontal()
            .id_salt("queue")
            .show(ui, |ui| table(app, ui, &plan));
    });
}

/// The item clicked last, with its pages once they are on disk. A click
/// opens one in the library.
fn item_panel(app: &mut GuiApp, ui: &mut Ui, plan: &Plan) {
    let state = &app.core.state;
    let Some(index) = app.gui.selection.current().copied() else {
        return;
    };
    let (Some(item), Some(st)) = (plan.items.get(index), state.run.items.get(index)) else {
        return;
    };
    let title = |ui: &mut Ui| {
        ui.horizontal(|ui| {
            ui.strong(item.ark.name());
            ui.label(&item.label);
            if let Some(e) = &st.error {
                ui.colored_label(RED, e);
            }
        });
    };
    let dir = item_dir(app, plan, index).filter(|_| is_there(st.status));
    let Some(dir) = dir else {
        egui::Panel::bottom("item").show(ui, title);
        return;
    };
    let total = st.total_views.or(item.views).unwrap_or(0);
    let variant = state.settings.image_variant();
    let gallery = Gallery {
        thumbnails: &mut app.gui.thumbnails,
        handle: &app.handle,
    };
    let page = |i: usize| {
        let view = i as u32 + 1;
        Page {
            image: Some(dir.join(layout::view_file_name(&variant, view))),
            label: format!("f{view}"),
        }
    };
    let panel = egui::Panel::bottom("item pages")
        .resizable(true)
        .default_size(240.0)
        .min_size(120.0);
    let clicked = panel.show(ui, |ui| {
        title(ui);
        gallery.show(ui, total as usize, page)
    });
    if let Some(i) = clicked.inner {
        library::open_page(app, item.ark.clone(), i as u32 + 1);
    }
}

/// `true` when the images of an item are on disk.
fn is_there(status: ItemStatus) -> bool {
    matches!(status, ItemStatus::Done | ItemStatus::Skipped)
}

/// Opens the first page of a document in the library.
type Open = Option<Ark>;

fn table(app: &mut GuiApp, ui: &mut Ui, plan: &Plan) {
    let mut selection = std::mem::take(&mut app.gui.selection);
    let keys: Vec<ItemId> = (0..plan.items.len()).collect();
    let state = &app.core.state;
    let status = |i: ItemId| state.run.items.get(i).map(|it| it.status);
    let there = t!("Already downloaded in this quality");
    let ticks = |i: ItemId| Tick {
        on: !state.is_left_out(&plan.items[i]) && !state.is_present(i),
        enabled: status(i) != Some(ItemStatus::Fetching) && !state.is_present(i),
        why: if state.is_present(i) { &there } else { "" },
    };
    let list = List {
        keys: &keys,
        columns: vec![
            (t!("date"), Column::exact(90.0)),
            ("ark".into(), Column::exact(120.0)),
            (t!("views"), Column::exact(70.0)),
            (t!("state"), Column::exact(80.0)),
            (t!("progress"), Column::remainder().at_least(120.0)),
        ],
        ticks: Some(&ticks),
        all: t!("Download everything, or nothing"),
    };
    let mut open: Open = None;
    let mut leave_out = None;
    let done = list.show(
        ui,
        &mut selection,
        |ui, i, column| cell(app, ui, &plan.items[i], column),
        |ui, items| item_menu(app, ui, plan, items, &mut open, &mut leave_out),
    );
    app.gui.selection = selection;
    if let Some((items, on)) = done.ticked {
        leave_out = Some(Action::LeaveOut { items, out: !on });
    }
    if let Some(action) = leave_out {
        app.dispatch(action);
    }
    if let Some(ark) = open {
        library::open_page(app, ark, 1);
    }
}

fn cell(app: &GuiApp, ui: &mut Ui, item: &PlanItem, column: usize) {
    let state = &app.core.state;
    let default = ItemState::default();
    let st = state.run.items.get(item.id).unwrap_or(&default);
    let total = st.total_views.or(item.views);
    match column {
        0 => {
            let year = || item.year.map(|y| y.to_string());
            let date = item.date.map(|d| d.to_string()).or_else(year);
            ui.label(date.unwrap_or_default());
        }
        1 => {
            ui.label(item.ark.name());
        }
        2 => {
            if let Some(total) = total {
                ui.label(format!("{}/{total}", st.done_views));
            }
        }
        3 => {
            let color = match st.status {
                ItemStatus::Pending => ui.visuals().weak_text_color(),
                ItemStatus::Fetching => YELLOW,
                ItemStatus::Done => GREEN,
                ItemStatus::Skipped => BLUE,
                ItemStatus::Failed => RED,
            };
            ui.colored_label(color, state.status_label(item));
        }
        _ => {
            if let Some(total) = total.filter(|total| *total > 0) {
                ui.add(
                    egui::ProgressBar::new(st.done_views as f32 / total as f32)
                        .desired_width(ui.available_width().max(60.0)),
                );
            }
        }
    }
}

/// What can be done to some items.
fn item_menu(
    app: &GuiApp,
    ui: &mut Ui,
    plan: &Plan,
    items: &[ItemId],
    open: &mut Open,
    action: &mut Option<Action>,
) {
    let state = &app.core.state;
    let (out, wanted): (Vec<ItemId>, Vec<ItemId>) = items
        .iter()
        .filter(|i| !state.is_present(**i))
        .partition(|i| state.is_left_out(&plan.items[**i]));
    let any = !(out.is_empty() && wanted.is_empty());
    for (items, leave) in [(wanted, true), (out, false)] {
        let count = items.len();
        let label = if leave {
            t!("Skip, do not download (%{count})", count = count)
        } else {
            t!("Download (%{count})", count = count)
        };
        if count > 0 && ui.button(label).clicked() {
            *action = Some(Action::LeaveOut { items, out: leave });
        }
    }
    if any {
        ui.separator();
    }
    if let &[at] = items {
        let status = state.run.items.get(at).map(|it| it.status);
        let button = egui::Button::new(t!("Open in the library"));
        if ui
            .add_enabled(status.is_some_and(is_there), button)
            .clicked()
        {
            *open = Some(plan.items[at].ark.clone());
        }
        let dir = item_dir(app, plan, at).filter(|dir| dir.is_dir());
        let button = egui::Button::new(t!("Open the folder"));
        if ui.add_enabled(dir.is_some(), button).clicked()
            && let Some(dir) = dir
        {
            menu::open_folder(&dir);
        }
    }
    let arks: Vec<_> = items.iter().map(|i| &plan.items[*i].ark).collect();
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
