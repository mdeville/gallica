//! The files the library writes and reads: exported collections and backups.

use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use rust_i18n::t;
use serde::{Deserialize, Serialize};

use super::store::Store;
use super::{CorpusFormat, LibraryError, Result};

/// Name of the backup format, on the first line of a backup.
const FORMAT: &str = "gallica-library";
/// Its version.
const VERSION: u32 = 1;

/// A page of an exported collection.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(super) struct CorpusRow {
    pub(super) ark: String,
    pub(super) view: u32,
    pub(super) url: String,
    pub(super) title: Option<String>,
    pub(super) date: Option<String>,
    pub(super) label: Option<String>,
    pub(super) periodical: Option<String>,
    /// Missing when the page is no longer on disk.
    pub(super) path: Option<String>,
    pub(super) tags: Vec<String>,
    pub(super) note: Option<String>,
}

/// The first line of a backup.
#[derive(Debug, Serialize, Deserialize)]
struct Header {
    format: String,
    version: u32,
}

/// A line of a backup: one thing the user added.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Record {
    Tag {
        ark: String,
        view: u32,
        tag: String,
    },
    Note {
        ark: String,
        view: u32,
        text: String,
        updated_at: i64,
    },
    Collection {
        name: String,
    },
    Collected {
        collection: String,
        ark: String,
        view: u32,
    },
}

/// Writes the pages of a collection, and says how many.
pub(super) fn export(
    rows: &[CorpusRow],
    format: CorpusFormat,
    path: &Path,
    overwrite: bool,
) -> Result<u64> {
    write(path, overwrite, |file| match format {
        CorpusFormat::Json => {
            serde_json::to_writer_pretty(&mut *file, rows)?;
            writeln!(file)
        }
        CorpusFormat::Csv => {
            let mut csv = csv::Writer::from_writer(file);
            csv.write_record([
                "ark",
                "view",
                "url",
                "title",
                "date",
                "label",
                "periodical",
                "path",
                "tags",
                "note",
            ])?;
            for row in rows {
                let text = |t: &Option<String>| t.clone().unwrap_or_default();
                csv.write_record([
                    row.ark.clone(),
                    row.view.to_string(),
                    row.url.clone(),
                    text(&row.title),
                    text(&row.date),
                    text(&row.label),
                    text(&row.periodical),
                    text(&row.path),
                    row.tags.join("; "),
                    text(&row.note),
                ])?;
            }
            csv.flush()
        }
    })?;
    Ok(rows.len() as u64)
}

/// Saves what the user added, and says how many records that is.
pub(super) fn backup(store: &Store, path: &Path, overwrite: bool) -> Result<u64> {
    let records = store.records()?;
    let lines = |out: &mut dyn Write| {
        let header = Header {
            format: FORMAT.into(),
            version: VERSION,
        };
        writeln!(out, "{}", serde_json::to_string(&header)?)?;
        for record in &records {
            writeln!(out, "{}", serde_json::to_string(record)?)?;
        }
        Ok(())
    };
    let compressed = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gz"));
    write(path, overwrite, |file| {
        if compressed {
            let mut gz = GzEncoder::new(file, Compression::default());
            lines(&mut gz)?;
            gz.finish().map(|_| ())
        } else {
            lines(file)
        }
    })?;
    Ok(records.len() as u64)
}

/// Adds the records of a backup to the library, and says how many were new.
pub(super) fn restore(store: &mut Store, path: &Path) -> Result<u64> {
    let failed = |e: std::io::Error| LibraryError::file(path, e);
    let mut file = BufReader::new(File::open(path).map_err(failed)?);
    let compressed = file.fill_buf().map_err(failed)?.starts_with(&[0x1f, 0x8b]);
    let file: Box<dyn Read> = if compressed {
        Box::new(MultiGzDecoder::new(file))
    } else {
        Box::new(file)
    };
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .and_then(|line| serde_json::from_str::<Header>(&line.ok()?).ok())
        .filter(|header| header.format == FORMAT);
    match header {
        None => {
            return Err(LibraryError::file(
                path,
                t!("this is not a backup of a library"),
            ));
        }
        Some(header) if header.version > VERSION => {
            return Err(LibraryError::new(t!(
                "The library was made by a newer version of gallica"
            )));
        }
        Some(_) => {}
    }
    let mut records = vec![];
    for (i, line) in lines.enumerate() {
        let line = line.map_err(failed)?;
        if line.trim().is_empty() {
            continue;
        }
        let record = serde_json::from_str(&line).map_err(|e| {
            // The header is line 1.
            LibraryError::file(path, t!("line %{line}: %{error}", line = i + 2, error = e))
        })?;
        records.push(record);
    }
    store.add_records(&records)
}

/// Writes a file through a temporary one, so that a failure never leaves
/// half of it nor spoils the one it was to replace.
fn write(
    path: &Path,
    overwrite: bool,
    contents: impl FnOnce(&mut BufWriter<File>) -> std::io::Result<()>,
) -> Result<()> {
    if !overwrite && path.exists() {
        return Err(LibraryError::file(path, t!("the file exists already")));
    }
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let written = File::create(&part).and_then(|file| {
        let mut file = BufWriter::new(file);
        contents(&mut file)?;
        file.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&part, path)
    });
    written.map_err(|e| {
        let _ = std::fs::remove_file(&part);
        LibraryError::file(path, e)
    })
}
