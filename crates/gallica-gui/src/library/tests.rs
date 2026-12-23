//! Clicks through the library as a user does, with a real engine on folders
//! laid out as a download leaves them.

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gallica_core::gallica::document::{parse_oai_record, parse_pagination};
use gallica_core::job::{ItemMetadata, PeriodicalFile, write_json};
use gallica_core::{App, Engine, LogBuffer, Settings};

use super::results::selections;
use super::*;

const ISSUE: &str = "bpt6k961263c";

/// A periodical with one issue of 3 pages, with text on the second.
fn downloaded(root: &Path) {
    let top = root.join("cb327110547 - Les Belles images");
    let dir = top.join(format!("1921/1921-11-03 {ISSUE}"));
    std::fs::create_dir_all(&dir).unwrap();
    let periodical = PeriodicalFile {
        ark: Ark::new("cb327110547").unwrap(),
        title: Some("Les Belles images".into()),
        years: vec![1921],
        total_issues: None,
    };
    write_json(&top.join("periodical.json"), &periodical).unwrap();
    let record = format!(
        "<results><notice><record><header>\
         <identifier>oai:bnf.fr:gallica/ark:/12148/{ISSUE}</identifier></header>\
         <metadata><oai_dc:dc xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:oai_dc=\"http://www.openarchives.org/OAI/2.0/oai_dc/\">\
         <dc:title>Les Belles images</dc:title><dc:date>1921-11-03</dc:date>\
         </oai_dc:dc></metadata></record></notice></results>"
    );
    let metadata = ItemMetadata {
        ark: Ark::new(ISSUE).unwrap(),
        record: parse_oai_record(&record).unwrap(),
        pagination: parse_pagination(
            "<livre><structure><nbVueImages>3</nbVueImages></structure></livre>",
        )
        .unwrap(),
        variant: None,
    };
    write_json(&dir.join("metadata.json"), &metadata).unwrap();
    for view in 1..=3 {
        let image = image::RgbImage::from_pixel(40, 60, image::Rgb([view * 60, 90, 120]));
        image.save(dir.join(format!("f000{view}.jpg"))).unwrap();
    }
    std::fs::write(dir.join("text.txt"), "un\u{c}Deux chevaliers\u{c}trois").unwrap();
}

/// A second issue, without images.
fn another_issue(root: &Path) {
    let year = root.join("cb327110547 - Les Belles images/1921");
    let other = year.join("1921-11-10 bpt6k961264r");
    std::fs::create_dir(&other).unwrap();
    let metadata = year.join(format!("1921-11-03 {ISSUE}/metadata.json"));
    let metadata = std::fs::read_to_string(metadata).unwrap();
    let metadata = metadata.replace(ISSUE, "bpt6k961264r");
    std::fs::write(other.join("metadata.json"), metadata).unwrap();
}

struct Gui {
    harness: Harness<'static, GuiApp>,
    _runtime: tokio::runtime::Runtime,
}

impl Gui {
    /// On the library.
    fn new(root: &Path) -> Gui {
        Gui::of(root, true)
    }

    fn of(root: &Path, library: bool) -> Gui {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let settings = Settings {
            output_dir: root.to_path_buf(),
            // Nothing listens there: a test never reaches Gallica.
            base_url: Some("http://127.0.0.1:9".into()),
            ..Settings::default()
        };
        let (tx, mut rx) = gallica_core::engine::channel();
        let engine = Engine::new(&settings, tx, runtime.handle().clone())
            .unwrap()
            .with_config_path(Some(root.join("config.toml")));
        let (forward, events) = mpsc::channel();
        runtime.spawn(async move {
            while let Some(event) = rx.recv().await {
                let _ = forward.send(event);
            }
        });
        let mut app = GuiApp::with_events(
            App::new(settings),
            engine,
            events,
            runtime.handle().clone(),
            LogBuffer::new(),
        );
        app.gui.library.open = library;
        let mut harness = Harness::builder()
            .with_size([1200.0, 800.0])
            // Some fields of the settings have no name.
            .with_accessibility_check(library)
            .build_ui_state(
                |ui, app: &mut GuiApp| {
                    app.pump_events();
                    app.draw(ui);
                },
                app,
            );
        let ctx = harness.ctx.clone();
        harness.state_mut().dress(&ctx);
        // The font is there from the next frame, and moves everything.
        for _ in 0..3 {
            harness.step();
        }
        Gui {
            harness,
            _runtime: runtime,
        }
    }

