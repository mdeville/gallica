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

/// Writes an issue of 8 views to an output directory, as a download does,
/// with the text "Deux chevaliers" on the second. Returns its folder.
pub fn issue_with_text(out: &Path) -> &'static str {
    use gallica_core::gallica::Ark;
    use gallica_core::gallica::document::{parse_oai_record, parse_pagination};
    use gallica_core::job::{ItemMetadata, write_json};
    use gallica_core::layout;

    let folder = "bpt6k961263c - Les Belles images";
    let dir = out.join(folder);
    std::fs::create_dir_all(&dir).unwrap();
    let metadata = ItemMetadata {
        ark: Ark::new("bpt6k961263c").unwrap(),
        record: parse_oai_record(&fixture("oairecord.xml")).unwrap(),
        pagination: parse_pagination(&fixture("pagination.xml")).unwrap(),
        variant: None,
    };
    write_json(&dir.join(layout::METADATA_FILE), &metadata).unwrap();
    for view in 1..=8 {
        std::fs::write(dir.join(format!("f{view:04}.jpg")), [view]).unwrap();
    }
    let text = "un\u{c}Deux chevaliers\u{c}\u{c}\u{c}\u{c}\u{c}\u{c}huit";
    std::fs::write(dir.join(layout::TEXT_FILE), text).unwrap();
    folder
}
