//! The library: what was downloaded, to browse, search, read and annotate.
//!
//! The answers are in the application state, by topic. Here is what is typed
//! and which page is open.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use egui::{Color32, Key, RichText, Ui, Vec2};
use egui_extras::Column;
use gallica_core::gallica::Ark;
use gallica_core::library::{
    CollectionEntry, CorpusFormat, DocumentEntry, LIBRARY_FILE, PageCard, PageHit, PageResults,
    TitleEntry,
};
use gallica_core::{
    Action, LibraryAnswer, LibraryRequest, Lookup, PageQuery, PageSelection, Topic, format,
};
use rust_i18n::t;

use crate::app::GuiApp;
use crate::list::{List, Selection};
use crate::panels::{GREEN, RED, YELLOW};
use crate::thumbs::{Thumbnail, Thumbnails};
use crate::viewer::Viewer;

mod collections;
mod documents;
mod page;
mod results;
#[cfg(test)]
mod tests;

use collections::{collections_tab, confirm_delete, pick_export};
use documents::documents_tab;
use page::page_view;
use results::search_tab;

/// Results shown at once.
const PAGE_LIMIT: u32 = 60;
/// Size of the image of a card, in points.
const CARD_IMAGE: Vec2 = egui::vec2(130.0, 180.0);
/// Size of the text under it and of other details, larger than the one of egui.
const SMALL: f32 = 11.0;
/// Height of the text under it.
const CARD_TEXT: f32 = 78.0;
/// Pixels of the image in a page view, at most: enough for the largest
/// images downloaded, and what every graphics card takes.
const READING_PIXELS: (u32, u32) = (4096, 4096);

/// Least time between two scans the user did not ask for.
const REFRESH: Duration = Duration::from_secs(60);

/// The lists beside the open page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    /// Periodicals and their issues.
    #[default]
    Documents,
    /// Pages found.
    Search,
    /// Collections.
    Collections,
}

/// What is typed in the search form.
#[derive(Debug, Default)]
pub struct Form {
    words: String,
    within: String,
    years: String,
    tag: String,
    collection: Option<String>,
    error: Option<String>,
}

impl Form {
    fn query(&self) -> Result<PageQuery, String> {
        let given = |text: &str| Some(text.trim().to_string()).filter(|t| !t.is_empty());
        Ok(PageQuery {
            words: self.words.trim().to_string(),
            within: given(&self.within),
            years: format::parse_years(&self.years)?,
            tag: given(&self.tag),
            collection: self.collection.clone(),
            start: 1,
            limit: PAGE_LIMIT,
        })
    }
}

/// The note of the open page, while it is edited.
#[derive(Debug, Default)]
pub struct NoteEditor {
    /// The page it is of.
    page: Option<(Ark, u32)>,
    /// As the library has it.
    saved: String,
    /// As typed.
    text: String,
}

impl NoteEditor {
    /// Takes in what the library has, unless something else was typed since.
    fn load(&mut self, page: &(Ark, u32), note: &str) {
        if self.page.as_ref() != Some(page) {
            *self = NoteEditor {
                page: Some(page.clone()),
                saved: note.into(),
                text: note.into(),
            };
        } else if self.saved != note {
            if self.text == self.saved {
                self.text = note.into();
            }
            self.saved = note.into();
        }
    }

    /// What to ask to save the note, if it was changed.
    fn save(&mut self) -> Option<LibraryRequest> {
        let (ark, view) = self.page.clone()?;
        if self.text.trim() == self.saved.trim() {
            return None;
        }
        self.saved = self.text.trim().to_string();
        Some(LibraryRequest::Note {
            ark,
            view,
            text: self.saved.clone(),
        })
    }
}

/// What can be deleted.
enum Deletion {
    Collection(String),
    /// With their files.
    Documents(Vec<DocumentEntry>),
    /// All the documents of a title, with their files.
    Title(TitleEntry),
}

