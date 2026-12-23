//! Runs the MCP server in-process, a client on the other end of a pipe or of
//! an HTTP connection, against a mock Gallica.

mod common;

use std::path::Path;

use gallica_core::Settings;
use gallica_core::gallica::Quotas;
use gallica_mcp::{Server, http};
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use common::mock_gallica;

const TOKEN: &str = "a-long-enough-token";

type Client = RunningService<RoleClient, ()>;

fn settings(gallica: &MockServer, out: &Path) -> Settings {
    Settings {
        contact: Some("test@example.org".into()),
        output_dir: out.to_path_buf(),
        base_url: Some(gallica.uri()),
        quotas: Some(Quotas::unlimited()),
        min_request_interval_ms: Some(0),
        ..Settings::default()
    }
}

async fn connect(settings: Settings) -> Client {
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    let server = Server::new(settings, false).unwrap();
    tokio::spawn(async move {
        let service = server.serve(server_io).await.unwrap();
        let _ = service.waiting().await;
    });
    ().serve(client_io).await.unwrap()
}

async fn call(client: &Client, tool: &'static str, arguments: Value) -> CallToolResult {
    let arguments = arguments.as_object().unwrap().clone();
    client
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
        .await
        .unwrap()
}

/// The structured answer of a call that succeeded.
fn answer(result: &CallToolResult) -> &Value {
    assert_ne!(result.is_error, Some(true), "{result:?}");
    result.structured_content.as_ref().unwrap()
}

/// The message of a call that failed.
fn error(result: &CallToolResult) -> String {
    assert_eq!(result.is_error, Some(true), "{result:?}");
    result
        .content
        .iter()
        .filter_map(|c| c.as_text())
        .map(|t| t.text.as_str())
        .collect()
}

#[tokio::test]
async fn lists_its_tools() {
    let gallica = MockServer::start().await;
    let out = tempfile::tempdir().unwrap();
    let client = connect(settings(&gallica, out.path())).await;

    let info = client.peer_info().unwrap();
    assert_eq!(info.server_info.as_ref().unwrap().name, "gallica");
    assert!(info.instructions.as_deref().unwrap().contains("quotas"));

    let tools = client.list_all_tools().await.unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    assert_eq!(
        names,
        [
            "download",
            "info",
            "library_page",
            "library_search",
            "plan",
            "search",
            "search_text"
        ]
    );
    for tool in &tools {
        assert!(tool.description.is_some(), "{}", tool.name);
        assert!(tool.output_schema.is_some(), "{}", tool.name);
    }
    // The plan options of `download` sit beside its own.
    let download = serde_json::to_value(&tools[0].input_schema).unwrap();
    assert_eq!(download["required"], json!(["target"]));
    for property in ["target", "years", "variant", "output_dir", "confirm_full"] {
        assert!(download["properties"][property].is_object(), "{property}");
    }
    // Nothing was asked of Gallica.
    assert!(gallica.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn info_plan_and_download() {
    let gallica = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let client = connect(settings(&gallica, out.path())).await;

    let result = call(&client, "info", json!({"target": "cb327110547"})).await;
    let info = answer(&result);
    assert_eq!(info["kind"], "periodical");
    assert_eq!(info["ark"], "cb327110547");
    assert!(info["years"].as_array().unwrap().contains(&json!(1921)));
    // Describing a periodical does not plan it: no year was listed.
    let requests = gallica.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|r| !r.url.query().unwrap_or("").contains("date=1921"))
    );

    let args = json!({"target": "cb327110547", "years": "1921", "max_issues": 1});
    let result = call(&client, "plan", args.clone()).await;
    let plan = answer(&result);
    assert_eq!(plan["target"]["ark"], "cb327110547");
    assert_eq!(plan["variant"], "highres");
    assert_eq!(plan["items_total"], 1);
    assert_eq!(plan["items"].as_array().unwrap().len(), 1);
    assert_eq!(plan["items_omitted"], 0);
    let ark = plan["items"][0]["ark"].as_str().unwrap().to_string();
    let date = plan["items"][0]["date"].as_str().unwrap().to_string();
    // Planning writes nothing.
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);

    // The largest images need the agreement of the user.
    let mut full = args.clone();
    full["variant"] = json!("full");
    let result = call(&client, "download", full).await;
    assert!(error(&result).contains("confirm_full"));
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);

    let result = call(&client, "download", args.clone()).await;
    let report = answer(&result);
    assert_eq!(report["outcome"], "finished");
    assert_eq!(report["items_done"], 1);
    assert_eq!(report["items_failed"], 0);
    let views = report["views_fetched"].as_u64().unwrap();
    assert!(views > 0);
    let issue = Path::new(report["directory"].as_str().unwrap())
        .join("1921")
        .join(format!("{date} {ark}"));
    assert!(issue.join("f0001.jpg").is_file(), "{}", issue.display());
    assert!(issue.join("done.json").is_file());

    // Again: everything is there, nothing is fetched.
    let result = call(&client, "download", args).await;
    let report = answer(&result);
    assert_eq!(report["outcome"], "finished");
    assert_eq!(report["views_fetched"], 0);
    assert_eq!(report["views_done"], views);
}

