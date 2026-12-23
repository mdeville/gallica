//! From the folders of the downloads (see [`crate::layout`]) to the
//! inventory of the library.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use gallica::document::Pagination;
use rust_i18n::t;
use walkdir::WalkDir;

use super::store::{Document, Page, Stamp, Store, Text};
use super::{LibraryError, Result, ScanProgress, ScanReport};
use crate::job::{DoneMarker, ItemMetadata, PeriodicalFile, read_json};
use crate::layout;

/// Depth of `metadata.json` in a dated issue, the deepest there is:
/// periodical, year, issue, file.
const MAX_DEPTH: usize = 4;

/// A document folder.
struct Found {
    dir: PathBuf,
    metadata: ItemMetadata,
    periodical: Option<PeriodicalFile>,
    complete: bool,
    /// The images, by view.
    images: BTreeMap<u32, (String, Stamp)>,
}

impl Found {
    /// Which of two copies of a document is the better one.
    fn rank(&self) -> (bool, usize) {
        (self.complete, self.images.len())
    }
}

/// Brings the inventory of the library of a folder up to date, starting the
/// library if there is none. Images that did not change since the last scan
/// are not read again. `cancelled` is asked between two documents.
pub fn scan(
    root: &Path,
    cancelled: impl Fn() -> bool,
    progress: impl Fn(ScanProgress),
) -> Result<ScanReport> {
    if !root.is_dir() {
        return Err(LibraryError::new(t!(
            "The folder %{folder} does not exist",
            folder = root.display()
        )));
    }
    let mut store = Store::open_or_create(root)?;
    let mut report = ScanReport::default();
    // Folders that could not be read: what they held may still be there.
    let mut unread = vec![];
    let found = find(root, &cancelled, &mut unread, &mut report.problems);

    let total = found.len() as u64;
    progress(ScanProgress { done: 0, total });
    let mut seen = HashSet::new();
    for (done, (ark, found)) in (1..).zip(found) {
        if cancelled() {
            break;
        }
        let known = store.document(&ark)?;
        match describe(root, &found, known.as_ref()) {
            Ok((document, text)) => {
                if known.as_ref() != Some(&document) {
                    store.put(&document, &text)?;
                    match known {
                        Some(_) => report.updated += 1,
                        None => report.added += 1,
                    }
                }
            }
            Err(e) => report.problems.push(e.to_string()),
        }
        seen.insert(ark);
        progress(ScanProgress { done, total });
    }
    report.cancelled = cancelled();

    if !report.cancelled {
        let gone: Vec<String> = store
            .paths()?
            .into_iter()
            .filter(|(ark, path)| {
                let dir = root.join(path);
                !seen.contains(ark) && !unread.iter().any(|unread| dir.starts_with(unread))
            })
            .map(|(ark, _)| ark)
            .collect();
        store.remove(&gone)?;
        report.removed = gone.len() as u64;
    }
    (report.documents, report.pages) = store.totals()?;
    Ok(report)
}

/// The document folders by ARK, in the order of the paths.
fn find(
    root: &Path,
    cancelled: &impl Fn() -> bool,
    unread: &mut Vec<PathBuf>,
    problems: &mut Vec<String>,
) -> Vec<(String, Found)> {
    let mut periodicals: HashMap<PathBuf, Option<PeriodicalFile>> = HashMap::new();
    let mut found: Vec<(String, Found)> = vec![];
    let mut index: HashMap<String, usize> = HashMap::new();
    let entries = WalkDir::new(root)
        .min_depth(1)
        .max_depth(MAX_DEPTH)
        .follow_links(true)
        .sort_by_file_name()
        .into_iter()
        // Those are the images on their way, and what other programs hide.
        .filter_entry(|e| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.'));
    for entry in entries {
        if cancelled() {
            break;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                unread.push(e.path().unwrap_or(root).to_path_buf());
                problems.push(e.to_string());
                continue;
            }
        };
        if entry.depth() < 2 || entry.file_name() != layout::METADATA_FILE {
            continue;
        }
        let Some(dir) = entry.path().parent().map(Path::to_path_buf) else {
            continue;
        };
        // The periodical is described at the top of its folder.
        let top = entry
            .path()
            .ancestors()
            .nth(entry.depth() - 1)
            .unwrap_or(&dir);
        let periodical = periodicals
            .entry(top.to_path_buf())
            .or_insert_with(|| read_json(&top.join(layout::PERIODICAL_FILE)).ok())
            .clone();
        let read = read_json(entry.path())
            .and_then(|metadata: ItemMetadata| Ok((metadata, images_of(&dir)?)));
        let (metadata, images) = match read {
            Ok(read) => read,
            Err(e) => {
                problems.push(format!("{}: {e}", entry.path().display()));
                unread.push(dir);
                continue;
            }
        };
        let ark = metadata.ark.name().to_string();
        let copy = Found {
            complete: read_json::<DoneMarker>(&dir.join(layout::DONE_FILE)).is_ok(),
            dir,
            metadata,
            periodical,
            images,
        };
        // An issue can be there twice: in its periodical and by itself.
        match index.get(&ark) {
            Some(&i) => {
                if copy.rank() > found[i].1.rank() {
                    found[i].1 = copy;
                }
            }
            None => {
                index.insert(ark.clone(), found.len());
                found.push((ark, copy));
            }
        }
    }
    found
}

