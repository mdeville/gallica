//! Clicks through the library as a user does, with a real engine on folders
//! laid out as a download leaves them.

use std::path::Path;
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

struct Gui {
    harness: Harness<'static, GuiApp>,
    _runtime: tokio::runtime::Runtime,
}

impl Gui {
    fn new(root: &Path) -> Gui {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let settings = Settings {
            output_dir: root.to_path_buf(),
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
        app.gui.library.open = true;
        let harness = Harness::builder()
            .with_size([1200.0, 800.0])
            .build_ui_state(
                |ui, app: &mut GuiApp| {
                    app.pump_events();
                    app.draw(ui);
                },
                app,
            );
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

    fn card(&self) -> Option<&PageCard> {
        let asked = self.harness.state().core.state.library.get(Topic::Page)?;
        match asked.answer.as_ref()? {
            LibraryAnswer::Page(card) if !asked.running => Some(card),
            _ => None,
        }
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
    assert_eq!(gui.card().unwrap().note, None);
    gui.click("◀ Previous");
    gui.until("the note", |h| {
        h.state().gui.library.note.saved == "à revoir"
    });
    assert_eq!(gui.card().unwrap().tags, ["Moyen Âge"]);

    // Found, gathered in a collection, taken out of it.
    gui.click("Search the pages");
    gui.field("Words of the text of the pages", "chevalier");
    gui.click("Search");
    gui.until_shown("1 results, 1–1");
    gui.click("Select all");
    gui.field("collection, new or not", "Corpus");
    gui.click("Add");
    gui.click("Collections");
    gui.click("Corpus (1)");
    gui.click("Select all");
    gui.click("Take 1 out of the collection");
    gui.click("Corpus (0)");
    gui.until_shown("No result");
    gui.click("Delete…");
    gui.click("Yes");
    gui.until("deleted", |h| h.query_by_label("Corpus (0)").is_none());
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
    matches!(node.role(), egui::Role::Button | egui::Role::CheckBox)
}