#[tokio::test]
async fn bad_arguments_are_errors() {
    let gallica = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let mut no_contact = settings(&gallica, out.path());
    no_contact.contact = None;
    let client = connect(no_contact).await;

    let result = call(&client, "info", json!({"target": "  "})).await;
    assert!(error(&result).contains("empty"));
    let args = json!({"target": "cb327110547", "variant": "huge"});
    assert_eq!(call(&client, "plan", args).await.is_error, Some(true));
    let args = json!({"target": "cb327110547", "years": "long ago"});
    assert_eq!(call(&client, "plan", args).await.is_error, Some(true));
    // None of these reached Gallica.
    assert!(gallica.received_requests().await.unwrap().is_empty());

    // The arguments must fit the schema.
    let result = call(&client, "info", json!({})).await;
    assert!(error(&result).contains("target"));

    // No download without a contact address.
    let args = json!({"target": "cb327110547", "years": "1921"});
    let result = call(&client, "download", args).await;
    assert!(error(&result).contains("contact"));
    assert!(gallica.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn says_when_blocked() {
    let gallica = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(403).set_body_raw("<html>Just a moment...</html>", "text/html"),
        )
        .mount(&gallica)
        .await;
    let out = tempfile::tempdir().unwrap();
    let client = connect(settings(&gallica, out.path())).await;

    let result = call(&client, "info", json!({"target": "bpt6k961263c"})).await;
    let message = error(&result);
    assert!(message.contains("Do not retry"), "{message}");
    // A blocked client is not retried.
    assert_eq!(gallica.received_requests().await.unwrap().len(), 1);
}

/// Serves over HTTP on a free local port and returns the address of the
/// endpoint.
async fn listen(settings: Settings) -> String {
    listen_with(settings, Some(TOKEN.into())).await
}

async fn listen_with(settings: Settings, token: Option<String>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}{}", listener.local_addr().unwrap(), http::PATH);
    let server = Server::new(settings, false).unwrap();
    tokio::spawn(http::serve(
        server,
        listener,
        token,
        vec![],
        CancellationToken::new(),
    ));
    url
}

const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{
    "protocolVersion":"2025-06-18","capabilities":{},
    "clientInfo":{"name":"test","version":"0"}}}"#;

/// The status of an `initialize` request sent with this `Authorization`.
async fn initialize(url: &str, authorization: Option<&str>) -> reqwest::Response {
    let mut request = reqwest::Client::new()
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(INITIALIZE);
    if let Some(authorization) = authorization {
        request = request.header("Authorization", authorization);
    }
    request.send().await.unwrap()
}

#[tokio::test]
async fn http_needs_the_token() {
    let gallica = MockServer::start().await;
    let out = tempfile::tempdir().unwrap();
    let url = listen(settings(&gallica, out.path())).await;

    let response = initialize(&url, None).await;
    assert_eq!(response.status(), 401);
    assert_eq!(response.headers()["www-authenticate"], "Bearer");
    for wrong in [
        "Bearer ".to_string(),
        "Bearer a-long-enough-tokem".to_string(),
        format!("Bearer {TOKEN}x"),
        format!("Basic {TOKEN}"),
        TOKEN.to_string(),
    ] {
        assert_eq!(
            initialize(&url, Some(&wrong)).await.status(),
            401,
            "{wrong}"
        );
    }
    // Other paths are closed as well.
    let other = url.replace(http::PATH, "/");
    assert_eq!(initialize(&other, None).await.status(), 401);

    let response = initialize(&url, Some(&format!("Bearer {TOKEN}"))).await;
    assert_eq!(response.status(), 200);
    assert!(response.text().await.unwrap().contains("serverInfo"));
    // A name the server was not told about is refused, token or not.
    let response = reqwest::Client::new()
        .post(&url)
        .header("Host", "gallica.example.org")
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("Authorization", format!("Bearer {TOKEN}"))
        .body(INITIALIZE)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
}

