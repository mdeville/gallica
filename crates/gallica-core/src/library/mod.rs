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
use std::path::{Path, PathBuf};

use gallica::Ark;
use rust_i18n::t;
use serde::Serialize;

pub use query::parse_views;
pub use scan::scan;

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

type Result<T> = std::result::Result<T, LibraryError>;

/// What can be asked of the library.
#[derive(Debug, Clone, PartialEq)]
pub enum LibraryRequest {
    /// The periodicals and the single documents.
    Titles,
    /// The documents of a periodical, or one document.
    Documents(Ark),
    /// Find pages.
    Search(PageQuery),
    /// All that is known of one page.
    Page(Ark, u32),
    /// Add tags to pages, or remove them.
    Tag {
        /// Which pages.
        pages: PageSelection,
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
        pages: PageSelection,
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
    /// To [`LibraryRequest::Search`].
    Pages(PageResults),
    /// To [`LibraryRequest::Page`].
    Page(Box<PageCard>),
    /// To [`LibraryRequest::Collections`].
    Collections(Vec<CollectionEntry>),
    /// To the requests that change or write something: how many entries were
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

/// The library, as front ends show it.
#[derive(Debug, Clone, Default)]
pub struct LibraryState {
    /// The latest scan.
    pub scan: Lookup<ScanReport>,
    /// How far it is.
    pub progress: ScanProgress,
    /// The latest answer.
    pub answer: Lookup<LibraryAnswer>,
}

/// Address of a page on Gallica, or of the document without a view.
pub fn page_url(ark: &str, view: Option<u32>) -> String {
    let base = gallica::GALLICA_BASE_URL;
    match view {
        Some(view) => format!("{base}ark:/12148/{ark}/f{view}.item"),
        None => format!("{base}ark:/12148/{ark}"),
    }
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
            LibraryAnswer::Count(store.tag(pages.ark.name(), &pages.views, &tags, remove)?)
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
            LibraryAnswer::Count(store.collect(&name, pages.ark.name(), &pages.views, remove)?)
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
