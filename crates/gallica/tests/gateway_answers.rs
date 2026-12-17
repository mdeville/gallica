//! Parser checks against answers saved from the API gateway
//! (`openapi.bnf.fr`) on 2026-12-17: periodical "Les Belles images",
//! ark:/12148/cb327110547, and its issue bpt6k961287k. The answers in
//! `fixtures/real` came from `gallica.bnf.fr` before the migration.

use gallica::document::{self, TocFormat};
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
fn issues() {
    let years = document::parse_issue_years(&fixture("issues_years.xml")).unwrap();
    assert_eq!(years.parent_ark, "cb327110547/date");
    assert_eq!(years.total_issues, Some(1186));
    assert_eq!(years.years.first(), Some(&1905));
    assert_eq!(years.years.last(), Some(&1936));

    let list = document::parse_issue_list(&fixture("issues_1921.xml"), 1921).unwrap();
    assert_eq!(list.issues.len(), 2);
    assert_eq!(list.issues[0].ark.name(), "bpt6k961263c");
    assert_eq!(list.issues[0].label, "03 novembre 1921");
    assert_eq!(list.issues[1].date().unwrap().to_string(), "1921-11-10");
}

#[test]
fn oai_record() {
    let rec = document::parse_oai_record(&fixture("oairecord.xml")).unwrap();
    assert_eq!(rec.ark().unwrap().name(), "bpt6k961287k");
    assert_eq!(rec.dc.title(), Some("Les Belles images"));
    assert_eq!(rec.dc.date(), Some("1923-08-16"));
    assert_eq!(rec.dc.periodical_ark().unwrap().name(), "cb327110547");
    assert_eq!(rec.typedoc.as_deref(), Some("fascicule"));
    assert_eq!(rec.ocr_quality, Some(87.43));
    assert!(rec.has_full_text());
    assert!(rec.dc.is_public_domain());
    assert_eq!(rec.visibility_rights.as_deref(), Some("all"));
}

#[test]
fn pagination() {
    let p = document::parse_pagination(&fixture("pagination.xml")).unwrap();
    assert_eq!(p.view_count(), 8);
    assert_eq!(p.pages.len(), 8);
    assert_eq!(
        (p.pages[0].width, p.pages[0].height),
        (Some(4318), Some(6085))
    );
    assert_eq!(p.pages[1].label.as_deref(), Some("2"));
}

#[test]
fn content_search_occurrences_and_positions() {
    let r = document::parse_content_search(&fixture("contentsearch.xml")).unwrap();
    assert_eq!(r.query, "paris");
    assert_eq!(r.count, 2);
    assert_eq!(r.items[0].page, Some(1));
    assert!(r.items[0].highlights.iter().any(|h| h == "PARIS"));
    assert!(!r.items[0].excerpt.contains('<'));
    assert!(!r.items[0].excerpt.contains("&#"));
    assert!(r.items[0].words.is_empty());

    let r = document::parse_content_search(&fixture("contentsearch_page.xml")).unwrap();
    assert_eq!(r.items.len(), 1);
    let item = &r.items[0];
    assert_eq!(item.page, Some(1));
    assert_eq!(
        (item.page_width, item.page_height),
        (Some(4318), Some(6085))
    );
    assert_eq!(item.words.len(), 5);
    assert_eq!(item.words[0].id, "PAG_00000001_ST000077");
    assert_eq!(
        (
            item.words[0].x,
            item.words[0].y,
            item.words[0].width,
            item.words[0].height
        ),
        (185, 594, 237, 36)
    );
}

#[test]
fn toc_is_tei() {
    let toc = document::parse_toc(fixture("toc.xml"));
    assert_eq!(toc.format, TocFormat::Tei);
    assert_eq!(toc.entries.len(), 2);
    assert_eq!(toc.entries[0].text, "LA PLAGE D'ETRETAT");
    assert_eq!(toc.entries[1].page_label.as_deref(), Some("245"));
}

#[test]
fn sru_still_links_to_gallica() {
    let r = sru::parse_search_results(&fixture("sru.xml")).unwrap();
    assert_eq!(r.query, "dc.title all \"figaro\"");
    assert_eq!(r.number_of_records, 567);
    assert_eq!(r.records.len(), 5);
    let first = &r.records[0];
    assert_eq!(first.title(), Some("Figaro (Paris. 1838)"));
    assert_eq!(first.ark().unwrap().name(), "cb34447474s");
    assert_eq!(
        first.representative_ark.as_ref().unwrap().name(),
        "bpt6k269136x"
    );
    // The records keep the addresses of the web site, not of the gateway.
    assert_eq!(
        first.highres.as_deref(),
        Some("https://gallica.bnf.fr/ark:/12148/bpt6k269136x.highres")
    );
}

#[test]
fn iiif_image_api_3() {
    let info: ImageInfo = serde_json::from_str(&fixture("info.json")).unwrap();
    assert_eq!(
        info.id,
        "https://openapi.bnf.fr/image/iiif/gallica/1.0.0/image/v3/ark:/12148/bpt6k961287k/f1"
    );
    assert_eq!((info.width, info.height), (4318, 6085));
    assert_eq!((info.max_width, info.max_height), (Some(4318), Some(6085)));
    assert_eq!(info.profile.as_str(), Some("level2"));
    assert_eq!(info.preferred_formats, vec!["webp", "jpg"]);
    assert!(info.tiles.is_empty());
}

#[test]
fn iiif_presentation_api_3() {
    let m = Manifest::from_json(&fixture("manifest.json")).unwrap();
    assert_eq!(
        m.id,
        "https://openapi.bnf.fr/presentation/iiif/gallica/1.0.0/presentation/v3/ark:/12148/bpt6k961287k/manifest.json"
    );
    assert_eq!(
        m.label.as_deref(),
        Some("BnF, département Droit, économie, politique, JO-55958")
    );
    assert_eq!(m.summary.as_deref(), Some("Les Belles images"));
    assert_eq!(
        m.attribution.as_deref(),
        Some("Bibliothèque nationale de France, département Droit, économie, politique, JO-55958")
    );
    assert!(
        m.license
            .as_deref()
            .unwrap()
            .contains("rightsstatements.org")
    );
    assert!(
        m.metadata
            .iter()
            .any(|(k, v)| k == "Langue" && v == "Français"),
        "{:?}",
        m.metadata
    );
    assert_eq!(m.canvases.len(), 8);
    let c = &m.canvases[0];
    assert_eq!(c.view, 1);
    assert_eq!(c.label.as_deref(), Some("NP"));
    assert_eq!((c.width, c.height), (Some(4318), Some(6085)));
    assert_eq!(
        c.service_id.as_deref(),
        Some("https://openapi.bnf.fr/image/iiif/gallica/1.0.0/image/v3/ark:/12148/bpt6k961287k/f1")
    );
    assert_eq!(
        c.image_url.as_deref(),
        Some(
            "https://openapi.bnf.fr/image/iiif/gallica/1.0.0/image/v3/ark:/12148/bpt6k961287k/f1/full/max/0/default.webp"
        )
    );
    assert!(
        c.thumbnail
            .as_deref()
            .unwrap()
            .ends_with("/f1/full/,120/0/default.webp")
    );
    assert_eq!(m.canvases[7].view, 8);
}