/// GUI-only state of the library.
pub struct LibraryView {
    /// The library is shown, and not the downloads.
    pub open: bool,
    tab: Tab,
    /// The folder the rest is about.
    root: PathBuf,
    /// The title and the document selected.
    title: Option<String>,
    document: Option<Ark>,
    /// The documents selected, by ARK name.
    documents: Selection<String>,
    form: Form,
    /// The latest search of the search tab.
    query: Option<PageQuery>,
    /// The collection shown, and which of its pages.
    collection: Option<String>,
    collection_start: u32,
    /// Pages ticked in the results, by ARK name and view.
    ticked: BTreeSet<(String, u32)>,
    /// Name of the collection to add to.
    add_to: String,
    /// The page read, over the lists.
    page: Option<(Ark, u32)>,
    note: NoteEditor,
    new_tag: String,
    viewer: Viewer,
    /// Small images of the pages.
    thumbnails: Thumbnails,
    /// The page read and the ones beside it.
    images: Thumbnails,
    /// What to delete, once confirmed.
    deleting: Option<Deletion>,
    /// Something was downloaded since the latest scan.
    stale: bool,
    /// Files already there may have been replaced since.
    replaced: bool,
    /// When the latest scan of its own was due.
    refreshed: Option<Instant>,
    /// A page to open once the library is up to date.
    opening: Option<(Ark, u32)>,
    /// The page read was opened from the downloads, to go back there.
    from_downloads: bool,
    /// Where to export a collection, once chosen.
    export: Option<mpsc::Receiver<Option<LibraryRequest>>>,
}

impl Default for LibraryView {
    fn default() -> Self {
        LibraryView {
            open: false,
            tab: Tab::default(),
            root: PathBuf::new(),
            title: None,
            document: None,
            documents: Selection::default(),
            form: Form::default(),
            query: None,
            collection: None,
            collection_start: 1,
            ticked: BTreeSet::new(),
            add_to: String::new(),
            page: None,
            note: NoteEditor::default(),
            new_tag: String::new(),
            viewer: Viewer::default(),
            thumbnails: Thumbnails::new((260, 360), 300),
            // The page before, the one read and the one after, and those just
            // left.
            images: Thumbnails::new(READING_PIXELS, 6),
            deleting: None,
            stale: false,
            replaced: false,
            refreshed: None,
            opening: None,
            from_downloads: false,
            export: None,
        }
    }
}

/// What the user did in a view, applied once it is drawn.
enum Todo {
    Ask(LibraryRequest),
    Scan,
    Tab(Tab),
    Title(TitleEntry),
    Document(Ark),
    Read(Ark, u32),
    Close,
    Search(PageQuery),
    Collection(Option<String>, u32),
    Export(String, CorpusFormat),
    /// Make it the target of a download.
    Target(Ark),
}

/// Shows the library or the downloads.
pub fn show(app: &mut GuiApp, open: bool) {
    if !open {
        save_note(app);
    }
    app.gui.library.open = open;
}

/// Asks for the note to be saved if it was changed. To call before the page
/// is left, however it is.
pub fn save_note(app: &mut GuiApp) {
    if let Some(request) = app.gui.library.note.save() {
        app.dispatch(Action::Library(request));
    }
}

/// To call when an item was downloaded.
pub fn downloaded(app: &mut GuiApp) {
    app.gui.library.stale = true;
}

/// To call when documents were deleted, to count again at once.
pub fn deleted(app: &mut GuiApp) {
    app.gui.library.refreshed = None;
}

/// To call once a scan is over: some files may have changed.
pub fn scanned(app: &mut GuiApp) {
    let updated = |r: &gallica_core::ScanReport| r.updated > 0;
    let updated = app.core.state.library.scan.done().is_some_and(updated);
    let view = &mut app.gui.library;
    let replaced = std::mem::take(&mut view.replaced);
    for images in [&mut view.thumbnails, &mut view.images] {
        if updated && replaced {
            images.clear();
        } else {
            // Those shown stay: a run goes on beside.
            images.forget_missing();
        }
    }
}

/// Scans the library now and then, if there is one: while it is shown, and
/// when something was downloaded. To call at every frame.
pub fn refresh(app: &mut GuiApp) {
    let view = &mut app.gui.library;
    if !(view.open || view.stale)
        || view.refreshed.is_some_and(|at| at.elapsed() < REFRESH)
        || app.core.state.library.scan.is_running()
    {
        return;
    }
    view.refreshed = Some(Instant::now());
    let root = &app.core.state.settings.output_dir;
    if root.join(LIBRARY_FILE).is_file() {
        view.stale = false;
        app.dispatch(Action::RefreshLibrary);
    }
}

/// Opens a page just downloaded. The folder is scanned first, for the
/// library to have it.
pub fn open_page(app: &mut GuiApp, ark: Ark, view: u32) {
    app.gui.library.open = true;
    enter(app);
    app.gui.library.opening = Some((ark, view));
    app.dispatch(Action::RefreshLibrary);
}

/// To call when a run is over: what it downloaded enters the library, if
/// there is one.
pub fn after_run(app: &mut GuiApp) {
    app.gui.library.stale = true;
    app.gui.library.replaced = true;
    app.gui.library.refreshed = None;
}

