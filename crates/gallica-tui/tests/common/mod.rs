//! A mock Gallica for the integration tests.
#![allow(dead_code)]

use std::path::Path;

use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub fn fixture(name: &str) -> String {
    // Tests start in the crate's folder, with cargo and with nix alike.
    let root = Path::new("../gallica/tests/fixtures/real");
    std::fs::read_to_string(root.join(name)).unwrap()
}

/// An answer saved from the current API.
pub fn gateway(name: &str) -> ResponseTemplate {
    let file = Path::new("../gallica/tests/fixtures/gateway").join(name);
    let body = std::fs::read_to_string(file).unwrap();
    ResponseTemplate::new(200).set_body_raw(body, "text/xml; charset=UTF-8")
}

pub fn xml(name: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(fixture(name), "text/xml; charset=UTF-8")
}

/// A Gallica with one periodical, whose issues of 1921 have highres pages.
pub async fn mock_gallica() -> MockServer {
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
        .and(path("/recherche/sru/gallica/1.0.0/sru"))
        .respond_with(xml("sru.xml"))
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
    Mock::given(method("GET"))
        .and(path_regex(r"\.highres$"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(vec![0xFFu8; 100], "image/jpeg"))
        .mount(&server)
        .await;
    server
}