#[tokio::test]
async fn http_without_a_token_is_open() {
    let gallica = MockServer::start().await;
    let out = tempfile::tempdir().unwrap();
    let url = listen_with(settings(&gallica, out.path()), None).await;

    assert_eq!(initialize(&url, None).await.status(), 200);
    // A token nobody asked for does no harm.
    let response = initialize(&url, Some("Bearer whatever")).await;
    assert_eq!(response.status(), 200);
    // The rest of the protection stays: clients do not choose the folder.
    let config = StreamableHttpClientTransportConfig::with_uri(url);
    let transport = StreamableHttpClientTransport::from_config(config);
    let client = ().serve(transport).await.unwrap();
    let args = json!({"target": "cb327110547", "output_dir": out.path()});
    assert!(error(&call(&client, "download", args).await).contains("output_dir"));
    assert!(gallica.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn downloads_over_http() {
    let gallica = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let url = listen(settings(&gallica, out.path())).await;
    let connect = || async {
        let config = StreamableHttpClientTransportConfig::with_uri(url.clone()).auth_header(TOKEN);
        let transport = StreamableHttpClientTransport::from_config(config);
        ().serve(transport).await.unwrap()
    };
    let client = connect().await;

    let tools = client.list_all_tools().await.unwrap();
    assert_eq!(tools.len(), 7);
    let result = call(&client, "info", json!({"target": "cb327110547"})).await;
    assert_eq!(answer(&result)["kind"], "periodical");

    // A client on another machine does not choose where files go.
    let args = json!({"target": "cb327110547", "years": "1921", "max_issues": 1});
    let mut elsewhere = args.clone();
    let other = tempfile::tempdir().unwrap();
    elsewhere["output_dir"] = json!(other.path());
    let result = call(&client, "download", elsewhere).await;
    assert!(error(&result).contains("output_dir"));
    assert_eq!(std::fs::read_dir(other.path()).unwrap().count(), 0);

    let result = call(&client, "download", args.clone()).await;
    let report = answer(&result);
    assert_eq!(report["outcome"], "finished");
    assert!(report["views_fetched"].as_u64().unwrap() > 0);
    assert!(Path::new(report["directory"].as_str().unwrap()).starts_with(out.path()));

    // Another session works on the same engine: it finds the files there.
    let second = connect().await;
    let result = call(&second, "download", args).await;
    assert_eq!(answer(&result)["views_fetched"], 0);
}

/// The value of a parameter of the latest request Gallica received.
async fn sent(gallica: &MockServer, name: &str) -> Option<String> {
    let requests = gallica.received_requests().await.unwrap();
    let value = requests.last()?.url.query_pairs().find(|(k, _)| k == name);
    value.map(|(_, v)| v.into_owned())
}

#[tokio::test]
async fn searches_the_catalogue() {
    let gallica = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let client = connect(settings(&gallica, out.path())).await;

    let args = json!({"title": "figaro", "kind": "periodical", "years": "1830-1840", "limit": 5});
    let result = call(&client, "search", args).await;
    let page = answer(&result);
    assert_eq!(page["total"], 557);
    assert_eq!(page["start"], 1);
    let results = page["results"].as_array().unwrap();
    assert_eq!(page["next_start"], 1 + results.len() as u64);
    assert_eq!(results[0]["ark"], "cb34447474s");
    assert_eq!(results[0]["title"], "Figaro (Paris. 1838)");
    assert!(
        results[0]["url"]
            .as_str()
            .unwrap()
            .contains("ark:/12148/cb34447474s")
    );
    assert_eq!(
        sent(&gallica, "query").await.unwrap(),
        "(dc.title all \"figaro\") and (dc.type all \"fascicule\") and \
         (gallicapublication_date >= \"1830/01/01\") and \
         (gallicapublication_date <= \"1840/12/31\")"
    );
    assert_eq!(sent(&gallica, "maximumRecords").await.unwrap(), "5");

    // The next page, with a query in CQL.
    let args = json!({"cql": "dc.title adj \"le figaro\"", "start": 51, "limit": 500});
    let result = call(&client, "search", args).await;
    assert_eq!(answer(&result)["start"], 51);
    assert_eq!(
        sent(&gallica, "query").await.unwrap(),
        "dc.title adj \"le figaro\""
    );
    assert_eq!(sent(&gallica, "startRecord").await.unwrap(), "51");
    assert_eq!(sent(&gallica, "maximumRecords").await.unwrap(), "50");

    // What cannot be searched is not sent.
    let asked = gallica.received_requests().await.unwrap().len();
    assert!(error(&call(&client, "search", json!({})).await).contains("Nothing to search"));
    let result = call(&client, "search", json!({"text": "x", "kind": "novel"})).await;
    assert!(error(&result).contains("book"));
    let result = call(&client, "search", json!({"text": "x", "years": "long ago"})).await;
    assert_eq!(result.is_error, Some(true));
    assert_eq!(gallica.received_requests().await.unwrap().len(), asked);
}

#[tokio::test]
async fn searches_the_text_of_a_document() {
    let gallica = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let client = connect(settings(&gallica, out.path())).await;

    let args = json!({"target": "bpt6k961263c", "query": "paris"});
    let result = call(&client, "search_text", args).await;
    let found = answer(&result);
    assert_eq!(found["ark"], "bpt6k961263c");
    assert_eq!(found["count"], 2);
    assert_eq!(found["matches_omitted"], 0);
    let matches = found["matches"].as_array().unwrap();
    assert_eq!(matches[1]["view"], 7);
    assert!(matches[1]["excerpt"].as_str().unwrap().contains("Paris"));
    assert_eq!(matches[1]["found"], json!(["Paris"]));
    assert!(matches[1].get("boxes").is_none());

    // On one view: where the words are.
    let args = json!({"target": "bpt6k961263c", "query": "paris", "view": 1});
    let result = call(&client, "search_text", args).await;
    let found = answer(&result);
    assert_eq!(found["view"], 1);
    let boxes = found["matches"][0]["boxes"].as_array().unwrap();
    assert_eq!(boxes.len(), 5);
    assert_eq!(
        boxes[0],
        json!({"x": 185, "y": 594, "width": 237, "height": 36})
    );
    assert_eq!(sent(&gallica, "page").await.unwrap(), "1");

    // A periodical has no text of its own.
    let asked = gallica.received_requests().await.unwrap().len();
    let args = json!({"target": "cb327110547", "query": "paris"});
    assert!(error(&call(&client, "search_text", args).await).contains("periodical"));
    let args = json!({"target": "bpt6k961263c", "query": " "});
    assert_eq!(
        call(&client, "search_text", args).await.is_error,
        Some(true)
    );
    assert_eq!(gallica.received_requests().await.unwrap().len(), asked);
}

#[tokio::test]
async fn reads_the_library() {
    let gallica = MockServer::start().await;
    let out = tempfile::tempdir().unwrap();
    let client = connect(settings(&gallica, out.path())).await;
    let search = json!({"query": "chevalier"});
    let refused = call(&client, "library_search", search.clone()).await;
    assert!(error(&refused).contains("no library"));

    let folder = common::issue_with_text(out.path());
    gallica_core::library::scan(out.path(), || false, |_| {}).unwrap();
    let result = call(&client, "library_search", search).await;
    let found = answer(&result);
    assert_eq!(found["total"], 1);
    let page = &found["pages"][0];
    assert_eq!(
        (&page["ark"], &page["view"]),
        (&json!("bpt6k961263c"), &json!(2))
    );
    assert_eq!(page["excerpt"], "Deux [chevaliers]");

    let result = call(&client, "library_page", json!({"target": page["url"]})).await;
    let page = answer(&result);
    assert_eq!(page["text"], "Deux chevaliers");
    assert_eq!(page["path"], format!("{folder}/f0002.jpg"));

    let args = json!({"target": "bpt6k961263c"});
    assert!(error(&call(&client, "library_page", args).await).contains("view"));
    // All of it stays on this machine.
    assert!(gallica.received_requests().await.unwrap().is_empty());
}

/// As the desktop application starts it: beside an engine that runs, on its
/// client, until it is stopped.
#[tokio::test]
async fn starts_beside_an_application() {
    let gallica = mock_gallica().await;
    let out = tempfile::tempdir().unwrap();
    let settings = settings(&gallica, out.path());
    let (tx, _rx) = gallica_core::engine::channel();
    let handle = tokio::runtime::Handle::current();
    let engine = gallica_core::Engine::new(&settings, tx, handle.clone()).unwrap();

    let server = Server::beside(settings, engine.client().clone(), handle);
    let addr = "127.0.0.1:0".parse().unwrap();
    let mut running = http::start(server, addr, None, vec![]).await.unwrap();
    assert!(!running.authenticated());
    assert_ne!(running.addr().port(), 0);
    assert!(running.url().ends_with("/mcp"));

    let config = StreamableHttpClientTransportConfig::with_uri(running.url());
    let transport = StreamableHttpClientTransport::from_config(config);
    let client = ().serve(transport).await.unwrap();
    let result = call(&client, "info", json!({"target": "cb327110547"})).await;
    assert_eq!(answer(&result)["kind"], "periodical");
    // Full resolution is not agreed to in advance.
    let args = json!({"target": "cb327110547", "years": "1921", "variant": "full"});
    assert!(error(&call(&client, "download", args).await).contains("confirm_full"));

    // The address is taken while it runs, and free once it is stopped.
    let taken = Server::new(self::settings(&gallica, out.path()), false).unwrap();
    assert!(
        http::start(taken, running.addr(), None, vec![])
            .await
            .is_err()
    );
    drop(client);
    running.stop();
    tokio::time::timeout(std::time::Duration::from_secs(10), running.stopped())
        .await
        .expect("the server stops");
    assert!(running.is_finished());
    assert!(initialize_fails(&running.url()).await);
}

async fn initialize_fails(url: &str) -> bool {
    reqwest::Client::new()
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .body(INITIALIZE)
        .send()
        .await
        .is_err()
}
