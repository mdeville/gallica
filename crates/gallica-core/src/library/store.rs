//! The database of the library. The only code that knows which one it is.

use std::path::Path;
use std::time::Duration;

use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, Transaction, TransactionBehavior};
use rust_i18n::t;

use super::files::{CorpusRow, Record};
use super::query::{clean, match_expression};
use super::{
    CollectionEntry, DocumentEntry, LIBRARY_FILE, LibraryError, MAX_PAGES, PageCard, PageHit,
    PageQuery, PageResults, PageSelection, Result, TitleEntry, page_url,
};
use crate::job::now_unix;

/// Changes of the schema, in order. The number applied is the `user_version`
/// of the file. Never edit one that was released: add another.
///
/// What the user adds names pages by ARK and view, not by a row of the
/// inventory: a page may leave the disk and come back.
const MIGRATIONS: [&str; 1] = ["
    CREATE TABLE documents (
        id INTEGER PRIMARY KEY,
        ark TEXT NOT NULL UNIQUE,
        title TEXT,
        date TEXT,
        year INTEGER,
        periodical TEXT,
        periodical_title TEXT,
        path TEXT NOT NULL,
        views INTEGER NOT NULL,
        complete INTEGER NOT NULL,
        variant TEXT,
        text_stamp TEXT
    );
    CREATE INDEX documents_periodical ON documents (periodical, date);
    CREATE TABLE pages (
        id INTEGER PRIMARY KEY,
        document INTEGER NOT NULL REFERENCES documents (id) ON DELETE CASCADE,
        view INTEGER NOT NULL,
        label TEXT,
        file TEXT NOT NULL,
        width INTEGER,
        height INTEGER,
        size INTEGER NOT NULL,
        modified INTEGER NOT NULL,
        hash TEXT NOT NULL,
        UNIQUE (document, view)
    );
    -- The text of a page has the id of the page; that of a document whose
    -- text is not cut in pages, minus the id of the document.
    CREATE VIRTUAL TABLE texts USING fts5 (
        body, tokenize = 'unicode61 remove_diacritics 2'
    );
    -- By document id.
    CREATE VIRTUAL TABLE titles USING fts5 (
        body, tokenize = 'unicode61 remove_diacritics 2'
    );
    CREATE TRIGGER pages_deleted AFTER DELETE ON pages BEGIN
        DELETE FROM texts WHERE rowid = old.id;
    END;
    CREATE TRIGGER documents_deleted AFTER DELETE ON documents BEGIN
        DELETE FROM texts WHERE rowid = -old.id;
        DELETE FROM titles WHERE rowid = old.id;
    END;

    CREATE TABLE tags (
        ark TEXT NOT NULL,
        view INTEGER NOT NULL,
        -- The tag as `key()` writes it: SQLite knows the case of the
        -- unaccented letters only.
        key TEXT NOT NULL,
        tag TEXT NOT NULL,
        PRIMARY KEY (ark, view, key)
    ) WITHOUT ROWID;
    CREATE INDEX tags_key ON tags (key);
    CREATE TABLE notes (
        ark TEXT NOT NULL,
        view INTEGER NOT NULL,
        text TEXT NOT NULL,
        updated_at INTEGER NOT NULL,
        PRIMARY KEY (ark, view)
    ) WITHOUT ROWID;
    CREATE TABLE collections (
        id INTEGER PRIMARY KEY,
        key TEXT NOT NULL UNIQUE,
        name TEXT NOT NULL
    );
    CREATE TABLE collection_pages (
        collection INTEGER NOT NULL REFERENCES collections (id) ON DELETE CASCADE,
        ark TEXT NOT NULL,
        view INTEGER NOT NULL,
        PRIMARY KEY (collection, ark, view)
    ) WITHOUT ROWID;
"];

impl From<rusqlite::Error> for LibraryError {
    fn from(e: rusqlite::Error) -> LibraryError {
        LibraryError::new(t!("library error: %{error}", error = e))
    }
}

/// A document of the inventory.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Document {
    pub(super) ark: String,
    pub(super) title: Option<String>,
    pub(super) date: Option<String>,
    pub(super) year: Option<u16>,
    pub(super) periodical: Option<String>,
    pub(super) periodical_title: Option<String>,
    /// Relative to the library, with `/` on every system.
    pub(super) path: String,
    pub(super) views: u32,
    pub(super) complete: bool,
    pub(super) variant: Option<String>,
    /// Tells whether the text file changed.
    pub(super) text_stamp: Option<String>,
    /// In view order.
    pub(super) pages: Vec<Page>,
}

