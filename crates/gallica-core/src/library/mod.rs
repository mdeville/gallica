//! The library: what was downloaded, indexed so that it can be listed,
//! searched and annotated. See `docs/SPEC-LIBRARY.md`.
//!
//! The index is one database file at the root of the output directory. It
//! holds an inventory, rebuilt from the folders by [`scan`], and what the
//! user adds (tags, notes, collections), which only [`files::backup`] saves.
//! Nothing here contacts the BnF.
//!
//! [`run`] and [`scan`] block: the engine calls them on a thread of their own.

mod files;
mod query;
mod scan;
mod store;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gallica::Ark;
use rust_i18n::t;
use serde::Serialize;

pub use query::parse_views;
pub use scan::scan;

use crate::job::{ItemMetadata, read_json};
use crate::layout;
use crate::messages::{Failure, RequestId};
use crate::search::Lookup;
use store::Store;

/// The database, at the root of the output directory.
pub const LIBRARY_FILE: &str = "library.sqlite";

/// Results of a search of the library, unless asked otherwise.
pub const DEFAULT_PAGES: u32 = 20;

/// Most results of one search of the library.
pub const MAX_PAGES: u32 = 500;

/// Why the library could not do what was asked, for the user.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct LibraryError(String);

impl LibraryError {
    fn new(message: Cow<'_, str>) -> LibraryError {
        LibraryError(message.into_owned())
    }

    /// An error about a file.
    fn file(path: &Path, e: impl std::fmt::Display) -> LibraryError {
        LibraryError(format!("{}: {e}", path.display()))
    }
}

type Result<T, E = LibraryError> = std::result::Result<T, E>;

/// What can be asked of the library.
#[derive(Debug, Clone, PartialEq)]
pub enum LibraryRequest {
    /// The periodicals and the single documents.
    Titles,
    /// The documents of a periodical, or one document.
    Documents(Ark),
    /// The pages of one document on disk, in order.
    DocumentPages(Ark),
    /// Delete the folders of documents, with all there is in them. What the
    /// user wrote about their pages stays, for when they are downloaded again.
    DeleteDocuments(Vec<Ark>),
    /// Delete the documents of a periodical, or one document, the same way.
    DeleteTitle(Ark),
    /// Find pages.
    Search(PageQuery),
    /// All that is known of one page.
    Page(Ark, u32),
    /// Add tags to pages, or remove them.
    Tag {
        /// Which pages.
        pages: Vec<PageSelection>,
        /// The tags.
        tags: Vec<String>,
        /// Remove them instead.
        remove: bool,
    },
    /// Write the note of a page. An empty one removes it.
    Note {
        /// The document.
        ark: Ark,
        /// The view.
        view: u32,
        /// The new note.
        text: String,
    },
    /// The collections.
    Collections,
    /// Add pages to a collection, created if needed, or remove them.
    Collect {
        /// Name of the collection.
        collection: String,
        /// Which pages.
        pages: Vec<PageSelection>,
        /// Remove them instead.
        remove: bool,
    },
    /// Delete a collection. The pages stay in the library.
    DeleteCollection(String),
    /// Write the pages of a collection to a file, one row per page.
    ExportCollection {
        /// Name of the collection.
        collection: String,
        /// CSV or JSON.
        format: CorpusFormat,
        /// The file to write.
        file: PathBuf,
        /// Replace the file if it exists.
        overwrite: bool,
    },
    /// Save what the user added (tags, notes, collections) to a file.
    Backup {
        /// The file to write, compressed if its name ends in `.gz`.
        file: PathBuf,
        /// Replace the file if it exists.
        overwrite: bool,
    },
    /// Add what a backup holds to the library.
    Restore(PathBuf),
}

/// Answer to a [`LibraryRequest`].
#[derive(Debug, Clone, PartialEq)]
pub enum LibraryAnswer {
    /// To [`LibraryRequest::Titles`].
    Titles(Vec<TitleEntry>),
    /// To [`LibraryRequest::Documents`].
    Documents(Vec<DocumentEntry>),
    /// To [`LibraryRequest::DocumentPages`].
    DocumentPages(Vec<PageHit>),
    /// To [`LibraryRequest::Search`].
    Pages(PageResults),
    /// To [`LibraryRequest::Page`].
    Page(Box<PageCard>),
    /// To [`LibraryRequest::Collections`].
    Collections(Vec<CollectionEntry>),
    /// To [`LibraryRequest::DeleteDocuments`] and
    /// [`LibraryRequest::DeleteTitle`]: the documents deleted.
    Deleted(Vec<Ark>),
    /// To the other requests that change or write something: how many entries were
    /// changed or written.
    Count(u64),
}

