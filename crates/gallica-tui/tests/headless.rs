//! Runs the headless commands in-process against a mock Gallica.

mod common;

use std::process::ExitCode;

use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use common::{mock_gallica, xml};

fn run<S: Into<std::ffi::OsString> + Clone>(args: &[S]) -> ExitCode {
    let mut full: Vec<std::ffi::OsString> = vec!["gallica".into()];
    full.extend(args.iter().cloned().map(Into::into));
    gallica_tui::main_with(full)
}

#[test]
fn info_plan_and_download() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(mock_gallica());
    let out = tempfile::tempdir().unwrap();
    let config = out.path().join("config.toml");
    let base = server.uri();
    let common = [
        "--config",
        config.to_str().unwrap(),
        "--base-url",
        base.as_str(),
        "--no-quotas",
        "--min-interval-ms",
        "0",
        "--contact",
        "test@example.org",
        "--out",
        out.path().to_str().unwrap(),
    ];
    let with = |extra: &[&str]| -> Vec<String> {
        extra
            .iter()
            .chain(common.iter())
            .map(|s| s.to_string())
            .collect()
    };

    assert_eq!(run(&with(&["info", "cb327110547"])), ExitCode::SUCCESS);
    assert_eq!(
        run(&with(&["plan", "cb327110547", "--years", "1921"])),
        ExitCode::SUCCESS
    );

    // Full resolution needs --yes.
    assert_eq!(
        run(&with(&[
            "download",
            "cb327110547",
            "--years",
            "1921",
            "--variant",
            "full"
        ])),
        ExitCode::from(gallica_tui::EXIT_USAGE)
    );

    assert_eq!(
        run(&with(&["download", "cb327110547", "--years", "1921"])),
        ExitCode::SUCCESS
    );
    let issue = out
        .path()
        .join("cb327110547 - Les Belles images/1921/1921-11-03 bpt6k961263c");
    assert!(issue.join("f0008.jpg").is_file());
    assert!(issue.join("done.json").is_file());
    // What is given on the command line is for this invocation only.
    assert!(!config.exists());

    // Bad arguments.
    assert_eq!(
        run(&with(&["download", "cb327110547", "--variant", "huge"])),
        ExitCode::from(gallica_tui::EXIT_USAGE)
    );
    assert_eq!(run(&["--version"]), ExitCode::SUCCESS);
}

#[test]
fn blocked_exit_code() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(403)
                    .set_body_raw("<html>Just a moment...</html>", "text/html"),
            )
            .mount(&server)
            .await;
        server
    });
    let out = tempfile::tempdir().unwrap();
    let config = out.path().join("config.toml");
    let base = server.uri();
    let code = run(&[
        "info",
        "bpt6k961263c",
        "--config",
        config.to_str().unwrap(),
        "--base-url",
        base.as_str(),
        "--no-quotas",
        "--min-interval-ms",
        "0",
    ]);
    assert_eq!(code, ExitCode::from(gallica_tui::EXIT_BLOCKED));
}

/// The exit code of a command against a server that only answers `status`,
/// except for the years of a periodical.
fn exit_code(status: u16, args: &[&str]) -> ExitCode {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(query_param("date", "1921"))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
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
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        server
    });
    let out = tempfile::tempdir().unwrap();
    let config = out.path().join("config.toml");
    let base = server.uri();
    let mut full = args.to_vec();
    full.extend([
        "--config",
        config.to_str().unwrap(),
        "--base-url",
        base.as_str(),
        "--no-quotas",
        "--min-interval-ms",
        "0",
    ]);
    run(&full)
}

#[test]
fn blocked_is_told_from_the_status() {
    // The digits 403 in an ARK mean nothing.
    assert_eq!(
        exit_code(404, &["info", "bpt6k4031234x"]),
        ExitCode::from(gallica_tui::EXIT_USAGE)
    );
    // Blocked while planning, once the target is resolved.
    let plan = ["plan", "cb327110547", "--years", "1921"];
    assert_eq!(
        exit_code(403, &plan),
        ExitCode::from(gallica_tui::EXIT_BLOCKED)
    );
    assert_eq!(
        exit_code(404, &plan),
        ExitCode::from(gallica_tui::EXIT_USAGE)
    );
}

