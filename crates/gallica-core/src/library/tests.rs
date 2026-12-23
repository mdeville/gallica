//! The library on folders laid out as the engine does, from the answers of
//! Gallica saved for the SDK.

use std::cell::Cell;
use std::fs;

use gallica::document::{parse_oai_record, parse_pagination};
use tempfile::TempDir;

use super::*;
use crate::job::{DoneMarker, ItemMetadata, PeriodicalFile, write_json};
use crate::settings::VariantSpec;

const PERIODICAL: &str = "cb327110547 - Les Belles images";
const ISSUE: &str = "bpt6k961263c";
const FOLDER: &str = "cb327110547 - Les Belles images/1921/1921-11-03 bpt6k961263c";

fn fixture(name: &str) -> String {
    fs::read_to_string(Path::new("../gallica/tests/fixtures/real").join(name)).unwrap()
}

fn ark(name: &str) -> Ark {
    Ark::new(name).unwrap()
}

/// A PNG of this size, as far as its header goes. `seed` tells two apart.
fn image(width: u32, height: u32, seed: u8) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(width.to_be_bytes());
    png.extend(height.to_be_bytes());
    png.extend([8, 2, 0, 0, 0, seed]);
    png
}

/// Writes a document of 8 views in a folder, with images of the first ones.
fn document(root: &Path, folder: &str, name: &str, date: &str, images: u32) {
    let dir = root.join(folder);
    fs::create_dir_all(&dir).unwrap();
    let mut record = parse_oai_record(&fixture("oairecord.xml")).unwrap();
    record.date = Some(date.into());
    let metadata = ItemMetadata {
        ark: ark(name),
        record,
        pagination: parse_pagination(&fixture("pagination.xml")).unwrap(),
        variant: Some(VariantSpec::HighRes),
    };
    write_json(&dir.join(crate::layout::METADATA_FILE), &metadata).unwrap();
    for view in 1..=images {
        fs::write(
            dir.join(format!("f{view:04}.jpg")),
            image(1024, 1536, view as u8),
        )
        .unwrap();
    }
    if images == 8 {
        done(&dir, name);
    }
}

fn done(dir: &Path, name: &str) {
    let marker = DoneMarker {
        ark: ark(name),
        variant: VariantSpec::HighRes,
        views: 8,
        text: true,
        finished_at: 0,
    };
    write_json(&dir.join(crate::layout::DONE_FILE), &marker).unwrap();
}

/// A library with one issue of a periodical.
fn library() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    document(root.path(), FOLDER, ISSUE, "1921-11-03", 8);
    write_json(
        &root.path().join(PERIODICAL).join("periodical.json"),
        &PeriodicalFile {
            ark: ark("cb327110547"),
            title: Some("Les Belles images".into()),
            years: vec![1921],
            total_issues: None,
        },
    )
    .unwrap();
    root
}

/// The text of the issue, one part per page.
fn write_text(root: &TempDir, parts: &[&str]) {
    let path = root.path().join(FOLDER).join(crate::layout::TEXT_FILE);
    fs::write(path, parts.join("\u{c}")).unwrap();
}

fn rescan(root: &TempDir) -> ScanReport {
    scan(root.path(), || false, |_| {}).unwrap()
}

fn ask(root: &TempDir, request: LibraryRequest) -> LibraryAnswer {
    run(root.path(), request).unwrap()
}

fn count(root: &TempDir, request: LibraryRequest) -> u64 {
    match ask(root, request) {
        LibraryAnswer::Count(count) => count,
        other => panic!("{other:?}"),
    }
}

fn find(root: &TempDir, query: PageQuery) -> Vec<(String, Option<u32>)> {
    match ask(root, LibraryRequest::Search(query)) {
        LibraryAnswer::Pages(results) => {
            assert_eq!(results.total, results.hits.len() as u64);
            results.hits.into_iter().map(|h| (h.ark, h.view)).collect()
        }
        other => panic!("{other:?}"),
    }
}

/// The views of the issue where the words are.
fn views(root: &TempDir, words: &str) -> Vec<Option<u32>> {
    let query = PageQuery {
        words: words.into(),
        ..PageQuery::default()
    };
    find(root, query)
        .into_iter()
        .map(|(_, view)| view)
        .collect()
}

fn card(root: &TempDir, view: u32) -> PageCard {
    match ask(root, LibraryRequest::Page(ark(ISSUE), view)) {
        LibraryAnswer::Page(card) => *card,
        other => panic!("{other:?}"),
    }
}

