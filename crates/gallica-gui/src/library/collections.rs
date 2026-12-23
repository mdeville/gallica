//! The collections: their pages, export and deletion.

use super::results::{all_collections, results};
use super::*;

pub(super) fn collections_tab(app: &mut GuiApp, ui: &mut Ui, todo: &mut Vec<Todo>) {
    let GuiApp {
        core, gui, handle, ..
    } = app;
    let state = &core.state.library;
    let view = &mut gui.library;
    let gallery = Gallery {
        thumbnails: &mut gui.thumbnails,
        handle,
    };
    let collections = all_collections(state);
    egui::Panel::left("collections")
        .resizable(true)
        .default_size(260.0)
        .min_size(180.0)
        .show(ui, |ui| {
            ui.heading(t!("Collections"));
            if collections.is_empty() {
                ui.label(
                    RichText::new(t!(
                        "There is none. Select pages in the results of a search, or open a page, to add them to a new one."
                    ))
                    .weak(),
                );
            }
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for collection in collections {
                    let name = &collection.name;
                    let selected = view.collection.as_ref() == Some(name);
                    let pages = t!("%{count} pages", count = format::count(collection.pages));
                    let row = widgets::side_row(ui, name, &pages, selected);
                    row.context_menu(|ui| {
                        export_buttons(ui, name, view.export.is_open(), todo);
                        ui.separator();
                        if ui.button(t!("Delete…")).clicked() {
                            view.deleting = Some(Deletion::Collection(name.clone()));
                        }
                    });
                    if row.clicked() {
                        todo.push(Todo::Collection(Some(name.clone()), 1));
                    }
                }
            });
        });
    egui::CentralPanel::default().show(ui, |ui| {
        let Some(name) = view.collection.clone() else {
            return;
        };
        ui.horizontal(|ui| {
            ui.heading(&name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(t!("Delete…")).clicked() {
                    view.deleting = Some(Deletion::Collection(name.clone()));
                }
                export_buttons(ui, &name, view.export.is_open(), todo);
            });
        });
        results(
            ui,
            view,
            state,
            gallery,
            collections,
            Some(&name),
            todo,
            |start| Todo::Collection(Some(name.clone()), start),
        );
    });
}

/// To write a collection to a file, one dialog at a time.
fn export_buttons(ui: &mut Ui, name: &str, choosing: bool, todo: &mut Vec<Todo>) {
    for (label, format) in [
        (t!("Export as JSON…"), CorpusFormat::Json),
        (t!("Export as CSV…"), CorpusFormat::Csv),
    ] {
        let button = egui::Button::new(label);
        if ui.add_enabled(!choosing, button).clicked() {
            todo.push(Todo::Export(name.to_string(), format));
        }
    }
}

pub(super) fn confirm_delete(app: &mut GuiApp, ctx: &egui::Context, todo: &mut Vec<Todo>) {
    let question = match &app.gui.library.deleting {
        None => return,
        Some(Deletion::Collection(name)) => t!(
            "Delete the collection \"%{name}\"? Its pages stay in the library.",
            name = name
        ),
        Some(Deletion::Title(title)) => t!(
            "Delete \"%{title}\" from the disk, all of its %{documents} documents and %{pages} pages? They are deleted for good, with all there is in their folders. Tags and notes are kept, for when they are downloaded again.",
            title = title.title.as_deref().unwrap_or(&title.ark),
            documents = format::count(title.documents),
            pages = format::count(title.pages)
        ),
        Some(Deletion::Documents(documents)) if documents.len() != 1 => t!(
            "Delete %{documents} documents and their %{pages} pages from the disk? They are deleted for good, with all there is in their folders. Tags and notes are kept, for when they are downloaded again.",
            documents = documents.len(),
            pages = format::count(documents.iter().map(|d| d.pages).sum())
        ),
        Some(Deletion::Documents(documents)) => t!(
            "Delete %{ark} and its %{count} pages from the disk? The folder %{folder} is deleted for good, with all there is in it. Tags and notes are kept, for when it is downloaded again.",
            ark = documents[0].ark,
            count = documents[0].pages,
            folder = documents[0].path
        ),
    };
    let answer = widgets::confirm(ctx, "delete from the library", &question, true);
    if let Some(yes) = answer {
        let deletion = app.gui.library.deleting.take().filter(|_| yes);
        let view = &mut app.gui.library;
        match deletion {
            None => {}
            Some(Deletion::Documents(documents)) => {
                let arks = documents.into_iter().filter_map(|d| Ark::new(d.ark).ok());
                let arks: Vec<Ark> = arks.collect();
                view.document.take_if(|shown| arks.contains(shown));
                view.documents.clear();
                todo.push(Todo::Ask(LibraryRequest::DeleteDocuments(arks)));
            }
            Some(Deletion::Title(title)) => {
                if view.title.take_if(|shown| *shown == title.ark).is_some() {
                    view.document = None;
                    view.documents.clear();
                }
                if let Ok(ark) = Ark::new(title.ark) {
                    todo.push(Todo::Ask(LibraryRequest::DeleteTitle(ark)));
                }
            }
            Some(Deletion::Collection(name)) => {
                // Its pages are no longer asked for, the filter included.
                view.form.collection.take_if(|c| *c == name);
                view.query.take_if(|q| q.collection.as_ref() == Some(&name));
                view.collection = None;
                todo.push(Todo::Ask(LibraryRequest::DeleteCollection(name)));
            }
        }
    }
}

pub(super) fn pick_export(app: &mut GuiApp, collection: String, format: CorpusFormat) {
    let extension = match format {
        CorpusFormat::Csv => "csv",
        CorpusFormat::Json => "json",
    };
    let name = format!(
        "{}.{extension}",
        gallica_core::layout::sanitize(&collection)
    );
    app.gui.library.export.open(&app.handle, async move {
        let dialog = rfd::AsyncFileDialog::new()
            .set_file_name(name)
            .add_filter(extension, &[extension]);
        Some(LibraryRequest::ExportCollection {
            collection,
            format,
            file: dialog.save_file().await?.path().to_path_buf(),
            // The dialog asked.
            overwrite: true,
        })
    });
}