#[test]
fn search_commands() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(mock_gallica());
    let out = tempfile::tempdir().unwrap();
    let config = out.path().join("config.toml");
    let base = server.uri();
    let with = |args: &[&str]| -> Vec<String> {
        let common = [
            "--config",
            config.to_str().unwrap(),
            "--base-url",
            base.as_str(),
            "--no-quotas",
            "--min-interval-ms",
            "0",
        ];
        args.iter().chain(&common).map(|s| s.to_string()).collect()
    };
    let asked = || rt.block_on(server.received_requests()).unwrap();
    let query = |name: &str| -> Option<String> {
        let requests = asked();
        let value = requests.last()?.url.query_pairs().find(|(k, _)| k == name);
        value.map(|(_, v)| v.into_owned())
    };

    let search = ["search", "belles", "images", "--kind", "periodical"];
    assert_eq!(run(&with(&search)), ExitCode::SUCCESS);
    assert_eq!(
        query("query").unwrap(),
        r#"(gallica all "belles images") and (dc.type all "fascicule")"#
    );
    assert_eq!(query("maximumRecords").unwrap(), "20");
    // The years of the command line are those of publication.
    let search = [
        "search", "--title", "figaro", "--years", "1838", "--start", "21",
    ];
    assert_eq!(run(&with(&search)), ExitCode::SUCCESS);
    assert!(query("query").unwrap().contains("1838/01/01"));
    assert_eq!(query("startRecord").unwrap(), "21");

    let text = ["search-text", "bpt6k961263c", "paris"];
    assert_eq!(run(&with(&text)), ExitCode::SUCCESS);
    assert_eq!(query("query").unwrap(), "paris");
    let text = ["search-text", "bpt6k961263c", "paris", "--view", "1"];
    assert_eq!(run(&with(&text)), ExitCode::SUCCESS);
    assert_eq!(query("page").unwrap(), "1");

    // Nothing to search, and a periodical: no request.
    let before = asked().len();
    let usage = ExitCode::from(gallica_tui::EXIT_USAGE);
    assert_eq!(run(&with(&["search"])), usage);
    assert_eq!(run(&with(&["search", "x", "--kind", "novel"])), usage);
    assert_eq!(run(&with(&["search-text", "cb327110547", "paris"])), usage);
    assert_eq!(asked().len(), before);
}

#[test]
fn a_blocked_search_exits_with_3() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        server
    });
    let out = tempfile::tempdir().unwrap();
    let config = out.path().join("config.toml");
    let base = server.uri();
    for command in [
        &["search", "figaro"][..],
        &["search-text", "bpt6k961263c", "paris"],
    ] {
        let mut args = command.to_vec();
        args.extend([
            "--config",
            config.to_str().unwrap(),
            "--base-url",
            base.as_str(),
            "--no-quotas",
            "--min-interval-ms",
            "0",
        ]);
        assert_eq!(run(&args), ExitCode::from(gallica_tui::EXIT_BLOCKED));
    }
}

#[test]
fn library_commands() {
    let out = tempfile::tempdir().unwrap();
    let dir = out.path().to_str().unwrap();
    let config = out.path().join("config.toml");
    let library = |args: &[&str]| {
        let mut full = vec!["library"];
        full.extend(args);
        full.extend(["--out", dir, "--config", config.to_str().unwrap()]);
        run(&full)
    };
    let usage = ExitCode::from(gallica_tui::EXIT_USAGE);
    // Not before a scan.
    assert_eq!(library(&["list"]), usage);

    let folder = common::issue_with_text(out.path());
    let ark = "bpt6k961263c";
    let csv = out.path().join("corpus.csv");
    let csv = csv.to_str().unwrap();
    let backup = out.path().join("backup.jsonl.gz");
    let backup = backup.to_str().unwrap();
    for args in [
        &["scan"][..],
        &["scan", "--json"],
        &["list"],
        &["list", "cb327110547"],
        &[
            "search",
            "l'chevalier",
            "--years",
            "1923",
            "--in",
            "belles images",
        ],
        &["search", "chevalier", "--json"],
        &["show", ark, "2"],
        &[
            "show",
            "https://gallica.bnf.fr/ark:/12148/bpt6k961263c/f2.item",
        ],
        &["tag", ark, "1-3", "Moyen Âge", "chevaliers"],
        &["tag", ark, "3", "chevaliers", "--remove"],
        &["note", ark, "2", "à", "revoir"],
        &["note", ark, "2", "--remove"],
        &["collection", "add", "Corpus", ark, "1,2"],
        &["collection", "remove", "Corpus", ark, "1"],
        &["collection", "list"],
        &["collection", "export", "Corpus", csv],
        &[
            "collection",
            "export",
            "Corpus",
            csv,
            "--format",
            "json",
            "--overwrite",
        ],
        &["export", backup],
        &["collection", "delete", "Corpus"],
        &["import", backup],
        &["search", "--collection", "corpus"],
    ] {
        assert_eq!(library(args), ExitCode::SUCCESS, "{args:?}");
    }
    let json = std::fs::read_to_string(csv).unwrap();
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json.as_array().unwrap().len(), 1);
    assert_eq!(
        json[0]["tags"],
        serde_json::json!(["chevaliers", "Moyen Âge"])
    );

    for args in [
        &["show", ark][..],
        &["show", ark, "9"],
        &["list", "bpt6k0"],
        &["tag", ark, "3-1", "x"],
        &["note", ark, "2"],
        &["search"],
        &["export", backup],
        &["collection", "export", "Corpus", backup],
        &["collection", "delete", "Autre"],
    ] {
        assert_eq!(library(args), usage, "{args:?}");
    }

    // What cannot be read is a failure in part.
    std::fs::write(out.path().join(folder).join("metadata.json"), "{").unwrap();
    let partial = ExitCode::from(gallica_tui::EXIT_PARTIAL);
    assert_eq!(library(&["scan"]), partial);
}