fn selection(views: &[u32]) -> PageSelection {
    PageSelection {
        ark: ark(ISSUE),
        views: views.to_vec(),
    }
}

fn tag(root: &TempDir, views: &[u32], tag: &str, remove: bool) -> u64 {
    let request = LibraryRequest::Tag {
        pages: vec![selection(views)],
        tags: vec![tag.into()],
        remove,
    };
    count(root, request)
}

fn collect(root: &TempDir, name: &str, views: &[u32]) -> u64 {
    let request = LibraryRequest::Collect {
        collection: name.into(),
        pages: vec![selection(views)],
        remove: false,
    };
    count(root, request)
}

fn note(root: &TempDir, view: u32, text: &str) -> u64 {
    let request = LibraryRequest::Note {
        ark: ark(ISSUE),
        view,
        text: text.into(),
    };
    count(root, request)
}

#[test]
fn scans_the_folders() {
    let root = library();
    document(
        root.path(),
        "bpt6k961287k - Les Belles images",
        "bpt6k961287k",
        "1923-08-16",
        3,
    );
    // Neither the images on their way nor half a file are pages.
    let staging = root.path().join(FOLDER).join(".replacing-full");
    fs::create_dir(&staging).unwrap();
    fs::write(staging.join("f0001.jpg"), "x").unwrap();
    fs::write(root.path().join(FOLDER).join("f0009.jpg.part"), "x").unwrap();

    let steps = Cell::new(0);
    let report = scan(
        root.path(),
        || false,
        |p| {
            assert_eq!((p.done, p.total), (steps.get(), 2));
            steps.set(steps.get() + 1);
        },
    )
    .unwrap();
    assert_eq!(steps.get(), 3);
    let expected = ScanReport {
        documents: 2,
        pages: 11,
        added: 2,
        ..ScanReport::default()
    };
    assert_eq!(report, expected);

    let LibraryAnswer::Documents(documents) =
        ask(&root, LibraryRequest::Documents(ark("cb327110547")))
    else {
        panic!()
    };
    // Both records name the periodical.
    assert_eq!(documents.len(), 2);
    assert_eq!(documents[0].path, FOLDER);
    assert_eq!(documents[0].date.as_deref(), Some("1921-11-03"));
    assert!(documents[0].complete);
    assert_eq!((documents[1].pages, documents[1].views), (3, 8));
    assert!(!documents[1].complete);

    let LibraryAnswer::Titles(titles) = ask(&root, LibraryRequest::Titles) else {
        panic!()
    };
    assert_eq!(titles.len(), 1);
    assert_eq!(titles[0].ark, "cb327110547");
    assert_eq!(titles[0].title.as_deref(), Some("Les Belles images"));
    assert_eq!(titles[0].years, Some((1921, 1923)));
    assert_eq!((titles[0].documents, titles[0].incomplete), (2, 1));

    let card = card(&root, 2);
    assert_eq!(card.path, format!("{FOLDER}/f0002.jpg"));
    assert_eq!(card.size, Some((1024, 1536)));
    assert_eq!(
        card.hash,
        blake3::hash(&image(1024, 1536, 2)).to_hex().as_str()
    );
    assert_eq!(
        card.url,
        "https://gallica.bnf.fr/ark:/12148/bpt6k961263c/f2.item"
    );
}

#[test]
fn a_scan_only_records_changes() {
    let root = library();
    rescan(&root);
    let again = rescan(&root);
    assert_eq!((again.added, again.updated, again.removed), (0, 0, 0));

    let page = root.path().join(FOLDER).join("f0002.jpg");
    fs::write(&page, image(512, 768, 200)).unwrap();
    let before = card(&root, 2);
    let after = rescan(&root);
    assert_eq!((after.added, after.updated), (0, 1));
    assert_eq!(card(&root, 2).size, Some((512, 768)));
    assert_ne!(card(&root, 2).hash, before.hash);

    // The text can come later.
    assert!(views(&root, "lion").is_empty());
    write_text(&root, &["", "le lion", "", "", "", "", "", ""]);
    assert_eq!(rescan(&root).updated, 1);
    assert_eq!(views(&root, "lion"), [Some(2)]);
    fs::remove_file(&page).unwrap();
    rescan(&root);
    assert!(views(&root, "lion").is_empty());
}

