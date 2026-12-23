//! End to end: App + Engine against a mock Gallica serving the real fixtures.

use std::path::Path;
use std::time::Duration;

use gallica::Quotas;
use gallica_core::{
    Action, App, DocumentKind, Engine, Event, ItemStatus, LibraryAnswer, LibraryRequest, LogBuffer,
    LogEntry, Lookup, PageQuery, PageSelection, Phase, SearchRequest, Settings, TargetStatus,
    TextSearchRequest, Topic, VariantSpec,
};
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn fixture(name: &str) -> String {
    // Tests start in the crate's folder, with cargo and with nix alike.
    let root = Path::new("../gallica/tests/fixtures/real");
    std::fs::read_to_string(root.join(name)).unwrap()
}

fn xml(name: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(fixture(name), "text/xml; charset=UTF-8")
}

async fn mock_gallica() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/date/periodique/gallica/1.0.0/Issues"))
        .and(query_param("date", "1921"))
        .respond_with(xml("issues_1921.xml"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/date/periodique/gallica/1.0.0/Issues"))
        .and(query_param("date", "1905"))
        .respond_with(xml("issues_1921.xml"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/date/periodique/gallica/1.0.0/Issues"))
        .respond_with(xml("issues_years.xml"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/document/oaidc/gallica/1.0.0/OAIRecord"))
        .respond_with(xml("oairecord.xml"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/document/pagination/gallica/1.0.0/Pagination"))
        .respond_with(xml("pagination.xml"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path_regex(
            r"^/image/gallica/1\.0\.0/ark:/12148/bpt6k96126[34][cr]/f[1-8]\.highres$",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_raw(vec![0xFFu8; 1000], "image/jpeg"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path_regex(
            r"^/texte/brut/gallica/1\.0\.0/ark:/12148/\w+\.texteBrut$",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_string("texte"))
        .mount(&server)
        .await;
    server
}

fn settings(server: &MockServer, out: &Path) -> Settings {
    Settings {
        contact: Some("test@example.org".into()),
        output_dir: out.to_path_buf(),
        variant: VariantSpec::HighRes,
        years: Some((1921, 1921)),
        quotas: Some(Quotas::unlimited()),
        min_request_interval_ms: Some(0),
        base_url: Some(server.uri()),
        ..Settings::default()
    }
}

struct Harness {
    app: App,
    engine: Engine,
    rx: gallica_core::engine::EventReceiver,
    log: LogBuffer,
    _log_guard: gallica_core::log::CaptureGuard,
}

impl Harness {
    fn new(settings: Settings) -> Harness {
        let (log, _log_guard) = gallica_core::log::capture();
        let (tx, rx) = gallica_core::engine::channel();
        let engine = Engine::new(&settings, tx, tokio::runtime::Handle::current()).unwrap();
        Harness {
            app: App::new(settings),
            engine,
            rx,
            log,
            _log_guard,
        }
    }

    /// The application messages logged so far.
    fn messages(&self) -> Vec<LogEntry> {
        let mut entries = self.log.snapshot();
        entries.retain(|e| e.target.is_none());
        entries
    }

    fn act(&mut self, action: Action) {
        for cmd in self.app.update(action) {
            // Settings are not written to the real config dir in tests.
            if !matches!(cmd, gallica_core::Command::SaveSettings(_)) {
                self.engine.execute(cmd);
            }
        }
    }

    /// Pumps events until `done` holds or the timeout elapses.
    async fn wait_until(&mut self, done: impl Fn(&App) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !done(&self.app) {
            let event = tokio::time::timeout_at(deadline, self.rx.recv())
                .await
                .unwrap_or_else(|_| panic!("timeout; log: {:#?}", self.log.snapshot()))
                .expect("engine dropped");
            for cmd in self.app.apply(event) {
                if !matches!(cmd, gallica_core::Command::SaveSettings(_)) {
                    self.engine.execute(cmd);
                }
            }
        }
    }
}

#[tokio::test]
async fn downloads_a_periodical_and_resumes() {
    let server = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let mut h = Harness::new(settings(&server, out.path()));

    h.act(Action::SetInput(
        "https://gallica.bnf.fr/ark:/12148/cb327110547/".into(),
    ));
    h.act(Action::Resolve);
    h.wait_until(|a| a.state.run.phase == Phase::Ready).await;

    let resolved = h.app.state.target.resolved.clone().unwrap();
    assert_eq!(resolved.title(), Some("Les Belles images"));
    let plan = h.app.state.plan.clone().unwrap();
    assert_eq!(plan.items.len(), 2);
    assert_eq!(plan.items[0].date.unwrap().to_string(), "1921-11-03");
    assert_eq!(plan.estimate.views, 16);

    h.act(Action::Start);
    h.wait_until(|a| a.state.run.phase == Phase::Finished).await;
    let run = &h.app.state.run;
    assert_eq!(run.progress.failed_items, 0, "{:#?}", h.log.snapshot());
    assert!(run.items.iter().all(|i| i.status == ItemStatus::Done));
    assert_eq!(run.progress.views_done, 16);
    assert_eq!(run.progress.views_total, Some(16));
    assert_eq!(run.progress.bytes, 16_000);

    let target = out.path().join("cb327110547 - Les Belles images");
    assert!(target.join("periodical.json").is_file());
    assert!(target.join("job.json").is_file());
    let issue = target.join("1921").join("1921-11-03 bpt6k961263c");
    for v in 1..=8 {
        assert!(issue.join(format!("f{v:04}.jpg")).is_file(), "f{v:04}.jpg");
    }
    assert!(issue.join("metadata.json").is_file());
    assert!(issue.join("done.json").is_file());
    assert!(!issue.join("text.txt").exists());
    let meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(issue.join("metadata.json")).unwrap())
            .unwrap();
    assert_eq!(meta["record"]["dc"]["titles"][0], "Les Belles images");
    assert_eq!(meta["pagination"]["pages"].as_array().unwrap().len(), 8);

    // A second run makes no image request: both items are skipped.
    h.act(Action::Start);
    h.wait_until(|a| a.state.run.phase == Phase::Finished).await;
    let run = &h.app.state.run;
    assert!(
        run.items.iter().all(|i| i.status == ItemStatus::Skipped),
        "{:?}",
        run.items
    );
    assert_eq!(run.progress.views_done, 16);
    assert_eq!(run.progress.bytes, 0);

    // Opening the job file restores the plan.
    let mut fresh = Harness::new(settings(&server, out.path()));
    fresh.act(Action::OpenJob(target.join("job.json")));
    fresh
        .wait_until(|a| a.state.run.phase == Phase::Ready)
        .await;
    assert_eq!(fresh.app.state.plan.as_ref().unwrap().items.len(), 2);
    assert_eq!(fresh.app.state.target.resolved, Some(resolved));

    // Exactly one request per view over the two runs.
    let image_requests = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path().ends_with(".highres"))
        .count();
    assert_eq!(image_requests, 16);
}

#[tokio::test]
async fn downloads_a_document_with_text() {
    let server = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let mut s = settings(&server, out.path());
    s.save_text = true;
    s.variant = VariantSpec::Width(500);
    Mock::given(method("GET"))
        .and(path_regex(
            r"^/image/iiif/gallica/1\.0\.0/image/v3/ark:/12148/bpt6k961263c/f[1-8]/full/500,/0/default\.jpg$",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_raw(vec![1u8; 10], "image/jpeg"))
        .expect(8)
        .mount(&server)
        .await;
    let mut h = Harness::new(s);
    h.act(Action::SetInput("bpt6k961263c".into()));
    h.act(Action::Resolve);
    h.wait_until(|a| a.state.run.phase == Phase::Ready).await;
    assert!(
        !h.app
            .state
            .target
            .resolved
            .as_ref()
            .unwrap()
            .is_periodical()
    );
    assert!(h.app.state.plan.as_ref().unwrap().estimate.views_known);

    h.act(Action::Start);
    h.wait_until(|a| a.state.run.phase == Phase::Finished).await;
    assert_eq!(
        h.app.state.run.items[0].status,
        ItemStatus::Done,
        "{:#?}",
        h.log.snapshot()
    );
    let dir = out.path().join("bpt6k961263c - Les Belles images");
    assert!(dir.join("f0001.jpg").is_file());
    assert_eq!(
        std::fs::read_to_string(dir.join("text.txt")).unwrap(),
        "texte"
    );
    assert!(dir.join("done.json").is_file());
}

#[tokio::test]
async fn a_challenge_stops_the_run() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/document/oaidc/gallica/1.0.0/OAIRecord"))
        .respond_with(
            ResponseTemplate::new(403).set_body_raw("<html>Just a moment...</html>", "text/html"),
        )
        .mount(&server)
        .await;
    let out = tempfile::tempdir().unwrap();
    let mut h = Harness::new(settings(&server, out.path()));
    h.act(Action::SetInput("bpt6k961263c".into()));
    h.act(Action::Resolve);
    h.wait_until(|a| matches!(a.state.target.status, gallica_core::TargetStatus::Failed(_)))
        .await;
    let msg = h.messages().last().unwrap().message.clone();
    assert!(msg.contains("403"), "{msg}");
}

#[tokio::test]
async fn cancel_stops_between_items() {
    let server = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let mut h = Harness::new(settings(&server, out.path()));
    h.act(Action::SetInput("cb327110547".into()));
    h.act(Action::Resolve);
    h.wait_until(|a| a.state.run.phase == Phase::Ready).await;
    h.act(Action::Start);
    h.act(Action::Pause);
    h.act(Action::Cancel);
    h.wait_until(|a| !a.state.run.phase.is_active()).await;
    assert_eq!(h.app.state.run.phase, Phase::Ready);
    assert!(
        h.app
            .state
            .run
            .items
            .iter()
            .any(|i| i.status != ItemStatus::Done)
    );
}

/// Waits until the target typed is ready to start.
async fn ready(h: &mut Harness, target: &str) {
    h.act(Action::SetInput(target.into()));
    h.act(Action::Resolve);
    h.wait_until(|a| a.state.run.phase == Phase::Ready).await;
}

async fn run(h: &mut Harness) {
    h.act(Action::Start);
    h.wait_until(|a| !a.state.run.phase.is_active()).await;
}

/// The variant and the size of the first and last images of a document.
fn images(dir: &Path) -> (String, u64, u64) {
    let done: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("done.json")).unwrap()).unwrap();
    let size = |name| std::fs::metadata(dir.join(name)).unwrap().len();
    (
        done["variant"].as_str().unwrap().to_string(),
        size("f0001.jpg"),
        size("f0008.jpg"),
    )
}

#[tokio::test]
async fn another_variant_replaces_the_images() {
    let server = mock_gallica().await;
    let width = |n: u32, views: &str, status| {
        Mock::given(method("GET"))
            .and(path_regex(format!(r"/{views}/full/{n},/0/default\.jpg$")))
            .respond_with(
                ResponseTemplate::new(status).set_body_raw(vec![1u8; n as usize], "image/jpeg"),
            )
    };
    let out = tempfile::tempdir().unwrap();
    let dir = out.path().join("bpt6k961263c - Les Belles images");
    let mut h = Harness::new(settings(&server, out.path()));
    ready(&mut h, "bpt6k961263c").await;
    run(&mut h).await;
    assert_eq!(images(&dir), ("highres".into(), 1000, 1000));

    // One image fails: the previous ones stay, complete.
    width(500, "f[1-7]", 200).expect(7).mount(&server).await;
    let failing = width(500, "f8", 404).mount_as_scoped(&server).await;
    h.act(Action::SetVariant(VariantSpec::Width(500)));
    run(&mut h).await;
    assert_eq!(h.app.state.run.items[0].status, ItemStatus::Failed);
    assert_eq!(images(&dir), ("highres".into(), 1000, 1000));

    // Trying again fetches only the missing one, then replaces them all.
    drop(failing);
    width(500, "f8", 200).expect(1).mount(&server).await;
    run(&mut h).await;
    assert_eq!(h.app.state.run.items[0].status, ItemStatus::Done);
    assert_eq!(images(&dir), ("width:500".into(), 500, 500));
    let left: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with('.') || n.ends_with(".part"))
        .collect();
    assert!(left.is_empty(), "{left:?}");

    // An interrupted download knows its variant without `done.json`.
    std::fs::remove_file(dir.join("done.json")).unwrap();
    h.act(Action::SetVariant(VariantSpec::HighRes));
    run(&mut h).await;
    assert_eq!(images(&dir), ("highres".into(), 1000, 1000));
}

#[tokio::test]
async fn cancel_does_not_wait_for_a_quota() {
    let server = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let mut s = settings(&server, out.path());
    s.quotas = Some(Quotas {
        previews_per_minute: Some(1),
        ..Quotas::unlimited()
    });
    let mut h = Harness::new(s);
    ready(&mut h, "bpt6k961263c").await;
    h.act(Action::Start);
    h.wait_until(|a| {
        let p = &a.state.run.progress;
        p.quota_waits > 1 && p.views_done == 1
    })
    .await;
    h.act(Action::Cancel);
    let cancelled = h.wait_until(|a| !a.state.run.phase.is_active());
    tokio::time::timeout(Duration::from_secs(5), cancelled)
        .await
        .expect("cancelled at once");
}

#[tokio::test]
async fn an_unusable_folder_fails_the_run() {
    let server = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let file = out.path().join("file");
    std::fs::write(&file, "").unwrap();
    let mut h = Harness::new(settings(&server, &file));
    ready(&mut h, "bpt6k961263c").await;
    run(&mut h).await;
    assert!(
        matches!(h.app.state.run.phase, Phase::Failed(_)),
        "{:?}",
        h.app.state.run.phase
    );
}

#[cfg(unix)]
#[tokio::test]
async fn an_item_that_cannot_be_written_stops_the_run() {
    use std::os::unix::fs::PermissionsExt;

    let server = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let mut h = Harness::new(settings(&server, out.path()));
    ready(&mut h, "cb327110547").await;
    let year = out.path().join("cb327110547 - Les Belles images/1921");
    std::fs::create_dir_all(&year).unwrap();
    let mode = |m| std::fs::set_permissions(&year, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    if std::fs::write(year.join("probe"), "").is_ok() {
        return; // Permissions do not apply to root.
    }
    run(&mut h).await;
    mode(0o755);
    assert!(matches!(h.app.state.run.phase, Phase::Failed(_)));
    assert_eq!(h.app.state.run.items[1].status, ItemStatus::Pending);
}

#[tokio::test]
async fn planning_again_asks_only_for_new_years() {
    let server = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let mut h = Harness::new(settings(&server, out.path()));
    ready(&mut h, "cb327110547").await;
    let before = server.received_requests().await.unwrap().len();
    h.act(Action::SetMaxIssues(Some(1)));
    h.wait_until(|a| a.state.run.phase == Phase::Ready).await;
    assert_eq!(h.app.state.plan.as_ref().unwrap().items.len(), 1);
    h.act(Action::SetVariant(VariantSpec::Full));
    h.act(Action::SetMaxIssues(None));
    h.wait_until(|a| a.state.run.phase == Phase::Ready).await;
    assert_eq!(h.app.state.plan.as_ref().unwrap().items.len(), 2);
    assert_eq!(server.received_requests().await.unwrap().len(), before);
}

#[tokio::test]
async fn a_contact_typed_later_is_sent() {
    let server = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let mut s = settings(&server, out.path());
    s.contact = None;
    let mut h = Harness::new(s);
    ready(&mut h, "bpt6k961263c").await;
    h.act(Action::SetContact("late@example.org".into()));
    run(&mut h).await;
    let requests = server.received_requests().await.unwrap();
    let agent = |i: usize| requests[i].headers["user-agent"].to_str().unwrap();
    assert!(!agent(0).contains("contact"));
    assert!(agent(requests.len() - 1).ends_with("contact:late@example.org"));
    let job = out.path().join("bpt6k961263c - Les Belles images/job.json");
    let job = std::fs::read_to_string(job).unwrap();
    assert!(!job.contains("late@example.org"), "{job}");
}

#[tokio::test]
async fn saves_are_finished_before_leaving() {
    let server = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("config.toml");
    let s = settings(&server, out.path());
    let (tx, _rx) = gallica_core::engine::channel();
    let mut engine = Engine::new(&s, tx, tokio::runtime::Handle::current())
        .unwrap()
        .with_config_path(Some(path.clone()));
    for max in 1..=20 {
        engine.execute(gallica_core::Command::SaveSettings(Settings {
            max_issues: Some(max),
            ..s.clone()
        }));
    }
    engine.finish_saves().await;
    assert_eq!(Settings::load_file(&path).unwrap().max_issues, Some(20));
}

/// A Gallica that answers searches, with what the current API answers.
async fn mock_search() -> MockServer {
    let gateway = |name: &str| {
        let file = Path::new("../gallica/tests/fixtures/gateway").join(name);
        let body = std::fs::read_to_string(file).unwrap();
        ResponseTemplate::new(200).set_body_raw(body, "text/xml; charset=UTF-8")
    };
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/recherche/sru/gallica/1.0.0/sru"))
        .respond_with(gateway("sru.xml"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/occurence/texte/gallica/1.0.0/ContentSearch"))
        .respond_with(gateway("contentsearch.xml"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/position/texte/gallica/1.0.0/ContentSearch"))
        .respond_with(gateway("contentsearch_page.xml"))
        .mount(&server)
        .await;
    server
}

/// The value of a parameter of the only request the server received.
async fn sent(server: &MockServer, name: &str) -> Option<String> {
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "{requests:?}");
    let value = requests[0].url.query_pairs().find(|(k, _)| k == name);
    value.map(|(_, v)| v.into_owned())
}

#[tokio::test]
async fn searches_the_catalogue() {
    let server = mock_search().await;
    let out = tempfile::tempdir().unwrap();
    let mut h = Harness::new(settings(&server, out.path()));

    let request = SearchRequest {
        title: "figaro".into(),
        kind: Some(DocumentKind::Periodical),
        limit: 5,
        ..SearchRequest::default()
    };
    h.act(Action::Search(request.clone()));
    assert!(h.app.state.search.catalogue.is_running());
    h.wait_until(|app| !app.state.search.catalogue.is_running())
        .await;

    let page = h.app.state.search.catalogue.done().expect("an answer");
    assert_eq!(page.total, 567);
    assert_eq!(page.start, 1);
    assert_eq!(page.next, Some(1 + page.hits.len() as u32));
    let first = &page.hits[0];
    assert_eq!(first.ark.as_ref().unwrap().name(), "cb34447474s");
    assert_eq!(first.title.as_deref(), Some("Figaro (Paris. 1838)"));
    assert_eq!(first.views, Some(68));
    assert_eq!(h.app.state.search.request, Some(request));
    // Neither the target nor the plan moved.
    assert_eq!(h.app.state.target.status, TargetStatus::Idle);
    assert_eq!(h.app.state.run.phase, Phase::Idle);

    assert_eq!(
        sent(&server, "query").await.unwrap(),
        r#"(dc.title all "figaro") and (dc.type all "fascicule")"#
    );
    assert_eq!(sent(&server, "maximumRecords").await.unwrap(), "5");
    assert_eq!(sent(&server, "startRecord").await.unwrap(), "1");
}

#[tokio::test]
async fn an_empty_search_is_not_sent() {
    let server = mock_search().await;
    let out = tempfile::tempdir().unwrap();
    let mut h = Harness::new(settings(&server, out.path()));

    h.act(Action::Search(SearchRequest::text("  ")));
    assert!(matches!(h.app.state.search.catalogue, Lookup::Failed(_)));
    for (target, query) in [("", "paris"), ("bpt6k961263c", " ")] {
        h.act(Action::SearchText(TextSearchRequest {
            target: target.into(),
            query: query.into(),
            view: None,
        }));
        assert!(matches!(h.app.state.search.text, Lookup::Failed(_)));
    }
    // The text of a periodical is searched issue by issue.
    h.act(Action::SearchText(TextSearchRequest {
        target: "cb327110547".into(),
        query: "paris".into(),
        view: None,
    }));
    h.wait_until(|app| !app.state.search.text.is_running())
        .await;
    match &h.app.state.search.text {
        Lookup::Failed(failure) => assert!(failure.message.contains("periodical")),
        other => panic!("{other:?}"),
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn searches_the_text_of_a_document() {
    let server = mock_search().await;
    let out = tempfile::tempdir().unwrap();
    let mut h = Harness::new(settings(&server, out.path()));
    let mut request = TextSearchRequest {
        target: "https://gallica.bnf.fr/ark:/12148/bpt6k961263c/f3.item".into(),
        query: " paris ".into(),
        view: None,
    };

    h.act(Action::SearchText(request.clone()));
    h.wait_until(|app| !app.state.search.text.is_running())
        .await;
    let matches = h.app.state.search.text.done().expect("an answer");
    assert_eq!(matches.ark.as_ref().unwrap().name(), "bpt6k961263c");
    assert_eq!(matches.query, "paris");
    assert_eq!(matches.count, 2);
    let pages: Vec<Option<u32>> = matches.matches.iter().map(|m| m.page).collect();
    assert_eq!(pages, [Some(1), Some(7)]);
    assert!(matches.matches[1].excerpt.contains("Paris"));
    assert_eq!(sent(&server, "query").await.unwrap(), "paris");
    assert_eq!(sent(&server, "page").await, None);

    // On one view: the place of the words.
    let server = mock_search().await;
    let mut h = Harness::new(settings(&server, out.path()));
    request.view = Some(1);
    h.act(Action::SearchText(request));
    h.wait_until(|app| !app.state.search.text.is_running())
        .await;
    let matches = h.app.state.search.text.done().expect("an answer");
    assert_eq!(matches.view, Some(1));
    assert_eq!(matches.matches[0].words.len(), 5);
    assert_eq!(sent(&server, "page").await.unwrap(), "1");
}

#[tokio::test]
async fn a_search_leaves_the_target_alone() {
    let server = mock_gallica().await;
    Mock::given(method("GET"))
        .and(path("/recherche/sru/gallica/1.0.0/sru"))
        .respond_with(xml("sru.xml"))
        .mount(&server)
        .await;
    let out = tempfile::tempdir().unwrap();
    let mut h = Harness::new(settings(&server, out.path()));

    // Asked while the target resolves: both answers count.
    h.act(Action::SetInput("cb327110547".into()));
    h.act(Action::Resolve);
    h.act(Action::Search(SearchRequest::text("figaro")));
    h.wait_until(|app| {
        app.state.run.phase == Phase::Ready && !app.state.search.catalogue.is_running()
    })
    .await;
    assert!(h.app.state.plan.is_some());
    assert!(h.app.state.search.catalogue.done().is_some());

    // The answer to a search that another replaced is ignored.
    let before = h.app.state.search.clone();
    h.app.apply(Event::Searched {
        request: 0,
        result: Err(gallica_core::Failure {
            message: "late".into(),
            blocked: false,
        }),
    });
    assert_eq!(h.app.state.search.catalogue, before.catalogue);
}

#[tokio::test]
async fn a_blocked_search_says_so() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    let out = tempfile::tempdir().unwrap();
    let mut h = Harness::new(settings(&server, out.path()));
    h.act(Action::Search(SearchRequest::text("figaro")));
    h.wait_until(|app| !app.state.search.catalogue.is_running())
        .await;
    match &h.app.state.search.catalogue {
        Lookup::Failed(failure) => assert!(failure.blocked),
        other => panic!("{other:?}"),
    }
}

/// From a download to a search in what it left, and a change seen by the
/// request after it.
#[tokio::test(flavor = "multi_thread")]
async fn a_download_enters_the_library() {
    let server = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let mut h = Harness::new(Settings {
        save_text: true,
        ..settings(&server, out.path())
    });
    h.act(Action::Library(LibraryRequest::Titles));
    h.wait_until(|app| matches!(app.state.library.outcome(Topic::Titles), Some(Err(_))))
        .await;

    h.act(Action::SetInput("cb327110547".into()));
    h.act(Action::Resolve);
    h.wait_until(|app| app.state.run.phase == Phase::Ready)
        .await;
    h.act(Action::Start);
    h.wait_until(|app| app.state.run.phase == Phase::Finished)
        .await;
    let asked = server.received_requests().await.unwrap().len();

    h.act(Action::ScanLibrary);
    // One at a time.
    assert!(h.app.update(Action::ScanLibrary).is_empty());
    h.wait_until(|app| app.state.library.scan.done().is_some())
        .await;
    let library = &h.app.state.library;
    let report = library.scan.done().unwrap();
    assert!(report.problems.is_empty(), "{report:?}");
    assert!(report.documents > 0);
    assert_eq!(report.pages, report.documents * 8);
    assert_eq!(library.progress.done, report.documents);

    h.act(Action::Library(LibraryRequest::Tag {
        pages: vec![PageSelection {
            ark: gallica::Ark::new("bpt6k961263c").unwrap(),
            views: vec![1, 2],
        }],
        tags: vec!["vu".into()],
        remove: false,
    }));
    h.act(Action::Library(LibraryRequest::Search(PageQuery {
        tag: Some("vu".into()),
        ..PageQuery::default()
    })));
    let found = |app: &App| match app.state.library.outcome(Topic::Search) {
        Some(Ok(LibraryAnswer::Pages(results))) => Some(results.total),
        _ => None,
    };
    h.wait_until(|app| found(app).is_some()).await;
    assert_eq!(found(&h.app), Some(2));

    // A change asks again what is shown, which stays there meanwhile.
    h.act(Action::Library(LibraryRequest::Tag {
        pages: vec![PageSelection {
            ark: gallica::Ark::new("bpt6k961263c").unwrap(),
            views: vec![1],
        }],
        tags: vec!["vu".into()],
        remove: true,
    }));
    h.wait_until(|app| found(app) == Some(1)).await;
    assert!(matches!(
        h.app.state.library.outcome(Topic::Titles),
        Some(Ok(LibraryAnswer::Titles(titles))) if titles.len() == 1
    ));

    // Another folder is another library.
    let elsewhere = tempfile::tempdir().unwrap();
    h.act(Action::SetOutputDir(elsewhere.path().to_path_buf()));
    h.act(Action::Library(LibraryRequest::Collections));
    assert!(h.app.state.library.get(Topic::Titles).is_none());
    assert_eq!(h.app.state.library.scan, Lookup::Idle);
    assert_eq!(server.received_requests().await.unwrap().len(), asked);
}

#[tokio::test]
async fn items_left_out_are_not_downloaded() {
    let server = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let mut h = Harness::new(settings(&server, out.path()));
    ready(&mut h, "cb327110547").await;
    let leave_out = |items: &[usize], out| Action::LeaveOut {
        items: items.to_vec(),
        out,
    };
    h.act(leave_out(&[0, 1], true));
    h.act(Action::Start);
    assert_eq!(h.app.state.run.phase, Phase::Ready, "nothing to download");

    h.act(leave_out(&[1], false));
    assert_eq!(h.app.state.plan.as_ref().unwrap().estimate.items, 1);
    // Another variant keeps the choice.
    h.act(Action::SetVariant(VariantSpec::MedRes));
    h.act(Action::SetVariant(VariantSpec::HighRes));
    assert_eq!(h.app.state.plan.as_ref().unwrap().estimate.items, 1);
    run(&mut h).await;
    let state = &h.app.state;
    assert_eq!(state.run.phase, Phase::Finished);
    assert_eq!(state.run.items[0].status, ItemStatus::Pending);
    assert_eq!(state.run.items[1].status, ItemStatus::Done);
    let progress = &state.run.progress;
    assert_eq!((progress.items_done, progress.items_total), (1, 1));
    assert_eq!((progress.views_done, progress.views_total), (8, Some(8)));
    let target = out.path().join("cb327110547 - Les Belles images");
    assert!(!target.join("1921/1921-11-03 bpt6k961263c").exists());

    // The job remembers it; another target does not.
    h.act(Action::OpenJob(target.join("job.json")));
    h.wait_until(|a| a.state.run.phase == Phase::Ready).await;
    assert_eq!(h.app.state.left_out.len(), 1);
    ready(&mut h, "cb327110547").await;
    assert!(h.app.state.left_out.is_empty());

    // During a run, for what has not started.
    let elsewhere = tempfile::tempdir().unwrap();
    h.act(Action::SetOutputDir(elsewhere.path().to_path_buf()));
    h.act(Action::Start);
    h.wait_until(|a| a.state.run.current == Some(0)).await;
    h.act(leave_out(&[0, 1], true));
    h.wait_until(|a| !a.state.run.phase.is_active()).await;
    let run = &h.app.state.run;
    assert_eq!(run.items[0].status, ItemStatus::Done);
    assert_eq!(run.items[1].status, ItemStatus::Pending);
    assert_eq!(run.progress.items_total, 1);
}

#[tokio::test]
async fn a_plan_knows_what_is_there_already() {
    let server = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let mut h = Harness::new(settings(&server, out.path()));
    let statuses = |app: &App| {
        app.state
            .run
            .items
            .iter()
            .map(|i| i.status)
            .collect::<Vec<_>>()
    };
    let to_download = |app: &App| app.state.plan.as_ref().unwrap().estimate.items;
    use ItemStatus::{Done, Pending, Skipped};
    ready(&mut h, "cb327110547").await;
    h.act(Action::LeaveOut {
        items: vec![1],
        out: true,
    });
    run(&mut h).await;
    assert_eq!(statuses(&h.app), [Done, Pending]);

    // The same target again.
    ready(&mut h, "cb327110547").await;
    assert_eq!(statuses(&h.app), [Skipped, Pending]);
    assert_eq!(h.app.state.run.items[0].done_views, 8);
    assert_eq!(to_download(&h.app), 1);

    // Another quality, or replacing the files, downloads it again.
    for (other, back) in [
        (
            Action::SetVariant(VariantSpec::MedRes),
            Action::SetVariant(VariantSpec::HighRes),
        ),
        (Action::SetOverwrite(true), Action::SetOverwrite(false)),
        (Action::SetSaveText(true), Action::SetSaveText(false)),
    ] {
        h.act(other);
        assert_eq!(to_download(&h.app), 2);
        h.act(back);
        h.wait_until(|app| to_download(app) == 1).await;
        assert_eq!(statuses(&h.app), [Skipped, Pending]);
    }

    // Only the other one is fetched.
    let before = server.received_requests().await.unwrap().len();
    run(&mut h).await;
    assert_eq!(statuses(&h.app), [Skipped, Done]);
    let progress = &h.app.state.run.progress;
    assert_eq!((progress.items_done, progress.items_total), (2, 2));
    assert_eq!((progress.views_done, progress.views_total), (16, Some(16)));
    let asked = server.received_requests().await.unwrap();
    let asked = asked[before..].iter().map(|r| r.url.to_string());
    assert!(!asked.into_iter().any(|url| url.contains("bpt6k961263c")));

    // Also from the job.
    let target = out.path().join("cb327110547 - Les Belles images");
    h.act(Action::OpenJob(target.join("job.json")));
    h.wait_until(|app| statuses(app) == [Skipped, Skipped])
        .await;
    assert_eq!(to_download(&h.app), 0);
}