/// Pages of one document.
#[derive(Debug, Clone, PartialEq)]
pub struct PageSelection {
    /// The document.
    pub ark: Ark,
    /// The views.
    pub views: Vec<u32>,
}

/// Which pages to find. The criteria given must all hold; at least one is
/// needed.
#[derive(Debug, Clone, PartialEq)]
pub struct PageQuery {
    /// Words of the text of the page. `"several words"` in quotes are looked
    /// for together, and `chev*` finds what starts with it.
    pub words: String,
    /// Only in this document or periodical: an ARK, a Gallica URL, or words
    /// of the title.
    pub within: Option<String>,
    /// Only these years, inclusive.
    pub years: Option<(u16, u16)>,
    /// Only pages with this tag.
    pub tag: Option<String>,
    /// Only pages of this collection.
    pub collection: Option<String>,
    /// Position of the first result, from 1.
    pub start: u32,
    /// Number of results, [`MAX_PAGES`] at most.
    pub limit: u32,
}

impl Default for PageQuery {
    fn default() -> PageQuery {
        PageQuery {
            words: String::new(),
            within: None,
            years: None,
            tag: None,
            collection: None,
            start: 1,
            limit: DEFAULT_PAGES,
        }
    }
}

/// A periodical, or a document that is not an issue of one.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TitleEntry {
    /// ARK name.
    pub ark: String,
    /// Title.
    pub title: Option<String>,
    /// First and last year of the documents, when known.
    pub years: Option<(u16, u16)>,
    /// Documents on disk.
    pub documents: u64,
    /// Those whose download is not complete.
    pub incomplete: u64,
    /// Page images on disk.
    pub pages: u64,
}

/// A document of the library.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DocumentEntry {
    /// ARK name.
    pub ark: String,
    /// Title.
    pub title: Option<String>,
    /// Date, as the record gives it.
    pub date: Option<String>,
    /// Its folder, relative to the library.
    pub path: String,
    /// Page images on disk.
    pub pages: u64,
    /// Views the document has on Gallica.
    pub views: u32,
    /// Whether the download is complete.
    pub complete: bool,
}

/// One page of search results.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PageResults {
    /// All the results, those not listed included.
    pub total: u64,
    /// Position of the first result listed, from 1.
    pub start: u32,
    /// The results.
    pub hits: Vec<PageHit>,
}

impl PageResults {
    /// Position of the first result not listed, if there are more.
    pub fn next(&self) -> Option<u32> {
        let next = self.start.saturating_add(self.hits.len() as u32);
        (!self.hits.is_empty() && u64::from(next) <= self.total).then_some(next)
    }
}

/// A page found by a search.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PageHit {
    /// ARK name of the document.
    pub ark: String,
    /// The view. Missing when the text of a document cannot be shared out
    /// between its pages: the words are then somewhere in it.
    pub view: Option<u32>,
    /// Page number printed on the page.
    pub label: Option<String>,
    /// Title of the document.
    pub title: Option<String>,
    /// Its date.
    pub date: Option<String>,
    /// The image, or the folder without a view, relative to the library.
    pub path: String,
    /// Address on Gallica.
    pub url: String,
    /// The text around the words found, which are between brackets.
    pub excerpt: Option<String>,
}

/// All that is known of a page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PageCard {
    /// ARK name of the document.
    pub ark: String,
    /// The view.
    pub view: u32,
    /// Page number printed on the page.
    pub label: Option<String>,
    /// Title of the document.
    pub title: Option<String>,
    /// Its date.
    pub date: Option<String>,
    /// ARK name of the periodical, for an issue.
    pub periodical: Option<String>,
    /// The image, relative to the library.
    pub path: String,
    /// Address on Gallica.
    pub url: String,
    /// Size of the image in pixels.
    pub size: Option<(u32, u32)>,
    /// BLAKE3 hash of the image file.
    pub hash: String,
    /// Tags.
    pub tags: Vec<String>,
    /// Collections it is in.
    pub collections: Vec<String>,
    /// Note.
    pub note: Option<String>,
    /// The text of Gallica, if it was saved.
    pub text: Option<String>,
}

/// A named collection of pages.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CollectionEntry {
    /// Its name.
    pub name: String,
    /// Number of pages.
    pub pages: u64,
}