#[test]
fn what_the_user_adds_outlives_the_folders() {
    let root = library();
    rescan(&root);
    assert_eq!(tag(&root, &[1, 2], "Moyen Âge", false), 2);
    assert_eq!(note(&root, 1, "à revoir"), 1);
    collect(&root, "Corpus", &[1]);

    let away = tempfile::tempdir().unwrap();
    let kept = away.path().join("issue");
    let folder = root.path().join(FOLDER);
    fs::rename(&folder, &kept).unwrap();
    let report = rescan(&root);
    assert_eq!((report.documents, report.pages, report.removed), (0, 0, 1));
    assert!(run(root.path(), LibraryRequest::Page(ark(ISSUE), 1)).is_err());

    fs::rename(&kept, &folder).unwrap();
    assert_eq!(rescan(&root).added, 1);
    let card = card(&root, 1);
    assert_eq!(card.tags, ["Moyen Âge"]);
    assert_eq!(card.note.as_deref(), Some("à revoir"));
    assert_eq!(card.collections, ["Corpus"]);
}

#[test]
fn a_folder_that_cannot_be_read_is_not_a_folder_gone() {
    let root = library();
    rescan(&root);
    let metadata = root.path().join(FOLDER).join("metadata.json");
    fs::write(metadata, "{").unwrap();
    let report = rescan(&root);
    assert_eq!(report.problems.len(), 1);
    assert_eq!((report.documents, report.removed), (1, 0));
}

#[test]
fn a_cancelled_scan_removes_nothing() {
    let root = library();
    rescan(&root);
    fs::remove_dir_all(root.path().join(FOLDER)).unwrap();
    let report = scan(root.path(), || true, |_| {}).unwrap();
    assert!(report.cancelled);
    assert_eq!(report.documents, 1);
}

#[test]
fn of_two_copies_the_complete_one_stays() {
    let root = library();
    // Comes first in the order of the names.
    let single = "bpt6k961263c - Les Belles images";
    document(root.path(), single, ISSUE, "1921-11-03", 2);
    assert_eq!(rescan(&root).pages, 8);
    assert_eq!(card(&root, 1).path, format!("{FOLDER}/f0001.jpg"));
    let again = rescan(&root);
    assert_eq!((again.added, again.updated), (0, 0));
}

#[test]
fn finds_french_words() {
    let root = library();
    write_text(
        &root,
        &[
            "L’enfant déguisé en page",
            "Les enfants de la forêt",
            "BÉCASSINE chez les chevaux",
            "Une sœur du Moyen Âge",
            "Le moyen de changer d'âge",
            "",
            "",
            "",
        ],
    );
    rescan(&root);
    assert_eq!(views(&root, "l'enfant").len(), 2);
    assert_eq!(views(&root, "enfants").len(), 2);
    assert_eq!(views(&root, "foret"), [Some(2)]);
    assert_eq!(views(&root, "Becassine cheval"), [Some(3)]);
    assert_eq!(views(&root, "soeurs"), [Some(4)]);
    assert_eq!(views(&root, "moyen âge").len(), 2);
    assert_eq!(views(&root, "\"moyen age\""), [Some(4)]);
    assert_eq!(views(&root, "bécas*"), [Some(3)]);
    assert!(views(&root, "bécas").is_empty());

    let query = PageQuery {
        words: "becassine".into(),
        ..PageQuery::default()
    };
    let LibraryAnswer::Pages(results) = ask(&root, LibraryRequest::Search(query)) else {
        panic!()
    };
    let excerpt = results.hits[0].excerpt.as_deref();
    assert_eq!(excerpt, Some("[BÉCASSINE] chez les chevaux"));
}

#[test]
fn a_text_that_lost_a_page_gives_no_page() {
    let root = library();
    write_text(
        &root,
        &["un", "deux", "trois", "quatre", "cinq", "six", "sept"],
    );
    rescan(&root);
    assert_eq!(views(&root, "quatre"), [None]);
    // Once it is whole.
    write_text(
        &root,
        &["un", "deux", "", "trois", "quatre", "cinq", "six", "sept"],
    );
    rescan(&root);
    assert_eq!(views(&root, "quatre"), [Some(5)]);
}