/// A page of the inventory.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Page {
    pub(super) view: u32,
    pub(super) label: Option<String>,
    pub(super) file: String,
    /// In pixels.
    pub(super) dimensions: Option<(u32, u32)>,
    pub(super) stamp: Stamp,
    pub(super) hash: String,
}

/// Tells whether a file changed without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stamp {
    pub(super) size: i64,
    /// Milliseconds since the Unix epoch.
    pub(super) modified: i64,
}

/// The text of a document.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Text {
    /// By view.
    Pages(Vec<(u32, String)>),
    /// Not cut in pages.
    Whole(String),
}

const ADD_TAG: &str = "INSERT OR IGNORE INTO tags (ark, view, key, tag) VALUES (?1, ?2, ?3, ?4)";

/// The open database.
pub(super) struct Store {
    db: Connection,
}

impl Store {
    /// Opens the library of a folder, which must exist.
    pub(super) fn open(root: &Path) -> Result<Store> {
        if !root.join(LIBRARY_FILE).is_file() {
            return Err(LibraryError::new(t!(
                "There is no library in %{folder} yet: scan it first (library scan)",
                folder = root.display()
            )));
        }
        Store::open_or_create(root)
    }

    /// Opens the library of a folder, or starts one.
    pub(super) fn open_or_create(root: &Path) -> Result<Store> {
        // Not a URI, which a folder name could be mistaken for.
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let db = Connection::open_with_flags(root.join(LIBRARY_FILE), flags)?;
        // The journal stays the default one, which leaves a single file and
        // works on network drives.
        db.busy_timeout(Duration::from_secs(10))?;
        db.pragma_update(None, "foreign_keys", true)?;
        let mut store = Store { db };
        store.migrate()?;
        Ok(store)
    }

    fn version(db: &Connection) -> Result<usize> {
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        usize::try_from(version)
            .ok()
            .filter(|v| *v <= MIGRATIONS.len())
            .ok_or_else(|| {
                LibraryError::new(t!("The library was made by a newer version of gallica"))
            })
    }