/// File format of an exported collection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorpusFormat {
    /// Comma separated values, with a header.
    Csv,
    /// A JSON array of objects.
    Json,
}

impl std::str::FromStr for CorpusFormat {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<CorpusFormat, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "csv" => Ok(CorpusFormat::Csv),
            "json" => Ok(CorpusFormat::Json),
            _ => Err(t!("expected csv or json").into_owned()),
        }
    }
}

/// How far a scan is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanProgress {
    /// Documents looked at.
    pub done: u64,
    /// Documents found in the folders.
    pub total: u64,
}

/// What a scan found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ScanReport {
    /// Documents in the library.
    pub documents: u64,
    /// Page images in the library.
    pub pages: u64,
    /// Documents that were new.
    pub added: u64,
    /// Documents that had changed since the last scan.
    pub updated: u64,
    /// Documents whose folder is gone.
    pub removed: u64,
    /// What could not be read, with the reason.
    pub problems: Vec<String>,
    /// The scan was stopped before the end.
    pub cancelled: bool,
}

/// What a request is about. The state holds the latest answer on each topic,
/// so that a front end can show several at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Topic {
    /// The periodicals and the single documents.
    Titles,
    /// The documents of one of them.
    Documents,
    /// The pages of a document.
    DocumentPages,
    /// The pages found by a search.
    Search,
    /// One page.
    Page,
    /// The collections.
    Collections,
    /// The latest change made, or file written.
    Change,
}

impl LibraryRequest {
    /// What the request is about.
    pub fn topic(&self) -> Topic {
        match self {
            LibraryRequest::Titles => Topic::Titles,
            LibraryRequest::Documents(_) => Topic::Documents,
            LibraryRequest::DocumentPages(_) => Topic::DocumentPages,
            LibraryRequest::Search(_) => Topic::Search,
            LibraryRequest::Page(..) => Topic::Page,
            LibraryRequest::Collections => Topic::Collections,
            LibraryRequest::Tag { .. }
            | LibraryRequest::Note { .. }
            | LibraryRequest::Collect { .. }
            | LibraryRequest::DeleteCollection(_)
            | LibraryRequest::DeleteDocuments(_)
            | LibraryRequest::DeleteTitle(_)
            | LibraryRequest::ExportCollection { .. }
            | LibraryRequest::Backup { .. }
            | LibraryRequest::Restore(_) => Topic::Change,
        }
    }

    /// `true` when what was asked before may have another answer after this.
    fn changes_the_library(&self) -> bool {
        self.topic() == Topic::Change
            && !matches!(
                self,
                LibraryRequest::ExportCollection { .. } | LibraryRequest::Backup { .. }
            )
    }
}

/// The latest request on a topic, and where it is.
#[derive(Debug, Clone)]
pub struct Asked {
    /// Its number.
    id: RequestId,
    /// The request.
    pub request: LibraryRequest,
    /// The answer is on its way.
    pub running: bool,
    /// The answer. Asking the same again keeps the one before until then.
    pub answer: Option<LibraryAnswer>,
    /// Why there is none.
    pub failure: Option<Failure>,
}

/// The library, as front ends show it.
#[derive(Debug, Clone, Default)]
pub struct LibraryState {
    /// The folder all of this is about. Starts over with another one.
    pub root: PathBuf,
    /// The latest scan.
    pub scan: Lookup<ScanReport>,
    /// How far it is.
    pub progress: ScanProgress,
    /// Its number.
    scan_id: RequestId,
    asked: BTreeMap<Topic, Asked>,
}

impl LibraryState {
    /// Forgets everything if the folder is not this one.
    pub(crate) fn enter(&mut self, root: &Path) {
        if self.root != root {
            *self = LibraryState {
                root: root.to_path_buf(),
                ..LibraryState::default()
            };
        }
    }

    /// Notes that a scan starts.
    pub(crate) fn scanning(&mut self, id: RequestId) {
        self.scan = Lookup::Running;
        self.progress = ScanProgress::default();
        self.scan_id = id;
    }

    /// `true` for the number of the latest scan.
    pub(crate) fn is_scan(&self, id: RequestId) -> bool {
        self.scan_id == id
    }

    /// Notes a request.
    pub(crate) fn ask(&mut self, id: RequestId, request: LibraryRequest) {
        let topic = request.topic();
        let answer = self
            .asked
            .remove(&topic)
            .filter(|before| before.request == request && topic != Topic::Change)
            .and_then(|before| before.answer);
        let asked = Asked {
            id,
            request,
            running: true,
            answer,
            failure: None,
        };
        self.asked.insert(topic, asked);
    }