/// Draws the library.
pub fn library(app: &mut GuiApp, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    enter(app);
    app.gui.library.thumbnails.poll(&ctx);
    app.gui.library.images.poll(&ctx);
    let exported = app
        .gui
        .library
        .export
        .as_ref()
        .and_then(|rx| match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => None,
            answer => Some(answer.ok().flatten()),
        });
    if let Some(request) = exported {
        app.gui.library.export = None;
        if let Some(request) = request {
            app.dispatch(Action::Library(request));
        }
    }

    let mut todo = vec![];
    top_bar(app, ui, &mut todo);
    status_bar(app, ui);
    if app.gui.library.opening.is_some() {
        if app.core.state.library.scan.is_running() {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| ui.spinner());
            });
        } else if let Some((ark, view)) = app.gui.library.opening.take() {
            app.gui.library.from_downloads = true;
            todo.push(Todo::Read(ark, view));
        }
    } else if app.gui.library.page.is_some() {
        page_view(app, ui, &mut todo);
    } else if !app.gui.library.root.join(LIBRARY_FILE).is_file() {
        egui::CentralPanel::default().show(ui, |ui| no_library(app, ui, &mut todo));
    } else {
        // Asked once there is a library; the core asks again when it changes.
        if app.core.state.library.get(Topic::Titles).is_none() {
            app.dispatch(Action::Library(LibraryRequest::Titles));
            app.dispatch(Action::Library(LibraryRequest::Collections));
        }
        match app.gui.library.tab {
            Tab::Documents => documents_tab(app, ui, &mut todo),
            Tab::Search => search_tab(app, ui, &mut todo),
            Tab::Collections => collections_tab(app, ui, &mut todo),
        }
    }
    confirm_delete(app, &ctx, &mut todo);
    for todo in todo {
        apply(app, todo);
    }
}

/// Starts over when the output directory is another one than the last time,
/// the first included.
fn enter(app: &mut GuiApp) {
    let root = app.core.state.settings.output_dir.clone();
    if app.gui.library.root == root {
        return;
    }
    // The note goes with the folder left, which the core no longer works on:
    // it is saved when the library is hidden, and the folder only changes
    // from there.
    app.gui.library = LibraryView {
        open: true,
        root: root.clone(),
        refreshed: Some(Instant::now()),
        ..LibraryView::default()
    };
    if root.join(LIBRARY_FILE).is_file() {
        app.dispatch(Action::ScanLibrary);
    }
}

fn apply(app: &mut GuiApp, todo: Todo) {
    match todo {
        Todo::Ask(request) => app.dispatch(Action::Library(request)),
        Todo::Scan => {
            app.gui.library.replaced = true;
            app.dispatch(Action::ScanLibrary);
        }
        Todo::Tab(tab) => {
            save_note(app);
            let view = &mut app.gui.library;
            view.page = None;
            view.opening = None;
            view.from_downloads = false;
            if view.tab != tab {
                view.tab = tab;
                view.ticked.clear();
            }
            refresh_results(app);
        }
        Todo::Title(title) => {
            app.gui.library.title = Some(title.ark.clone());
            app.gui.library.document = None;
            app.gui.library.documents.clear();
            if let Ok(ark) = Ark::new(title.ark) {
                app.dispatch(Action::Library(LibraryRequest::Documents(ark)));
            }
        }
        Todo::Document(ark) => {
            app.gui.library.document = Some(ark.clone());
            app.dispatch(Action::Library(LibraryRequest::DocumentPages(ark)));
        }
        Todo::Read(ark, view) => {
            save_note(app);
            let library = &mut app.gui.library;
            library.page = Some((ark.clone(), view));
            library.new_tag.clear();
            library.viewer.fit();
            // For the pages before and after.
            let pages = LibraryRequest::DocumentPages(ark.clone());
            let known = app.core.state.library.get(Topic::DocumentPages);
            if known.is_none_or(|asked| asked.request != pages) {
                app.dispatch(Action::Library(pages));
            }
            app.dispatch(Action::Library(LibraryRequest::Page(ark, view)));
        }
        Todo::Close => {
            save_note(app);
            let library = &mut app.gui.library;
            library.page = None;
            if std::mem::take(&mut library.from_downloads) {
                library.open = false;
            }
            // Which document was read may have been found by a search.
            if library.tab == Tab::Documents
                && let Some(ark) = library.document.clone()
            {
                app.dispatch(Action::Library(LibraryRequest::DocumentPages(ark)));
            }
        }
        Todo::Search(query) => {
            app.gui.library.query = Some(query);
            app.gui.library.ticked.clear();
            refresh_results(app);
        }
        Todo::Collection(name, start) => {
            app.gui.library.collection = name;
            app.gui.library.collection_start = start;
            app.gui.library.ticked.clear();
            refresh_results(app);
        }
        Todo::Export(collection, format) => pick_export(app, collection, format),
        Todo::Target(ark) => {
            show(app, false);
            let address = ark.gallica_url().to_string();
            app.gui.buffers.target = address.clone();
            app.dispatch(Action::SetInput(address));
            app.dispatch(Action::Resolve);
        }
    }
}