    fn migrate(&mut self) -> Result<()> {
        if Store::version(&self.db)? == MIGRATIONS.len() {
            return Ok(());
        }
        let tx = self.write()?;
        // Another process may have been first.
        for (i, migration) in MIGRATIONS.iter().enumerate().skip(Store::version(&tx)?) {
            tx.execute_batch(migration)?;
            tx.pragma_update(None, "user_version", i as i64 + 1)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Starts a transaction that will write: it waits for its turn now
    /// rather than fail halfway.
    fn write(&mut self) -> Result<Transaction<'_>> {
        Ok(self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }

    // The inventory, for the scan.

    /// A document as the last scan left it.
    pub(super) fn document(&self, ark: &str) -> Result<Option<Document>> {
        let found = self
            .db
            .prepare_cached(
                "SELECT id, ark, title, date, year, periodical, periodical_title, path, views,
                    complete, variant, text_stamp
                 FROM documents WHERE ark = ?1",
            )?
            .query_row([ark], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    Document {
                        ark: r.get(1)?,
                        title: r.get(2)?,
                        date: r.get(3)?,
                        year: r.get(4)?,
                        periodical: r.get(5)?,
                        periodical_title: r.get(6)?,
                        path: r.get(7)?,
                        views: r.get(8)?,
                        complete: r.get(9)?,
                        variant: r.get(10)?,
                        text_stamp: r.get(11)?,
                        pages: vec![],
                    },
                ))
            })
            .optional()?;
        let Some((id, mut document)) = found else {
            return Ok(None);
        };
        document.pages = self
            .db
            .prepare_cached(
                "SELECT view, label, file, width, height, size, modified, hash
                 FROM pages WHERE document = ?1 ORDER BY view",
            )?
            .query_map([id], |r| {
                Ok(Page {
                    view: r.get(0)?,
                    label: r.get(1)?,
                    file: r.get(2)?,
                    dimensions: r.get::<_, Option<u32>>(3)?.zip(r.get(4)?),
                    stamp: Stamp {
                        size: r.get(5)?,
                        modified: r.get(6)?,
                    },
                    hash: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(document))
    }

    /// Records a document, in place of what was known of it.
    pub(super) fn put(&mut self, document: &Document, text: &Option<Text>) -> Result<()> {
        let tx = self.write()?;
        let d = document;
        let id: i64 = tx
            .prepare_cached(
                "INSERT INTO documents (ark, title, date, year, periodical, periodical_title,
                    path, views, complete, variant, text_stamp)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT (ark) DO UPDATE SET title = ?2, date = ?3, year = ?4,
                    periodical = ?5, periodical_title = ?6, path = ?7, views = ?8,
                    complete = ?9, variant = ?10, text_stamp = ?11
                 RETURNING id",
            )?
            .query_row(
                rusqlite::params![
                    d.ark,
                    d.title,
                    d.date,
                    d.year,
                    d.periodical,
                    d.periodical_title,
                    d.path,
                    d.views,
                    d.complete,
                    d.variant,
                    d.text_stamp
                ],
                |r| r.get(0),
            )?;
        let mut titles: Vec<&str> = [&d.title, &d.periodical_title]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        titles.dedup();
        tx.execute(
            "INSERT OR REPLACE INTO titles (rowid, body) VALUES (?1, ?2)",
            (id, titles.join(" ")),
        )?;
        tx.execute("DELETE FROM pages WHERE document = ?1", [id])?;
        tx.execute("DELETE FROM texts WHERE rowid = ?1", [-id])?;
        for page in &d.pages {
            tx.prepare_cached(
                "INSERT INTO pages (document, view, label, file, width, height, size, modified,
                    hash)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?
            .execute(rusqlite::params![
                id,
                page.view,
                page.label,
                page.file,
                page.dimensions.map(|d| d.0),
                page.dimensions.map(|d| d.1),
                page.stamp.size,
                page.stamp.modified,
                page.hash
            ])?;
        }
        match text {
            Some(Text::Pages(pages)) => {
                for (view, body) in pages {
                    tx.prepare_cached(
                        "INSERT INTO texts (rowid, body)
                         SELECT id, ?3 FROM pages WHERE document = ?1 AND view = ?2",
                    )?
                    .execute((id, view, body))?;
                }
            }
            Some(Text::Whole(body)) => {
                tx.execute(
                    "INSERT INTO texts (rowid, body) VALUES (?1, ?2)",
                    (-id, body),
                )?;
            }
            None => {}
        }
        tx.commit()?;
        Ok(())
    }

    /// The ARK and the folder of every document.
    pub(super) fn paths(&self) -> Result<Vec<(String, String)>> {
        let mut paths = self.db.prepare("SELECT ark, path FROM documents")?;
        let paths = paths.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(paths.collect::<rusqlite::Result<_>>()?)
    }

    /// Takes documents out of the inventory.
    pub(super) fn remove(&mut self, arks: &[String]) -> Result<()> {
        let tx = self.write()?;
        for ark in arks {
            tx.execute("DELETE FROM documents WHERE ark = ?1", [ark])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Number of documents and of pages.
    pub(super) fn totals(&self) -> Result<(u64, u64)> {
        Ok(self.db.query_row(
            "SELECT (SELECT count(*) FROM documents), (SELECT count(*) FROM pages)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    // Reading.

    pub(super) fn titles(&self) -> Result<Vec<TitleEntry>> {
        let mut titles = self.db.prepare(
            "SELECT coalesce(periodical, ark) AS name,
                max(iif(periodical IS NULL, title, coalesce(periodical_title, title))) AS title,
                min(year), max(year), count(*), sum(NOT complete),
                sum((SELECT count(*) FROM pages p WHERE p.document = d.id))
             FROM documents d GROUP BY name ORDER BY title, name",
        )?;
        let titles = titles.query_map([], |r| {
            Ok(TitleEntry {
                ark: r.get(0)?,
                title: r.get(1)?,
                years: r.get::<_, Option<u16>>(2)?.zip(r.get(3)?),
                documents: r.get(4)?,
                incomplete: r.get(5)?,
                pages: r.get(6)?,
            })
        })?;
        Ok(titles.collect::<rusqlite::Result<_>>()?)
    }

    /// The document with this ARK, or those of the periodical.
    pub(super) fn documents(&self, ark: &str) -> Result<Vec<DocumentEntry>> {
        let mut documents = self.db.prepare(
            "SELECT ark, title, date, path,
                (SELECT count(*) FROM pages p WHERE p.document = d.id), views, complete
             FROM documents d WHERE ark = ?1 OR periodical = ?1 ORDER BY date, ark",
        )?;
        let documents = documents.query_map([ark], |r| {
            Ok(DocumentEntry {
                ark: r.get(0)?,
                title: r.get(1)?,
                date: r.get(2)?,
                path: r.get(3)?,
                pages: r.get(4)?,
                views: r.get(5)?,
                complete: r.get(6)?,
            })
        })?;
        Ok(documents.collect::<rusqlite::Result<_>>()?)
    }

    /// The pages of a document, in order.
    pub(super) fn document_pages(&self, ark: &str) -> Result<Vec<PageHit>> {
        let mut pages = self.db.prepare(
            "SELECT d.ark, p.view, p.label, d.title, d.date, d.path, p.file, NULL
             FROM pages p JOIN documents d ON d.id = p.document
             WHERE d.ark = ?1 ORDER BY p.view",
        )?;
        let pages = pages.query_map([ark], hit)?;
        Ok(pages.collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn search(&self, query: &PageQuery) -> Result<PageResults> {
        let mut conditions: Vec<&str> = vec![];
        let mut params: Vec<Value> = vec![];
        let words = match_expression(&query.words);
        if words.is_none() && !query.words.trim().is_empty() {
            return Err(LibraryError::new(t!("Give the words to search for")));
        }
        if let Some(words) = &words {
            conditions.push("texts MATCH ?");
            params.push(words.clone().into());
        }
        if let Some(within) = given(&query.within) {
            let ark = gallica::Ark::parse(&within)
                .map(|a| a.name().to_string())
                .unwrap_or_default();
            match match_expression(&within) {
                // The words of a URL are not those of a title.
                Some(title) if !within.contains('/') => {
                    conditions.push(
                        "(d.ark = ? OR d.periodical = ?
                          OR d.id IN (SELECT rowid FROM titles WHERE titles MATCH ?))",
                    );
                    params.extend([ark.clone().into(), ark.into(), title.into()]);
                }
                _ => {
                    conditions.push("(d.ark = ? OR d.periodical = ?)");
                    params.extend([ark.clone().into(), ark.into()]);
                }
            }
        }
        if let Some((from, to)) = query.years {
            conditions.push("d.year BETWEEN ? AND ?");
            params.extend([i64::from(from).into(), i64::from(to).into()]);
        }
        if let Some(tag) = given(&query.tag) {
            conditions.push(
                "EXISTS (SELECT 1 FROM tags g
                 WHERE g.ark = d.ark AND g.view = p.view AND g.key = ?)",
            );
            params.push(key(&tag).into());
        }
        if let Some(name) = given(&query.collection) {
            conditions.push(
                "EXISTS (SELECT 1 FROM collection_pages c
                 WHERE c.collection = ? AND c.ark = d.ark AND c.view = p.view)",
            );
            params.push(self.collection_id(&name)?.into());
        }
        if conditions.is_empty() {
            return Err(LibraryError::new(t!("Give the words to search for")));
        }
        let (from, excerpt, order) = if words.is_some() {
            (
                "texts LEFT JOIN pages p ON p.id = texts.rowid
                 JOIN documents d ON d.id = coalesce(p.document, -texts.rowid)",
                "snippet(texts, 0, '[', ']', '…', 20)",
                "bm25(texts), d.date, d.ark, p.view",
            )
        } else {
            (
                "pages p JOIN documents d ON d.id = p.document",
                "NULL",
                "d.date, d.ark, p.view",
            )
        };
        let conditions = conditions.join(" AND ");
        let total = self.db.query_row(
            &format!("SELECT count(*) FROM {from} WHERE {conditions}"),
            rusqlite::params_from_iter(&params),
            |r| r.get(0),
        )?;
        let start = query.start.max(1);
        params.extend([
            i64::from(query.limit.clamp(1, MAX_PAGES)).into(),
            i64::from(start - 1).into(),
        ]);
        let mut hits = self.db.prepare(&format!(
            "SELECT d.ark, p.view, p.label, d.title, d.date, d.path, p.file, {excerpt}
             FROM {from} WHERE {conditions} ORDER BY {order} LIMIT ? OFFSET ?"
        ))?;
        let hits = hits.query_map(rusqlite::params_from_iter(&params), hit)?;
        Ok(PageResults {
            total,
            start,
            hits: hits.collect::<rusqlite::Result<_>>()?,
        })
    }

    pub(super) fn page(&self, ark: &str, view: u32) -> Result<PageCard> {
        let card = self
            .db
            .query_row(
                "SELECT p.label, d.title, d.date, d.periodical, d.path, p.file, p.width,
                    p.height, p.hash, (SELECT body FROM texts WHERE rowid = p.id),
                    (SELECT text FROM notes n WHERE n.ark = d.ark AND n.view = p.view)
                 FROM pages p JOIN documents d ON d.id = p.document
                 WHERE d.ark = ?1 AND p.view = ?2",
                (ark, view),
                |r| {
                    Ok(PageCard {
                        ark: ark.to_string(),
                        view,
                        label: r.get(0)?,
                        title: r.get(1)?,
                        date: r.get(2)?,
                        periodical: r.get(3)?,
                        path: joined(r.get(4)?, r.get(5)?),
                        url: page_url(ark, Some(view)),
                        size: r.get::<_, Option<u32>>(6)?.zip(r.get(7)?),
                        hash: r.get(8)?,
                        text: r.get(9)?,
                        note: r.get(10)?,
                        tags: vec![],
                        collections: vec![],
                    })
                },
            )
            .optional()?;
        let mut card = card.ok_or_else(|| absent(ark, view))?;
        card.tags = self.tags_of(ark, view)?;
        card.collections = self.strings(
            "SELECT c.name FROM collections c JOIN collection_pages p ON p.collection = c.id
             WHERE p.ark = ?1 AND p.view = ?2 ORDER BY c.key",
            (ark, view),
        )?;
        Ok(card)
    }

    fn tags_of(&self, ark: &str, view: u32) -> Result<Vec<String>> {
        self.strings(
            "SELECT tag FROM tags WHERE ark = ?1 AND view = ?2 ORDER BY key",
            (ark, view),
        )
    }

    fn strings(&self, sql: &str, params: impl rusqlite::Params) -> Result<Vec<String>> {
        let mut statement = self.db.prepare_cached(sql)?;
        let rows = statement.query_map(params, |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // What the user adds.

    /// Adds or removes tags, and says how many changed.
    pub(super) fn tag(
        &mut self,
        pages: &[PageSelection],
        tags: &[String],
        remove: bool,
    ) -> Result<u64> {
        let tx = self.write()?;
        let sql = if remove {
            "DELETE FROM tags WHERE ark = ?1 AND view = ?2 AND key = ?3"
        } else {
            for (ark, view) in each(pages) {
                must_exist(&tx, ark, view)?;
            }
            ADD_TAG
        };
        let mut changed = 0;
        for (ark, view) in each(pages) {
            for tag in tags {
                let mut statement = tx.prepare_cached(sql)?;
                changed += if remove {
                    statement.execute((ark, view, key(tag)))?
                } else {
                    statement.execute((ark, view, key(tag), tag))?
                } as u64;
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    pub(super) fn note(&mut self, ark: &str, view: u32, text: &str) -> Result<u64> {
        let tx = self.write()?;
        let changed = if text.is_empty() {
            tx.execute(
                "DELETE FROM notes WHERE ark = ?1 AND view = ?2",
                (ark, view),
            )?
        } else {
            must_exist(&tx, ark, view)?;
            tx.execute(
                "INSERT OR REPLACE INTO notes (ark, view, text, updated_at)
                 VALUES (?1, ?2, ?3, ?4)",
                (ark, view, text, now_unix() as i64),
            )?
        };
        tx.commit()?;
        Ok(changed as u64)
    }

    pub(super) fn collections(&self) -> Result<Vec<CollectionEntry>> {
        let mut collections = self.db.prepare(
            "SELECT name, (SELECT count(*) FROM collection_pages WHERE collection = id)
             FROM collections ORDER BY key",
        )?;
        let collections = collections.query_map([], |r| {
            Ok(CollectionEntry {
                name: r.get(0)?,
                pages: r.get(1)?,
            })
        })?;
        Ok(collections.collect::<rusqlite::Result<_>>()?)
    }

    fn collection_id(&self, name: &str) -> Result<i64> {
        self.db
            .query_row(
                "SELECT id FROM collections WHERE key = ?1",
                [key(name)],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| {
                LibraryError::new(t!("There is no collection named \"%{name}\"", name = name))
            })
    }

    /// Adds or removes pages, and says how many changed.
    pub(super) fn collect(
        &mut self,
        name: &str,
        pages: &[PageSelection],
        remove: bool,
    ) -> Result<u64> {
        let id = match remove {
            true => Some(self.collection_id(name)?),
            false => None,
        };
        let tx = self.write()?;
        let mut changed = 0;
        for (ark, view) in each(pages) {
            changed += if let Some(id) = id {
                tx.execute(
                    "DELETE FROM collection_pages
                     WHERE collection = ?1 AND ark = ?2 AND view = ?3",
                    (id, ark, view),
                )?
            } else {
                must_exist(&tx, ark, view)?;
                add_to_collection(&tx, name, ark, view)?
            } as u64;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Deletes a collection and says how many pages it had.
    pub(super) fn delete_collection(&mut self, name: &str) -> Result<u64> {
        let id = self.collection_id(name)?;
        let tx = self.write()?;
        let pages = tx.execute("DELETE FROM collection_pages WHERE collection = ?1", [id])?;
        tx.execute("DELETE FROM collections WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(pages as u64)
    }

    /// The pages of a collection, also those no longer on disk.
    pub(super) fn corpus(&self, name: &str) -> Result<Vec<CorpusRow>> {
        let id = self.collection_id(name)?;
        let mut rows = self.db.prepare(
            "SELECT c.ark, c.view, p.label, d.title, d.date, d.periodical, d.path, p.file,
                n.text
             FROM collection_pages c
             LEFT JOIN documents d ON d.ark = c.ark
             LEFT JOIN pages p ON p.document = d.id AND p.view = c.view
             LEFT JOIN notes n ON n.ark = c.ark AND n.view = c.view
             WHERE c.collection = ?1 ORDER BY d.date, c.ark, c.view",
        )?;
        let mut rows = rows
            .query_map([id], |r| {
                let ark: String = r.get(0)?;
                let view = r.get(1)?;
                let file: Option<String> = r.get(7)?;
                let folder: Option<String> = r.get(6)?;
                Ok(CorpusRow {
                    url: page_url(&ark, Some(view)),
                    ark,
                    view,
                    label: r.get(2)?,
                    title: r.get(3)?,
                    date: r.get(4)?,
                    periodical: r.get(5)?,
                    path: folder.zip(file).map(|(d, f)| joined(d, Some(f))),
                    tags: vec![],
                    note: r.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<CorpusRow>>>()?;
        for row in &mut rows {
            row.tags = self.tags_of(&row.ark, row.view)?;
        }
        Ok(rows)
    }

    /// Everything the user added.
    pub(super) fn records(&self) -> Result<Vec<Record>> {
        fn all(
            db: &Connection,
            sql: &str,
            record: impl Fn(&Row) -> rusqlite::Result<Record>,
        ) -> Result<Vec<Record>> {
            let mut statement = db.prepare(sql)?;
            let rows = statement.query_map([], |r| record(r))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        }
        let mut records = all(&self.db, "SELECT ark, view, tag FROM tags", |r| {
            Ok(Record::Tag {
                ark: r.get(0)?,
                view: r.get(1)?,
                tag: r.get(2)?,
            })
        })?;
        let notes = "SELECT ark, view, text, updated_at FROM notes";
        records.extend(all(&self.db, notes, |r| {
            Ok(Record::Note {
                ark: r.get(0)?,
                view: r.get(1)?,
                text: r.get(2)?,
                updated_at: r.get(3)?,
            })
        })?);
        // On its own for the collections without any page.
        let collections = "SELECT name FROM collections";
        records.extend(all(&self.db, collections, |r| {
            Ok(Record::Collection { name: r.get(0)? })
        })?);
        let pages = "SELECT c.name, p.ark, p.view FROM collection_pages p
                     JOIN collections c ON c.id = p.collection";
        records.extend(all(&self.db, pages, |r| {
            Ok(Record::Collected {
                collection: r.get(0)?,
                ark: r.get(1)?,
                view: r.get(2)?,
            })
        })?);
        Ok(records)
    }

    /// Adds records to those of the library, all or none, and says how many
    /// were new. Of two notes on a page the latest stays.
    pub(super) fn add_records(&mut self, records: &[Record]) -> Result<u64> {
        let tx = self.write()?;
        let mut changed = 0;
        for record in records {
            changed += match record {
                Record::Tag { ark, view, tag } => {
                    tx.prepare_cached(ADD_TAG)?
                        .execute((ark, view, key(tag), tag))?
                }
                Record::Note {
                    ark,
                    view,
                    text,
                    updated_at,
                } => tx
                    .prepare_cached(
                        "INSERT INTO notes (ark, view, text, updated_at) VALUES (?1, ?2, ?3, ?4)
                         ON CONFLICT (ark, view) DO UPDATE SET text = ?3, updated_at = ?4
                         WHERE updated_at < ?4",
                    )?
                    .execute((ark, view, text, updated_at))?,
                Record::Collection { name } => add_collection(&tx, name)?,
                Record::Collected {
                    collection,
                    ark,
                    view,
                } => add_to_collection(&tx, collection, ark, *view)?,
            } as u64;
        }
        tx.commit()?;
        Ok(changed)
    }
}

/// Reads the columns ark, view, label, title, date, folder, file and excerpt.
fn hit(r: &Row) -> rusqlite::Result<PageHit> {
    let ark: String = r.get(0)?;
    let view = r.get(1)?;
    Ok(PageHit {
        url: page_url(&ark, view),
        ark,
        view,
        label: r.get(2)?,
        title: r.get(3)?,
        date: r.get(4)?,
        path: joined(r.get(5)?, r.get(6)?),
        excerpt: r.get::<_, Option<String>>(7)?.map(|e| clean(&e)),
    })
}

/// The ARK name and the view of each page selected.
fn each(pages: &[PageSelection]) -> impl Iterator<Item = (&str, u32)> {
    pages
        .iter()
        .flat_map(|p| p.views.iter().map(|view| (p.ark.name(), *view)))
}

/// Puts a page in a collection, created if needed.
fn add_to_collection(db: &Connection, name: &str, ark: &str, view: u32) -> Result<usize> {
    add_collection(db, name)?;
    Ok(db
        .prepare_cached(
            "INSERT OR IGNORE INTO collection_pages (collection, ark, view)
             SELECT id, ?2, ?3 FROM collections WHERE key = ?1",
        )?
        .execute((key(name), ark, view))?)
}

fn add_collection(db: &Connection, name: &str) -> Result<usize> {
    Ok(db
        .prepare_cached("INSERT OR IGNORE INTO collections (key, name) VALUES (?1, ?2)")?
        .execute((key(name), name))?)
}

/// What the spellings of a tag, or of the name of a collection, have in
/// common: the case does not matter.
fn key(name: &str) -> String {
    name.to_lowercase()
}

/// Fails unless the page is in the inventory.
fn must_exist(db: &Connection, ark: &str, view: u32) -> Result<()> {
    let exists: bool = db
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM pages p JOIN documents d ON d.id = p.document
             WHERE d.ark = ?1 AND p.view = ?2)",
        )?
        .query_row((ark, view), |r| r.get(0))?;
    if exists {
        Ok(())
    } else {
        Err(absent(ark, view))
    }
}

fn absent(ark: &str, view: u32) -> LibraryError {
    LibraryError::new(t!(
        "View %{view} of %{ark} is not in the library",
        view = view,
        ark = ark
    ))
}

/// A criterion, unless it is blank.
fn given(criterion: &Option<String>) -> Option<String> {
    criterion.as_deref().map(clean).filter(|c| !c.is_empty())
}

/// The path of a file of a document, both as the database has them.
fn joined(folder: String, file: Option<String>) -> String {
    match file {
        Some(file) if folder.is_empty() => file,
        Some(file) => format!("{folder}/{file}"),
        None => folder,
    }
}