    /// Takes in an answer, unless it is out of date. Returns the requests to
    /// make again because of it.
    pub(crate) fn answer(
        &mut self,
        id: RequestId,
        result: Result<LibraryAnswer, Failure>,
    ) -> Vec<LibraryRequest> {
        let Some(asked) = self.asked.values_mut().find(|a| a.id == id) else {
            return vec![];
        };
        asked.running = false;
        let mut deleted = vec![];
        match result {
            Ok(answer) => {
                if let LibraryAnswer::Deleted(arks) = &answer {
                    deleted.clone_from(arks);
                }
                asked.answer = Some(answer);
            }
            Err(failure) => {
                asked.answer = None;
                asked.failure = Some(failure);
                return vec![];
            }
        }
        if asked.request.changes_the_library() {
            self.forget(&deleted);
            self.to_refresh()
        } else {
            vec![]
        }
    }

    /// Forgets what was asked about documents that are no longer there.
    fn forget(&mut self, deleted: &[Ark]) {
        if deleted.is_empty() {
            return;
        }
        let gone = |name: &str| deleted.iter().any(|ark| ark.name() == name);
        self.asked.retain(|_, asked| match &asked.request {
            LibraryRequest::DocumentPages(of) | LibraryRequest::Page(of, _) => !gone(of.name()),
            // They were the last ones of their title.
            LibraryRequest::Documents(_) => match &asked.answer {
                Some(LibraryAnswer::Documents(d)) => d.iter().any(|d| !gone(&d.ark)),
                _ => true,
            },
            _ => true,
        });
    }

    /// What was asked, to be asked again once the library has changed.
    pub(crate) fn to_refresh(&self) -> Vec<LibraryRequest> {
        self.asked
            .iter()
            .filter(|(topic, _)| **topic != Topic::Change)
            .map(|(_, asked)| asked.request.clone())
            .collect()
    }

    /// The latest request on a topic.
    pub fn get(&self, topic: Topic) -> Option<&Asked> {
        self.asked.get(&topic)
    }

    /// The latest answer on a topic, once it is there: for the front ends
    /// that ask one thing and wait.
    pub fn outcome(&self, topic: Topic) -> Option<Result<LibraryAnswer, Failure>> {
        let asked = self.get(topic).filter(|asked| !asked.running)?;
        match (&asked.answer, &asked.failure) {
            (Some(answer), _) => Some(Ok(answer.clone())),
            (None, failure) => failure.clone().map(Err),
        }
    }
}

/// Address of a page on Gallica, or of the document without a view.
pub fn page_url(ark: &str, view: Option<u32>) -> String {
    let base = gallica::GALLICA_BASE_URL;
    match view {
        Some(view) => format!("{base}ark:/12148/{ark}/f{view}.item"),
        None => format!("{base}ark:/12148/{ark}"),
    }
}

/// The folder of a document, to delete it.
fn folder_of(root: &Path, store: &Store, ark: &Ark) -> Result<PathBuf> {
    let missing = || LibraryError::new(t!("%{ark} is not in the library", ark = ark.name()));
    let document = store.document(ark.name())?.ok_or_else(missing)?;
    let dir = root.join(&document.path);
    // The library may be out of date, and what is deleted does not come back:
    // it must still be the folder of this document, below the library.
    let inside = !document.path.is_empty()
        && Path::new(&document.path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)));
    let metadata = read_json::<ItemMetadata>(&dir.join(layout::METADATA_FILE));
    if !inside || !metadata.is_ok_and(|m| m.ark.name() == ark.name()) {
        return Err(LibraryError::new(t!(
            "%{folder} is not the folder of %{ark} any more: scan the library again",
            folder = dir.display(),
            ark = ark.name()
        )));
    }
    Ok(dir)
}

/// Deletes the folders of documents: none of them if one is not what the
/// library says.
fn delete_documents(root: &Path, store: &mut Store, arks: &[Ark]) -> Result<()> {
    let folders: Vec<PathBuf> = arks
        .iter()
        .map(|ark| folder_of(root, store, ark))
        .collect::<Result<_>>()?;
    let mut deleted = vec![];
    let mut failure = None;
    for (ark, dir) in arks.iter().zip(&folders) {
        if let Err(e) = std::fs::remove_dir_all(dir) {
            failure = Some(LibraryError::new(t!(
                "Could not delete %{folder}: %{error}",
                folder = dir.display(),
                error = e
            )));
            break;
        }
        deleted.push(ark.name().to_string());
        // The folder of a year, if this was the last of its issues.
        if let Some(parent) = dir.parent().filter(|parent| *parent != root) {
            let _ = std::fs::remove_dir(parent);
        }
    }
    store.remove(&deleted)?;
    failure.map_or(Ok(()), Err)
}