/// The search behind the results of the tab shown: both tabs that have some
/// share one topic.
fn results_query(view: &LibraryView) -> Option<PageQuery> {
    match view.tab {
        Tab::Documents => None,
        Tab::Search => view.query.clone(),
        Tab::Collections => view.collection.clone().map(|name| PageQuery {
            collection: Some(name),
            start: view.collection_start,
            limit: PAGE_LIMIT,
            ..PageQuery::default()
        }),
    }
}

fn refresh_results(app: &mut GuiApp) {
    if let Some(query) = results_query(&app.gui.library) {
        app.dispatch(Action::Library(LibraryRequest::Search(query)));
    }
}

fn top_bar(app: &GuiApp, ui: &mut Ui, todo: &mut Vec<Todo>) {
    egui::Panel::top("library bar").show(ui, |ui| {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let view = &app.gui.library;
            for (tab, label) in [
                (Tab::Documents, t!("Documents")),
                (Tab::Search, t!("Search the pages")),
                (Tab::Collections, t!("Collections")),
            ] {
                let selected = view.tab == tab;
                if ui.selectable_label(selected, label).clicked() {
                    todo.push(Todo::Tab(tab));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let state = &app.core.state.library;
                if state.scan.is_running() {
                    let progress = state.progress;
                    let fraction = progress.done as f32 / progress.total.max(1) as f32;
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .desired_width(160.0)
                            .text(format!("{}/{}", progress.done, progress.total)),
                    );
                    ui.label(t!("Scanning…"));
                } else if ui
                    .button(t!("↻ Scan"))
                    .on_hover_text(t!("Bring the library up to date with the folders"))
                    .clicked()
                {
                    todo.push(Todo::Scan);
                }
            });
        });
        ui.add_space(4.0);
    });
}

/// What the last change or scan came to, and the download under way.
fn status_bar(app: &GuiApp, ui: &mut Ui) {
    egui::Panel::bottom("library status").show(ui, |ui| {
        ui.horizontal(|ui| {
            let state = &app.core.state.library;
            let change = state.get(Topic::Change);
            match (change.and_then(|c| c.failure.as_ref()), &state.scan) {
                (Some(failure), _) | (None, Lookup::Failed(failure)) => {
                    ui.colored_label(RED, &failure.message);
                }
                (None, _) => {
                    if let Some(asked) = change
                        && let LibraryRequest::ExportCollection { file, .. } = &asked.request
                        && let Some(LibraryAnswer::Count(count)) = asked.answer
                    {
                        ui.colored_label(
                            GREEN,
                            t!(
                                "%{count} pages written to %{file}",
                                count = format::count(count),
                                file = file.display()
                            ),
                        );
                    } else if let Some(report) = state.scan.done() {
                        ui.label(t!(
                            "%{documents} documents, %{pages} pages",
                            documents = format::count(report.documents),
                            pages = format::count(report.pages)
                        ));
                        if !report.problems.is_empty() {
                            ui.colored_label(
                                YELLOW,
                                t!("%{count} problems", count = report.problems.len()),
                            )
                            .on_hover_text(report.problems.join("\n"));
                        }
                    }
                }
            }
            if app.core.state.run.phase.is_active() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(app.core.state.run.status_line("  ·  ")).weak());
                });
            }
        });
    });
}

fn no_library(app: &GuiApp, ui: &mut Ui, todo: &mut Vec<Todo>) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() / 3.0);
        ui.heading(t!("No library yet"));
        ui.label(t!(
            "A scan indexes what was downloaded to %{folder}, in a file beside it. Nothing is sent anywhere.",
            folder = app.core.state.settings.output_dir.display()
        ));
        ui.add_space(8.0);
        if ui
            .add_enabled(
                !app.core.state.library.scan.is_running(),
                egui::Button::new(t!("Scan the folder")),
            )
            .clicked()
        {
            todo.push(Todo::Scan);
        }
    });
}
