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