    /// Draws until `done` holds.
    fn until(&mut self, what: &str, done: impl Fn(&Harness<'static, GuiApp>) -> bool) {
        let start = Instant::now();
        while !done(&self.harness) {
            assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
            self.harness.step();
        }
    }

    fn until_shown(&mut self, label: &str) {
        self.until(label, |h| h.query_by_label_contains(label).is_some());
    }

    fn click(&mut self, label: &str) {
        self.until(label, |h| {
            h.query_all_by_label(label)
                .any(|n| pressed(&n.accesskit_node()))
        });
        self.harness
            .get_by(|n| pressed(n) && n.label().as_deref() == Some(label))
            .click();
        self.harness.step();
        self.harness.step();
    }

    /// Presses a button of the mouse at this place.
    fn press(&mut self, pos: egui::Pos2, button: egui::PointerButton, modifiers: egui::Modifiers) {
        self.harness.event(egui::Event::PointerMoved(pos));
        self.harness.step();
        for pressed in [true, false] {
            let event = egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            };
            self.harness.event_modifiers(event, modifiers);
            self.harness.step();
        }
        self.harness.step();
    }

    /// Types in the field with this hint.
    fn field(&mut self, hint: &str, text: &str) {
        self.until(hint, |h| {
            h.query_by(|n| n.placeholder() == Some(hint)).is_some()
        });
        let field = self.harness.get_by(|n| n.placeholder() == Some(hint));
        field.focus();
        self.harness.step();
        self.harness
            .get_by(|n| n.placeholder() == Some(hint))
            .type_text(text);
        self.harness.step();
    }

    /// The page shown, once nothing more is asked about it: a change asks
    /// for it again.
    fn card(&mut self) -> &PageCard {
        fn answered<'a>(h: &'a Harness<'static, GuiApp>) -> Option<&'a PageCard> {
            let asked = h.state().core.state.library.get(Topic::Page)?;
            match asked.answer.as_ref()? {
                LibraryAnswer::Page(card) if !asked.running => Some(card),
                _ => None,
            }
        }
        self.until("the page", |h| answered(h).is_some());
        answered(&self.harness).unwrap()
    }
}

#[test]
fn browses_reads_and_annotates() {
    let root = tempfile::tempdir().unwrap();
    downloaded(root.path());
    let mut gui = Gui::new(root.path());

    // From nothing to the pages of an issue.
    gui.until_shown("Scan the folder");
    assert!(!root.path().join(LIBRARY_FILE).exists(), "not unasked");
    gui.click("Scan the folder");
    gui.until("titles", |h| {
        h.query_by_label_contains("1 documents, 3 pages\n")
            .is_some()
            || h.query_all_by_label_contains("1 documents, 3 pages")
                .count()
                > 1
    });
    let title = "Les Belles images\n1921  ·  1 documents, 3 pages  ·  1 incomplete";
    gui.click(title);
    gui.until_shown(ISSUE);
    let row = gui.harness.get_by_label(ISSUE).rect().center();
    gui.harness.hover_at(row);
    gui.harness.drag_at(row);
    gui.harness.drop_at(row);
    gui.harness.step();
    gui.click("f1");

    // The next page, a tag and a note left unsaved in its field.
    gui.click("Next ▶");
    gui.until_shown("Deux chevaliers");
    gui.field("new tag", "Moyen Âge");
    gui.click("Tag it");
    gui.until_shown("Moyen Âge ✖");
    gui.field("Saved when you leave the field", "à revoir");
    gui.click("Next ▶");
    gui.until("page 3", |h| {
        h.state()
            .gui
            .library
            .page
            .as_ref()
            .is_some_and(|p| p.1 == 3)
    });
    gui.until("its text", |h| h.query_by_label("trois").is_some());
    assert_eq!(gui.card().note, None);
    gui.click("◀ Previous");
    gui.until("the note", |h| {
        h.state().gui.library.note.saved == "à revoir"
    });
    assert_eq!(gui.card().tags, ["Moyen Âge"]);

    // Found, gathered in a collection, taken out of it.
    gui.click("Search the pages");
    gui.field("Words of the text of the pages", "chevalier");
    gui.click("Search");
    gui.until_shown("1 results, 1–1");
    gui.click("Select all");
    gui.field("collection, new or not", "Corpus");
    gui.click("Add");
    gui.click("Collections");
    gui.click("Corpus\n1 pages");
    gui.click("Select all");
    gui.click("Take 1 out of the collection");
    gui.click("Corpus\n0 pages");
    gui.until_shown("No result");
    gui.click("Delete…");
    gui.click("Yes");
    gui.until("deleted", |h| h.query_by_label("Corpus\n0 pages").is_none());
}

