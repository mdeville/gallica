//! The periodicals, their issues and the pages of one.

use std::path::Path;

use super::results::{page_of, read};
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
                        let selected = view.title.as_deref() == Some(title.ark.as_str());
                        title_row(ui, title, selected, running, &mut view.deleting, todo);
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
                let gallery = Gallery {
                    thumbnails: &mut gui.thumbnails,
                    handle,
                };
                let page = |i: usize| page_of(&view.root, &pages[i]);
                let clicked = gallery.show(ui, pages.len(), page);
                todo.extend(clicked.and_then(|i| read(&pages[i])));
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

fn title_row(
    ui: &mut Ui,
    title: &TitleEntry,
    selected: bool,
    running: bool,
    deleting: &mut Option<Deletion>,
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
    let button = egui::Button::selectable(selected, lines).wrap();
    let row = ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
        ui.add(button)
    });
    if let Ok(ark) = Ark::new(title.ark.clone()) {
        row.inner.context_menu(|ui| {
            target_button(ui, &ark, running, todo);
            menu::links(ui, &[&ark]);
            ui.separator();
            let delete = egui::Button::new(t!("Delete…"));
            if ui.add_enabled(!running, delete).clicked() {
                *deleting = Some(Deletion::Title(title.clone()));
            }
        });
    }
    if row.inner.clicked() {
        todo.push(Todo::Title(title.clone()));
    }
}

fn documents_table(
    ui: &mut Ui,
    documents: &[DocumentEntry],
    view: &mut LibraryView,
    running: bool,
    todo: &mut Vec<Todo>,
) {
    let keys: Vec<String> = documents.iter().map(|d| d.ark.clone()).collect();
    let list = List {
        keys: &keys,
        columns: vec![
            (t!("date"), Column::exact(90.0)),
            ("ark".into(), Column::exact(120.0)),
            (t!("pages"), Column::exact(80.0)),
            (t!("state"), Column::exact(110.0)),
            (t!("title"), Column::remainder().at_least(100.0).clip(true)),
        ],
        checkboxes: true,
        ticks: None,
        all: t!("Select everything, or nothing"),
    };
    let LibraryView {
        documents: selection,
        deleting,
        root,
        ..
    } = view;
    let done = list.show(
        ui,
        selection,
        |ui, row, column| {
            let document = &documents[row];
            match column {
                0 => ui.label(document.date.as_deref().unwrap_or("")),
                1 => ui.label(&document.ark),
                2 => ui.label(format!("{}/{}", document.pages, document.views)),
                3 if document.complete => ui.colored_label(GREEN, t!("complete")),
                3 => ui.colored_label(YELLOW, t!("incomplete")),
                _ => ui.label(document.title.as_deref().unwrap_or("")),
            };
        },
        |ui, arks| {
            let selected = documents.iter().filter(|d| arks.contains(&d.ark));
            let selected: Vec<&DocumentEntry> = selected.collect();
            document_menu(ui, &selected, root, running, deleting, todo);
        },
    );
    if let Some(ark) = done.clicked.and_then(|ark| Ark::new(ark).ok()) {
        todo.push(Todo::Document(ark));
    }
}

/// What can be done to some documents.
fn document_menu(
    ui: &mut Ui,
    documents: &[&DocumentEntry],
    root: &Path,
    running: bool,
    deleting: &mut Option<Deletion>,
    todo: &mut Vec<Todo>,
) {
    let arks = documents.iter().filter_map(|d| Ark::new(&*d.ark).ok());
    let arks: Vec<Ark> = arks.collect();
    if let ([document], [ark]) = (documents, &*arks) {
        let read = egui::Button::new(t!("Read"));
        if ui.add_enabled(document.pages > 0, read).clicked() {
            todo.push(Todo::Document(ark.clone()));
            todo.push(Todo::Read(ark.clone(), 1));
        }
        if ui.button(t!("Open the folder")).clicked() {
            menu::open_folder(&root.join(&document.path));
        }
        target_button(ui, ark, running, todo);
    }
    menu::links(ui, &arks.iter().collect::<Vec<_>>());
    ui.separator();
    let label = match documents.len() {
        1 => t!("Delete…"),
        count => t!("Delete %{count} documents…", count = count),
    };
    if ui.add_enabled(!running, egui::Button::new(label)).clicked() {
        let documents = documents.iter().map(|d| (*d).clone()).collect();
        *deleting = Some(Deletion::Documents(documents));
    }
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
