//! The periodicals, their issues and the pages of one.

use super::results::cards;
use super::*;
use crate::menu;

pub(super) fn documents_tab(app: &mut GuiApp, ui: &mut Ui, todo: &mut Vec<Todo>) {
    let GuiApp {
        core, gui, handle, ..
    } = app;
    let state = &core.state.library;
    let running = core.state.run.phase.is_active();
    let view = &mut gui.library;
    let titles = match state.get(Topic::Titles).and_then(|a| a.answer.as_ref()) {
        Some(LibraryAnswer::Titles(titles)) => titles.as_slice(),
        _ => &[],
    };
    egui::Panel::left("titles")
        .resizable(true)
        .default_size(300.0)
        .min_size(200.0)
        .show(ui, |ui| {
            ui.heading(t!("Periodicals and documents"));
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    for title in titles {
                        title_row(ui, title, view.title.as_deref(), running, todo);
                    }
                });
        });
    let documents = match (
        &view.title,
        state.get(Topic::Documents).and_then(|a| a.answer.as_ref()),
    ) {
        (Some(_), Some(LibraryAnswer::Documents(documents))) => documents.as_slice(),
        _ => &[],
    };
    if view.document.is_some() {
        let pages = match state
            .get(Topic::DocumentPages)
            .and_then(|a| a.answer.as_ref())
        {
            Some(LibraryAnswer::DocumentPages(pages)) => pages.as_slice(),
            _ => &[],
        };
        egui::Panel::bottom("document pages")
            .resizable(true)
            .default_size(320.0)
            .min_size(120.0)
            .show(ui, |ui| {
                cards(ui, view, handle, pages, false, todo);
            });
    }
    egui::CentralPanel::default().show(ui, |ui| {
        if view.title.is_none() {
            ui.label(RichText::new(t!("Select a periodical to see its issues.")).weak());
            return;
        }
        documents_table(ui, documents, view, running, todo);
    });
}

pub(super) fn title_row(
    ui: &mut Ui,
    title: &TitleEntry,
    selected: Option<&str>,
    running: bool,
    todo: &mut Vec<Todo>,
) {
    let mut lines = egui::text::LayoutJob::default();
    let style = ui.style();
    let color = style.visuals.text_color();
    let strong = egui::TextFormat::simple(egui::TextStyle::Body.resolve(style), color);
    let weak = egui::TextFormat::simple(
        egui::FontId::proportional(SMALL),
        style.visuals.weak_text_color(),
    );
    let untitled = t!("(no title)");
    lines.append(title.title.as_deref().unwrap_or(&untitled), 0.0, strong);
    let mut details = title.years.map(format::years).unwrap_or_default();
    if !details.is_empty() {
        details.push_str("  ·  ");
    }
    details.push_str(&t!(
        "%{documents} documents, %{pages} pages",
        documents = format::count(title.documents),
        pages = format::count(title.pages)
    ));
    if title.incomplete > 0 {
        details.push_str("  ·  ");
        details.push_str(&t!("%{count} incomplete", count = title.incomplete));
    }
    lines.append(&format!("\n{details}"), 0.0, weak);
    let button = egui::Button::selectable(selected == Some(title.ark.as_str()), lines).wrap();
    let row = ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
        ui.add(button)
    });
    if let Ok(ark) = Ark::new(title.ark.clone()) {
        row.inner.context_menu(|ui| {
            target_button(ui, &ark, running, todo);
            menu::links(ui, &[&ark]);
        });
    }
    if row.inner.clicked() {
        todo.push(Todo::Title(title.clone()));
    }
}

pub(super) fn documents_table(
    ui: &mut Ui,
    documents: &[DocumentEntry],
    view: &mut LibraryView,
    running: bool,
    todo: &mut Vec<Todo>,
) {
    let row_height = 20.0;
    ui.style_mut().interaction.selectable_labels = false;
    TableBuilder::new(ui)
        .striped(true)
        .sense(egui::Sense::click())
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(90.0))
        .column(Column::exact(120.0))
        .column(Column::exact(80.0))
        .column(Column::exact(110.0))
        .column(Column::remainder().at_least(100.0).clip(true))
        .header(row_height, |mut header| {
            for h in [
                t!("date"),
                "ark".into(),
                t!("pages"),
                t!("state"),
                t!("title"),
            ] {
                header.col(|ui| {
                    ui.strong(h);
                });
            }
        })
        .body(|body| {
            body.rows(row_height, documents.len(), |mut row| {
                let document = &documents[row.index()];
                row.set_selected(
                    view.document
                        .as_ref()
                        .is_some_and(|ark| ark.name() == document.ark),
                );
                row.col(|ui| {
                    ui.label(document.date.as_deref().unwrap_or(""));
                });
                row.col(|ui| {
                    ui.label(&document.ark);
                });
                row.col(|ui| {
                    ui.label(format!("{}/{}", document.pages, document.views));
                });
                row.col(|ui| {
                    if document.complete {
                        ui.colored_label(GREEN, t!("complete"));
                    } else {
                        ui.colored_label(YELLOW, t!("incomplete"));
                    }
                });
                row.col(|ui| {
                    ui.label(document.title.as_deref().unwrap_or(""));
                });
                let Ok(ark) = Ark::new(document.ark.clone()) else {
                    return;
                };
                let response = row.response();
                response.context_menu(|ui| {
                    let there = document.pages > 0;
                    let read = egui::Button::new(t!("Read"));
                    if ui.add_enabled(there, read).clicked() {
                        todo.push(Todo::Document(ark.clone()));
                        todo.push(Todo::Read(ark.clone(), 1));
                    }
                    if ui.button(t!("Open the folder")).clicked() {
                        menu::open_folder(&view.root.join(&document.path));
                    }
                    target_button(ui, &ark, running, todo);
                    menu::links(ui, &[&ark]);
                    ui.separator();
                    let delete = egui::Button::new(t!("Delete…"));
                    if ui.add_enabled(!running, delete).clicked() {
                        view.deleting = Some(Deletion::Document(document.clone()));
                    }
                });
                if response.clicked() || response.secondary_clicked() {
                    todo.push(Todo::Document(ark));
                }
            });
        });
}

/// To download it, again or what is missing.
fn target_button(ui: &mut Ui, ark: &Ark, running: bool, todo: &mut Vec<Todo>) {
    let button = egui::Button::new(t!("Use as target"));
    if ui
        .add_enabled(!running, button)
        .on_hover_text(t!("Look it up on Gallica, to download what is missing"))
        .clicked()
    {
        todo.push(Todo::Target(ark.clone()));
    }
}