#[test]
fn a_note_typed_is_not_lost_to_a_refresh() {
    let page = (Ark::new(ISSUE).unwrap(), 1);
    let mut note = NoteEditor::default();
    note.load(&page, "une");
    assert!(note.save().is_none());
    note.text = "une note".into();
    note.load(&page, "une");
    assert_eq!(note.text, "une note");
    let request = note.save();
    assert!(matches!(request, Some(LibraryRequest::Note { text, .. }) if text == "une note"));
    assert!(note.save().is_none(), "once");
    // Changed elsewhere while nothing is typed here.
    note.load(&page, "autre");
    assert_eq!(note.text, "autre");
}

#[test]
fn groups_the_pages_ticked() {
    let ticked = [("bpt6k2", 1), ("bpt6k1", 3), ("bpt6k1", 2)]
        .map(|(ark, view)| (ark.to_string(), view))
        .into();
    let pages = selections(&ticked);
    assert_eq!(pages.len(), 2);
    assert_eq!(
        (pages[0].ark.name(), &*pages[0].views),
        ("bpt6k1", &[2, 3][..])
    );
}

/// `true` for what is there to be clicked, and not a text of the same words.
fn pressed(node: &egui_kittest::kittest::AccessKitNode<'_>) -> bool {
    matches!(node.role(), egui::Role::Button | egui::Role::CheckBox) && !node.is_disabled()
}

/// The issue as an item of a plan, already downloaded, and one to come.
fn planned(app: &mut GuiApp) {
    let item = |id, ark: &str, day| gallica_core::PlanItem {
        id,
        ark: Ark::new(ark).unwrap(),
        date: gallica_core::gallica::document::Date::from_day_of_year(1921, day),
        year: Some(1921),
        label: String::new(),
        views: Some(3),
    };
    let resolved = gallica_core::Resolved::Periodical {
        ark: Ark::new("cb327110547").unwrap(),
        title: Some("Les Belles images".into()),
        years: vec![1921],
        total_issues: None,
    };
    let items = vec![
        item(0, ISSUE, 307),
        item(1, "bpt6k961264r", 314),
        item(2, "bpt6k9612654", 321),
    ];
    let state = &mut app.core.state;
    state.plan = Some(std::sync::Arc::new(gallica_core::Plan {
        estimate: gallica_core::plan::estimate(&resolved, &items, &state.settings),
        items,
    }));
    state.target.resolved = Some(resolved);
    state.run.phase = gallica_core::Phase::Ready;
    state.run.items = vec![Default::default(); 3];
    state.run.items[0].status = gallica_core::ItemStatus::Skipped;
}

#[test]
fn the_queue_leaves_items_out_and_opens_the_library() {
    let root = tempfile::tempdir().unwrap();
    downloaded(root.path());
    let mut gui = Gui::of(root.path(), false);
    planned(gui.harness.state_mut());
    let left_out = |gui: &Gui| gui.harness.state().core.state.left_out.len();
    let at = |gui: &Gui, text: &str| gui.harness.get_by_label(text).rect().center();

    // From the second row to the third, and what can be done to both.
    gui.until_shown("bpt6k9612654");
    let (second, third) = (at(&gui, "bpt6k961264r"), at(&gui, "bpt6k9612654"));
    gui.press(second, egui::PointerButton::Primary, egui::Modifiers::NONE);
    gui.press(third, egui::PointerButton::Primary, egui::Modifiers::SHIFT);
    gui.press(
        second,
        egui::PointerButton::Secondary,
        egui::Modifiers::NONE,
    );
    gui.click("Skip, do not download (2)");
    assert_eq!(left_out(&gui), 2);
    gui.until_shown("2 left out");
    gui.press(third, egui::PointerButton::Secondary, egui::Modifiers::NONE);
    gui.click("Download (2)");
    assert_eq!(left_out(&gui), 0);

    // The images of what is there open in the library, scanned for that.
    let first = at(&gui, ISSUE);
    gui.press(first, egui::PointerButton::Primary, egui::Modifiers::NONE);
    gui.until("preview", |h| h.query_all_by_label("f2").count() > 0);
    gui.click("f2");
    gui.until_shown("Deux chevaliers");
    gui.click("⬅ Back");
    assert!(!gui.harness.state().gui.library.open);
}