/// The images of a folder, by view.
fn images_of(dir: &Path) -> std::io::Result<BTreeMap<u32, (String, Stamp)>> {
    let mut images: BTreeMap<u32, (String, Stamp)> = BTreeMap::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(view) = layout::view_of_file_name(&name) else {
            continue;
        };
        let stamp = stamp(&entry.path())?;
        // Of two formats of a view, the latest.
        let latest = images
            .get(&view)
            .is_none_or(|(other, s)| (s.modified, other) < (stamp.modified, &name));
        if latest {
            images.insert(view, (name, stamp));
        }
    }
    Ok(images)
}

fn stamp(path: &Path) -> std::io::Result<Stamp> {
    let metadata = std::fs::metadata(path)?;
    let modified = metadata.modified()?;
    Ok(Stamp {
        size: metadata.len() as i64,
        modified: modified
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64),
    })
}

/// What the library records of a folder. Reads the images that are not as
/// `known` has them. The text comes with it whenever there is one, as it goes
/// with the pages.
fn describe(
    root: &Path,
    found: &Found,
    known: Option<&Document>,
) -> Result<(Document, Option<Text>)> {
    let Found { dir, metadata, .. } = found;
    let record = &metadata.record;
    let labels: HashMap<u32, &str> = metadata
        .pagination
        .pages
        .iter()
        .filter(|p| p.is_numbered())
        .filter_map(|p| Some((p.order, p.label.as_deref()?)))
        .collect();
    let mut pages = vec![];
    for (view, (file, stamp)) in &found.images {
        let same = known
            .and_then(|d| d.pages.iter().find(|p| p.view == *view))
            .filter(|p| p.file == *file && p.stamp == *stamp);
        let (dimensions, hash) = match same {
            Some(page) => (page.dimensions, page.hash.clone()),
            None => {
                let path = dir.join(file);
                let image = std::fs::read(&path).map_err(|e| LibraryError::file(&path, e))?;
                (
                    dimensions(&image),
                    blake3::hash(&image).to_hex().to_string(),
                )
            }
        };
        pages.push(Page {
            view: *view,
            label: labels.get(view).map(|l| l.to_string()),
            file: file.clone(),
            dimensions,
            stamp: *stamp,
            hash,
        });
    }
    let text_path = dir.join(layout::TEXT_FILE);
    let text_stamp = stamp(&text_path)
        .ok()
        .map(|s| format!("{} {}", s.size, s.modified));
    let date = record.date.clone().or_else(|| first(&record.dc.dates));
    let periodical = found.periodical.as_ref();
    let document = Document {
        ark: metadata.ark.name().to_string(),
        title: record.title.clone().or_else(|| first(&record.dc.titles)),
        year: date.as_deref().and_then(year_of),
        date,
        periodical: periodical
            .map(|p| p.ark.name().to_string())
            .or_else(|| Some(record.dc.periodical_ark()?.name().to_string())),
        periodical_title: periodical.and_then(|p| p.title.clone()),
        path: relative(root, dir),
        views: metadata.pagination.view_count(),
        complete: found.complete,
        variant: metadata.variant.map(|v| v.to_string()),
        text_stamp,
        pages,
    };
    // Only read when it is going to be recorded.
    let text = if document.text_stamp.is_some() && known != Some(&document) {
        let bytes = std::fs::read(&text_path).map_err(|e| LibraryError::file(&text_path, e))?;
        cut(&String::from_utf8_lossy(&bytes), &metadata.pagination)
    } else {
        None
    };
    Ok((document, text))
}

fn first(values: &[String]) -> Option<String> {
    values.first().cloned()
}

/// The size of an image, from its header.
fn dimensions(image: &[u8]) -> Option<(u32, u32)> {
    let size = imagesize::blob_size(image).ok()?;
    Some((size.width.try_into().ok()?, size.height.try_into().ok()?))
}

/// The first year of a date such as `1914-03-26`, `1905-1914` or `[1850]`.
fn year_of(date: &str) -> Option<u16> {
    date.split(|c: char| !c.is_ascii_digit())
        .find(|digits| digits.len() == 4)?
        .parse()
        .ok()
}

/// Cuts the text of Gallica in pages: a form feed stands between two views.
/// Now and then one is missing, which shifts the pages after it. The text is
/// then kept whole: better no page number than a wrong one.
fn cut(text: &str, pagination: &Pagination) -> Option<Text> {
    if text.trim().is_empty() {
        return None;
    }
    let parts: Vec<&str> = text.split('\u{c}').collect();
    let views: Vec<u32> = if pagination.pages.is_empty() {
        (1..=pagination.view_count()).collect()
    } else {
        pagination.pages.iter().map(|p| p.order).collect()
    };
    if parts.len() != views.len() {
        return Some(Text::Whole(text.to_string()));
    }
    let pages = views
        .into_iter()
        .zip(parts)
        .filter(|(_, part)| !part.trim().is_empty())
        .map(|(view, part)| (view, part.trim().to_string()))
        .collect();
    Some(Text::Pages(pages))
}

/// A path inside the library, with `/` on every system so that the library
/// can move from one to another.
fn relative(root: &Path, dir: &Path) -> String {
    let inside = dir.strip_prefix(root).unwrap_or(dir);
    inside
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn years() {
        assert_eq!(year_of("1914-03-26"), Some(1914));
        assert_eq!(year_of("[1850-1860]"), Some(1850));
        assert_eq!(year_of("18.."), None);
    }
}