#[test]
fn filters_and_pages_of_results() {
    let root = library();
    let other = "bpt6k961287k - Les Belles images";
    document(root.path(), other, "bpt6k961287k", "1923-08-16", 8);
    rescan(&root);
    tag(&root, &[2, 3], "Moyen Âge", false);
    collect(&root, "Corpus", &[3, 4]);
    let all = PageQuery {
        limit: MAX_PAGES,
        ..PageQuery::default()
    };
    let within = |within: &str| PageQuery {
        within: Some(within.into()),
        ..all.clone()
    };
    for (both, criterion) in [
        (16, "cb327110547"),
        (16, "belles image"),
        (8, "bpt6k961287k"),
        (8, "https://gallica.bnf.fr/ark:/12148/bpt6k961287k/f3.item"),
        (0, "suzette"),
    ] {
        assert_eq!(find(&root, within(criterion)).len(), both, "{criterion}");
    }
    let years = PageQuery {
        years: Some((1922, 1923)),
        ..all.clone()
    };
    assert_eq!(find(&root, years).len(), 8);
    let tagged = PageQuery {
        tag: Some("moyen âge".into()),
        ..all.clone()
    };
    let both = PageQuery {
        collection: Some("corpus".into()),
        ..tagged.clone()
    };
    assert_eq!(find(&root, tagged).len(), 2);
    assert_eq!(find(&root, both), [(ISSUE.to_string(), Some(3))]);

    let last = PageQuery {
        start: 15,
        limit: 10,
        ..within("belles images")
    };
    let first = PageQuery {
        start: 1,
        ..last.clone()
    };
    let page = |query| match ask(&root, LibraryRequest::Search(query)) {
        LibraryAnswer::Pages(results) => (results.total, results.hits.len(), results.next()),
        other => panic!("{other:?}"),
    };
    assert_eq!(page(first), (16, 10, Some(11)));
    assert_eq!(page(last), (16, 2, None));

    // Nothing asked, or nothing that is a word.
    for words in ["", "?!"] {
        let query = PageQuery {
            words: words.into(),
            ..PageQuery::default()
        };
        assert!(run(root.path(), LibraryRequest::Search(query)).is_err());
    }
}

#[test]
fn tags_notes_and_collections_change() {
    let root = library();
    rescan(&root);
    assert_eq!(tag(&root, &[1, 2], "Héroïne", false), 2);
    assert_eq!(tag(&root, &[2, 3], "HÉROÏNE", false), 1);
    assert_eq!(tag(&root, &[1], "héroïne", true), 1);
    assert!(card(&root, 1).tags.is_empty());
    assert_eq!(card(&root, 2).tags, ["Héroïne"]);
    // All or none.
    let wrong = LibraryRequest::Tag {
        pages: vec![selection(&[1, 99])],
        tags: vec!["x".into()],
        remove: false,
    };
    assert!(run(root.path(), wrong).is_err());
    assert!(card(&root, 1).tags.is_empty());

    note(&root, 1, " une note ");
    note(&root, 1, "une autre");
    assert_eq!(card(&root, 1).note.as_deref(), Some("une autre"));
    assert_eq!(note(&root, 1, ""), 1);
    assert_eq!(card(&root, 1).note, None);

    assert_eq!(collect(&root, "Récits", &[1, 2]), 2);
    assert_eq!(collect(&root, "RÉCITS", &[2, 3]), 1);
    let removal = LibraryRequest::Collect {
        collection: "récits".into(),
        pages: vec![selection(&[1])],
        remove: true,
    };
    assert_eq!(count(&root, removal), 1);
    let LibraryAnswer::Collections(collections) = ask(&root, LibraryRequest::Collections) else {
        panic!()
    };
    assert_eq!((&*collections[0].name, collections[0].pages), ("Récits", 2));
    let deletion = LibraryRequest::DeleteCollection("récits".into());
    assert_eq!(count(&root, deletion.clone()), 2);
    assert!(run(root.path(), deletion).is_err());
}