#[test]
fn deletes_a_document_once_confirmed() {
    let root = tempfile::tempdir().unwrap();
    downloaded(root.path());
    let mut gui = Gui::new(root.path());
    gui.click("Scan the folder");
    gui.click("Les Belles images\n1921  ·  1 documents, 3 pages  ·  1 incomplete");
    gui.until_shown(ISSUE);
    let row = gui.harness.get_by_label(ISSUE).rect().center();
    let dir = root.path().join("cb327110547 - Les Belles images");
    let issue = dir.join(format!("1921/1921-11-03 {ISSUE}"));
    for (answer, there) in [("Escape", true), ("No", true), ("Yes", false)] {
        gui.press(row, egui::PointerButton::Secondary, egui::Modifiers::NONE);
        gui.click("Delete…");
        if answer == "Escape" {
            gui.until_shown("Tags and notes are kept");
            // Enter is not enough to delete.
            gui.harness.key_press(Key::Enter);
            gui.harness.step();
            gui.until_shown("Tags and notes are kept");
            gui.harness.key_press(Key::Escape);
            gui.harness.step();
            gui.until("closed", |h| h.query_by_label("Yes").is_none());
        } else {
            gui.click(answer);
        }
        if there {
            gui.harness.step();
            assert!(issue.is_dir());
        }
    }
    gui.until("deleted", |h| h.query_by_label(ISSUE).is_none());
    assert!(!issue.exists());
}

#[test]
fn a_download_enters_the_library_by_itself() {
    let root = tempfile::tempdir().unwrap();
    downloaded(root.path());
    let mut gui = Gui::new(root.path());
    gui.click("Scan the folder");
    let documents = |h: &Harness<'static, GuiApp>| {
        let scan = &h.state().core.state.library.scan;
        scan.done().map(|report| report.documents)
    };
    gui.until("scan", |h| documents(h) == Some(1));
    another_issue(root.path());
    // Not at once: a minute has to go by.
    for _ in 0..5 {
        gui.harness.step();
    }
    assert_eq!(documents(&gui.harness), Some(1));
    let view = &mut gui.harness.state_mut().gui.library;
    view.refreshed = view.refreshed.and_then(|at| at.checked_sub(REFRESH));
    gui.until("the second issue", |h| documents(h) == Some(2));
}

#[test]
fn deletes_several_documents_or_a_whole_title() {
    use egui::{Modifiers, PointerButton};
    let root = tempfile::tempdir().unwrap();
    let title = "Les Belles images\n1921  ·  2 documents, 3 pages  ·  2 incomplete";
    let top = root.path().join("cb327110547 - Les Belles images");
    let mut gui = Gui::new(root.path());
    for whole in [false, true] {
        downloaded(root.path());
        another_issue(root.path());
        let scan = if whole { "↻ Scan" } else { "Scan the folder" };
        gui.click(scan);
        gui.until_shown(title);
        if whole {
            // Without opening it first.
            let title = gui.harness.get_by_label(title).rect().center();
            gui.press(title, PointerButton::Secondary, Modifiers::NONE);
            gui.click("Delete…");
            gui.until_shown("all of its 2 documents and 3 pages");
        } else {
            gui.click(title);
            gui.until_shown("bpt6k961264r");
            let at = |name| gui.harness.get_by_label(name).rect().center();
            let (first, second) = (at(ISSUE), at("bpt6k961264r"));
            gui.press(first, PointerButton::Primary, Modifiers::NONE);
            gui.press(second, PointerButton::Primary, Modifiers::SHIFT);
            gui.press(first, PointerButton::Secondary, Modifiers::NONE);
            gui.click("Delete 2 documents…");
            gui.until_shown("Delete 2 documents and their 3 pages");
        }
        gui.click("Yes");
        gui.until("deleted", |h| h.query_by_label(title).is_none());
        gui.until_shown("0 documents, 0 pages");
        assert!(!top.join("1921").exists());
        assert_eq!(top.exists(), !whole);
        assert!(gui.harness.state().gui.library.title.is_none() || !whole);
    }
}

