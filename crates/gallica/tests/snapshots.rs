//! Everything the parsers read in the answers saved from the API gateway, to
//! notice the fields a change would lose. After an intended change, run the
//! tests with `INSTA_UPDATE=always` and review the difference.

use gallica::document;
use gallica::iiif::{ImageInfo, Manifest};
use gallica::sru;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/gateway/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

#[test]
fn documents() {
    insta::assert_debug_snapshot!(
        "issue_list",
        document::parse_issue_list(&fixture("issues_1921.xml"), 1921).unwrap()
    );
    insta::assert_debug_snapshot!(
        "oai_record",
        document::parse_oai_record(&fixture("oairecord.xml")).unwrap()
    );
    insta::assert_debug_snapshot!(
        "pagination",
        document::parse_pagination(&fixture("pagination.xml")).unwrap()
    );
}

#[test]
fn text_search() {
    insta::assert_debug_snapshot!(
        "content_search",
        document::parse_content_search(&fixture("contentsearch.xml")).unwrap()
    );
    insta::assert_debug_snapshot!(
        "content_search_page",
        document::parse_content_search(&fixture("contentsearch_page.xml")).unwrap()
    );
    insta::assert_debug_snapshot!("toc", document::parse_toc(fixture("toc.xml")).entries);
}

#[test]
fn search() {
    let results = sru::parse_search_results(&fixture("sru.xml")).unwrap();
    insta::assert_debug_snapshot!("sru_first_record", results.records[0]);
}

#[test]
fn iiif() {
    let info: ImageInfo = serde_json::from_str(&fixture("info.json")).unwrap();
    insta::assert_debug_snapshot!("image_info", info);
    let mut manifest = Manifest::from_json(&fixture("manifest.json")).unwrap();
    manifest.canvases.truncate(1);
    insta::assert_debug_snapshot!("manifest", manifest);
}