/// Deletes the documents of a title, and the folder of the periodical if
/// nothing else is in it.
fn delete_title(root: &Path, store: &mut Store, title: &Ark) -> Result<Vec<Ark>> {
    let documents = store.documents(title.name())?;
    // `<title>/<year>/<issue>`: a single document has no folder above it.
    let tops: BTreeSet<PathBuf> = documents
        .iter()
        .filter_map(|document| {
            let mut parts = Path::new(&document.path).components();
            let top = parts.next()?;
            parts.next().map(|_| root.join(top))
        })
        .collect();
    let arks: Vec<Ark> = documents
        .into_iter()
        .filter_map(|document| Ark::new(document.ark).ok())
        .collect();
    if arks.is_empty() {
        return Err(LibraryError::new(t!(
            "%{ark} is not in the library",
            ark = title.name()
        )));
    }
    delete_documents(root, store, &arks)?;
    for top in tops {
        let ours = [layout::PERIODICAL_FILE, layout::JOB_FILE];
        let only_ours = std::fs::read_dir(&top).is_ok_and(|entries| {
            entries
                .flatten()
                .all(|entry| ours.iter().any(|name| entry.file_name() == *name))
        });
        if only_ours {
            let _ = std::fs::remove_dir_all(&top);
        }
    }
    Ok(arks)
}

/// Answers a request on the library of an output directory, which must have
/// been scanned.
pub fn run(root: &Path, request: LibraryRequest) -> Result<LibraryAnswer> {
    let mut store = Store::open(root)?;
    Ok(match request {
        LibraryRequest::Titles => LibraryAnswer::Titles(store.titles()?),
        LibraryRequest::Documents(ark) => {
            let documents = store.documents(ark.name())?;
            if documents.is_empty() {
                return Err(LibraryError::new(t!(
                    "%{ark} is not in the library",
                    ark = ark.name()
                )));
            }
            LibraryAnswer::Documents(documents)
        }
        LibraryRequest::DeleteDocuments(arks) => {
            delete_documents(root, &mut store, &arks)?;
            LibraryAnswer::Deleted(arks)
        }
        LibraryRequest::DeleteTitle(ark) => {
            LibraryAnswer::Deleted(delete_title(root, &mut store, &ark)?)
        }
        LibraryRequest::DocumentPages(ark) => {
            LibraryAnswer::DocumentPages(store.document_pages(ark.name())?)
        }
        LibraryRequest::Search(query) => LibraryAnswer::Pages(store.search(&query)?),
        LibraryRequest::Page(ark, view) => {
            LibraryAnswer::Page(Box::new(store.page(ark.name(), view)?))
        }
        LibraryRequest::Tag {
            pages,
            tags,
            remove,
        } => {
            let tags: Vec<String> = tags
                .iter()
                .map(|t| query::clean(t))
                .filter(|t| !t.is_empty())
                .collect();
            LibraryAnswer::Count(store.tag(&pages, &tags, remove)?)
        }
        LibraryRequest::Note { ark, view, text } => {
            LibraryAnswer::Count(store.note(ark.name(), view, text.trim())?)
        }
        LibraryRequest::Collections => LibraryAnswer::Collections(store.collections()?),
        LibraryRequest::Collect {
            collection,
            pages,
            remove,
        } => {
            let name = query::clean(&collection);
            if name.is_empty() {
                return Err(LibraryError::new(t!("Give the collection a name")));
            }
            LibraryAnswer::Count(store.collect(&name, &pages, remove)?)
        }
        LibraryRequest::DeleteCollection(name) => {
            LibraryAnswer::Count(store.delete_collection(&query::clean(&name))?)
        }
        LibraryRequest::ExportCollection {
            collection,
            format,
            file,
            overwrite,
        } => {
            let rows = store.corpus(&query::clean(&collection))?;
            LibraryAnswer::Count(files::export(&rows, format, &file, overwrite)?)
        }
        LibraryRequest::Backup { file, overwrite } => {
            LibraryAnswer::Count(files::backup(&store, &file, overwrite)?)
        }
        LibraryRequest::Restore(file) => LibraryAnswer::Count(files::restore(&mut store, &file)?),
    })
}

#[cfg(test)]
mod tests;