#[test]
fn a_result_of_the_catalogue_becomes_the_target() {
    let root = tempfile::tempdir().unwrap();
    let mut gui = Gui::of(root.path(), false);
    let hit = |ark: Option<&str>, title: &str| gallica_core::SearchHit {
        ark: ark.map(|ark| Ark::new(ark).unwrap()),
        title: Some(title.into()),
        ..Default::default()
    };
    let app = gui.harness.state_mut();
    app.core.state.search.catalogue = Lookup::Done(gallica_core::SearchPage {
        cql: String::new(),
        total: 2,
        start: 1,
        next: None,
        hits: vec![hit(None, "Sans ARK"), hit(Some(ISSUE), "Les Belles images")],
        diagnostics: vec![],
    });
    app.gui.search.show();
    gui.until_shown("2 results, 1–2");
    let at = |gui: &Gui, text: &str| gui.harness.get_by_label(text).rect().center();
    let secondary = egui::PointerButton::Secondary;
    let place = at(&gui, "Sans ARK");
    gui.press(place, secondary, egui::Modifiers::NONE);
    gui.until_shown("This result has no ARK");
    gui.harness.key_press(Key::Escape);
    gui.harness.step();
    let place = at(&gui, "Les Belles images");
    gui.press(place, secondary, egui::Modifiers::NONE);
    gui.until_shown("Copy the ARK");
    gui.harness.key_press(Key::Escape);
    gui.harness.step();
    gui.harness.step();

    // The other one has no ARK, hence no button to press.
    gui.click("Use as target");
    let app = gui.harness.state();
    assert!(app.gui.buffers.target.ends_with(ISSUE));
    assert_eq!(app.core.state.target.input, app.gui.buffers.target);
    assert!(!app.gui.search.open);
}

#[test]
fn the_menus_beside_the_library() {
    use egui::{Modifiers, PointerButton};
    let root = tempfile::tempdir().unwrap();
    downloaded(root.path());
    let mut gui = Gui::new(root.path());
    gui.click("Scan the folder");
    let title = "Les Belles images\n1921  ·  1 documents, 3 pages  ·  1 incomplete";
    gui.until_shown(title);

    // Nothing is deleted during a run, and the entry says why.
    let place = |gui: &Gui, label: &str| gui.harness.get_by_label(label).rect().center();
    let phase = |gui: &mut Gui, phase| gui.harness.state_mut().core.state.run.phase = phase;
    phase(&mut gui, gallica_core::Phase::Paused);
    let at = place(&gui, title);
    gui.press(at, PointerButton::Secondary, Modifiers::NONE);
    gui.until_shown("Delete…");
    gui.harness.hover_at(place(&gui, "Delete…"));
    gui.until_shown("A run is in progress");
    phase(&mut gui, gallica_core::Phase::Idle);
    gui.harness.key_press(Key::Escape);
    gui.harness.step();

    // A collection is deleted from the list.
    let pages = vec![PageSelection {
        ark: Ark::new(ISSUE).unwrap(),
        views: vec![2],
    }];
    let collect = LibraryRequest::Collect {
        collection: "Corpus".into(),
        pages,
        remove: false,
    };
    gui.harness.state_mut().dispatch(Action::Library(collect));
    gui.click("Collections");
    gui.until_shown("Corpus\n1 pages");
    let at = place(&gui, "Corpus\n1 pages");
    gui.press(at, PointerButton::Secondary, Modifiers::NONE);
    gui.until_shown("Export as CSV…");
    gui.click("Delete…");
    gui.click("Yes");
    gui.until("deleted", |h| h.query_by_label("Corpus\n1 pages").is_none());
}