#[test]
fn exports_a_collection() {
    let root = library();
    rescan(&root);
    collect(&root, "Corpus", &[2, 8]);
    tag(&root, &[2], "a", false);
    tag(&root, &[2], "b", false);
    note(&root, 2, "dit « oui », \"non\"\npuis rien");
    fs::remove_file(root.path().join(FOLDER).join("f0008.jpg")).unwrap();
    rescan(&root);

    let export = |format, name: &str, overwrite| {
        let request = LibraryRequest::ExportCollection {
            collection: "corpus".into(),
            format,
            file: root.path().join(name),
            overwrite,
        };
        run(root.path(), request)
    };
    let written = export(CorpusFormat::Csv, "c.csv", false).unwrap();
    assert_eq!(written, LibraryAnswer::Count(2));
    let mut csv = csv::Reader::from_path(root.path().join("c.csv")).unwrap();
    let rows: Vec<csv::StringRecord> = csv.records().map(|r| r.unwrap()).collect();
    assert_eq!(&rows[0][1], "2");
    assert_eq!(&rows[0][8], "a; b");
    assert_eq!(&rows[0][9], "dit « oui », \"non\"\npuis rien");
    // The page that left the disk is still in the corpus.
    assert_eq!((&rows[1][1], &rows[1][7]), ("8", ""));
    assert!(rows[1][2].ends_with("bpt6k961263c/f8.item"));

    export(CorpusFormat::Json, "c.json", false).unwrap();
    let json = fs::read_to_string(root.path().join("c.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json[0]["tags"], serde_json::json!(["a", "b"]));

    assert!(export(CorpusFormat::Json, "c.csv", false).is_err());
    assert!(export(CorpusFormat::Json, "c.csv", true).is_ok());
}

#[test]
fn a_backup_restores_another_library() {
    let root = library();
    rescan(&root);
    tag(&root, &[1, 2], "Moyen Âge", false);
    collect(&root, "Corpus", &[1]);
    let empty = LibraryRequest::Collect {
        collection: "Vide".into(),
        pages: vec![selection(&[])],
        remove: false,
    };
    ask(&root, empty);
    note(&root, 1, "première");
    for name in ["b.jsonl", "b.jsonl.gz"] {
        let file = root.path().join(name);
        let backup = LibraryRequest::Backup {
            file: file.clone(),
            overwrite: false,
        };
        let written = count(&root, backup.clone());
        assert!(run(root.path(), backup).is_err(), "written over");

        let other = library();
        rescan(&other);
        assert_eq!(
            count(&other, LibraryRequest::Restore(file.clone())),
            written
        );
        assert_eq!(card(&other, 1).tags, ["Moyen Âge"]);
        assert_eq!(card(&other, 1).collections, ["Corpus"]);
        assert_eq!(card(&other, 1).note.as_deref(), Some("première"));
        assert_eq!(count(&other, LibraryRequest::Restore(file)), 0);
    }
    let gz = fs::read(root.path().join("b.jsonl.gz")).unwrap();
    assert_eq!(gz[..2], [0x1f, 0x8b]);
}

#[test]
fn a_restore_keeps_the_latest_note_and_refuses_the_rest() {
    let root = library();
    rescan(&root);
    note(&root, 1, "à jour");
    let file = root.path().join("b.jsonl");
    let header = r#"{"format":"gallica-library","version":1}"#;
    let line = |at: u64, text: &str| {
        format!(r#"{{"type":"note","ark":"{ISSUE}","view":1,"text":"{text}","updated_at":{at}}}"#)
    };
    let restore = |contents: String| {
        fs::write(&file, contents).unwrap();
        run(root.path(), LibraryRequest::Restore(file.clone()))
    };
    restore(format!("{header}\n{}\n", line(1, "ancienne"))).unwrap();
    assert_eq!(card(&root, 1).note.as_deref(), Some("à jour"));
    let later = line(crate::job::now_unix() + 60, "plus récente");
    // A line that cannot be read: nothing is taken.
    assert!(restore(format!("{header}\n{later}\n{{}}\n")).is_err());
    assert_eq!(card(&root, 1).note.as_deref(), Some("à jour"));
    restore(format!("{header}\n{later}\n")).unwrap();
    assert_eq!(card(&root, 1).note.as_deref(), Some("plus récente"));

    assert!(restore("{}\n".into()).is_err());
    assert!(restore(header.replace(":1", ":2")).is_err());
}

#[test]
fn refuses_what_is_not_there() {
    let root = tempfile::tempdir().unwrap();
    assert!(run(root.path(), LibraryRequest::Titles).is_err());
    // Asking does not start a library.
    assert!(!root.path().join(LIBRARY_FILE).exists());
    assert!(scan(&root.path().join("absent"), || false, |_| {}).is_err());
    assert_eq!(rescan(&root), ScanReport::default());

    let db = rusqlite::Connection::open(root.path().join(LIBRARY_FILE)).unwrap();
    db.pragma_update(None, "user_version", 99).unwrap();
    let error = run(root.path(), LibraryRequest::Titles).unwrap_err();
    assert!(error.to_string().contains("newer"));
}

#[test]
fn selects_pages_of_several_documents() {
    let root = library();
    let other = "bpt6k961287k";
    document(root.path(), other, other, "1923-08-16", 3);
    rescan(&root);
    let both = |view| {
        let second = PageSelection {
            ark: ark(other),
            views: vec![view],
        };
        LibraryRequest::Collect {
            collection: "Corpus".into(),
            pages: vec![selection(&[1, 2]), second],
            remove: false,
        }
    };
    // All or none.
    assert!(run(root.path(), both(9)).is_err());
    assert_eq!(
        ask(&root, LibraryRequest::Collections),
        LibraryAnswer::Collections(vec![])
    );
    assert_eq!(count(&root, both(3)), 3);
    let LibraryAnswer::DocumentPages(pages) = ask(&root, LibraryRequest::DocumentPages(ark(other)))
    else {
        panic!()
    };
    let views: Vec<_> = pages.iter().map(|p| p.view).collect();
    assert_eq!(views, [Some(1), Some(2), Some(3)]);
    assert_eq!(pages[2].path, "bpt6k961287k/f0003.jpg");
}

#[test]
fn deletes_a_document_and_not_what_was_written_about_it() {
    let root = library();
    rescan(&root);
    let tag = LibraryRequest::Tag {
        pages: vec![selection(&[1])],
        tags: vec!["vu".into()],
        remove: false,
    };
    assert_eq!(count(&root, tag), 1);
    let delete = || LibraryRequest::DeleteDocuments(vec![ark(ISSUE)]);

    // Something else took the place of the folder since the scan.
    let metadata = root.path().join(FOLDER).join("metadata.json");
    let saved = fs::read(&metadata).unwrap();
    fs::remove_file(&metadata).unwrap();
    assert!(run(root.path(), delete()).is_err());
    assert!(root.path().join(FOLDER).join("f0001.jpg").is_file());
    fs::write(&metadata, saved).unwrap();

    let deleted = LibraryAnswer::Deleted(vec![ark(ISSUE)]);
    assert_eq!(ask(&root, delete()), deleted);
    assert!(!root.path().join(FOLDER).exists());
    assert!(!root.path().join(PERIODICAL).join("1921").exists());
    assert!(
        root.path()
            .join(PERIODICAL)
            .join("periodical.json")
            .is_file()
    );
    assert!(run(root.path(), delete()).is_err(), "it is gone");

    // Downloaded again, it has its tag.
    document(root.path(), FOLDER, ISSUE, "1921-11-03", 8);
    rescan(&root);
    let LibraryAnswer::Page(card) = ask(&root, LibraryRequest::Page(ark(ISSUE), 1)) else {
        panic!()
    };
    assert_eq!(card.tags, ["vu"]);
}

#[test]
fn deletes_a_title_and_nothing_else() {
    let root = library();
    let other = "bpt6k961264r";
    let single = "bpt6k9612654";
    let folder = format!("{PERIODICAL}/1922/1922-01-05 {other}");
    document(root.path(), &folder, other, "1922-01-05", 2);
    document(root.path(), &format!("{single} - Seul"), single, "1900", 1);
    rescan(&root);
    let top = root.path().join(PERIODICAL);
    fs::write(top.join("mine.txt"), "").unwrap();
    let delete = |name| LibraryRequest::DeleteTitle(ark(name));

    // One folder is not what the library says: nothing is deleted.
    let metadata = root.path().join(&folder).join("metadata.json");
    let saved = fs::read(&metadata).unwrap();
    fs::remove_file(&metadata).unwrap();
    assert!(run(root.path(), delete("cb327110547")).is_err());
    assert!(root.path().join(FOLDER).is_dir());
    fs::write(&metadata, saved).unwrap();

    // An issue downloaded by itself is one of the periodical too.
    let deleted = LibraryAnswer::Deleted(vec![ark(single), ark(ISSUE), ark(other)]);
    assert_eq!(ask(&root, delete("cb327110547")), deleted);
    assert!(!top.join("1921").exists() && !top.join("1922").exists());
    assert!(top.join("mine.txt").is_file(), "not from a download");

    // With nothing else in it, the folder goes too.
    document(root.path(), FOLDER, ISSUE, "1921-11-03", 8);
    rescan(&root);
    fs::remove_file(top.join("mine.txt")).unwrap();
    ask(&root, delete("cb327110547"));
    assert!(!top.exists());

    assert_eq!(
        ask(&root, LibraryRequest::Titles),
        LibraryAnswer::Titles(vec![])
    );
    assert!(root.path().join(crate::library::LIBRARY_FILE).is_file());
}
