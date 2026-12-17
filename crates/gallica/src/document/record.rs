//! `OAIRecord`: the bibliographic record of a document.

use crate::ark::Ark;
use crate::dc::DublinCore;
use crate::error::{Error, Result};
use crate::xml::Element;

/// The bibliographic record of a document, from the `OAIRecord` service.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct OaiRecord {
    /// OAI identifier, e.g. `oai:bnf.fr:gallica/ark:/12148/bpt6k5738219s`.
    pub identifier: Option<String>,
    /// OAI datestamp (`YYYY-MM-DD`).
    pub datestamp: Option<String>,
    /// OAI sets, e.g. `gallica:typedoc:monographies`.
    pub set_specs: Vec<String>,
    /// The Dublin Core record.
    pub dc: DublinCore,
    /// Document type: `monographies`, `fascicules`, `images`, `sonore`, `video`...
    pub typedoc: Option<String>,
    /// Average OCR quality (0-100). Full text search is available above ~50.
    pub ocr_quality: Option<f32>,
    /// Digital provenance (`bnf.fr` for BnF scans).
    pub provenance: Option<String>,
    /// Physical source / shelfmark.
    pub source: Option<String>,
    /// Display title.
    pub title: Option<String>,
    /// Display date.
    pub date: Option<String>,
    /// Number of issues (`nbIssue` attribute of `<date>`).
    pub nb_issue: Option<u32>,
    /// `text` when the document is OCRed and indexed.
    pub mode_indexation: Option<String>,
    /// Dewey sub-class.
    pub sdewey: Option<String>,
    /// Date of first indexation (`DD/MM/YYYY`).
    pub first_indexation_date: Option<String>,
    /// Visibility rights (`all`...).
    pub visibility_rights: Option<String>,
    /// Audio tracks, for sound documents.
    pub sounds: Vec<MediaTrack>,
    /// Video file URL, for moving images.
    pub video: Option<String>,
}

impl OaiRecord {
    /// The document ARK, from the Dublin Core identifiers or the OAI header.
    pub fn ark(&self) -> Option<Ark> {
        self.dc.ark().or_else(|| {
            self.identifier
                .as_deref()
                .and_then(|id| id.split_once("gallica/"))
                .and_then(|(_, rest)| Ark::parse(rest).ok())
        })
    }

    /// `true` when the document has indexed full text.
    pub fn has_full_text(&self) -> bool {
        self.mode_indexation.as_deref() == Some("text")
            || self.ocr_quality.map(|q| q >= 50.0).unwrap_or(false)
    }
}

/// An audio track attached to a page.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct MediaTrack {
    /// Page (view) number the track belongs to.
    pub page: Option<u32>,
    /// Track title.
    pub title: Option<String>,
    /// File URL.
    pub file: String,
}

/// Parses an `OAIRecord` answer.
pub fn parse_oai_record(xml: &str) -> Result<OaiRecord> {
    let root = Element::parse(xml, "OAIRecord")?;
    if root.name != "results" {
        return Err(Error::xml(
            "OAIRecord",
            format!("unexpected root <{}>", root.name),
        ));
    }
    if root
        .attr("countResults")
        .map(|c| c.trim() == "0")
        .unwrap_or(false)
        || root.child("notice").is_none()
    {
        return Err(Error::NotFound("OAIRecord: no notice in answer".into()));
    }
    let mut rec = OaiRecord::default();
    if let Some(header) = root.find("header") {
        rec.identifier = header.child_text("identifier");
        rec.datestamp = header.child_text("datestamp");
        rec.set_specs = header.children("setSpec").map(|e| e.text()).collect();
    }
    if let Some(dc) = root.find("dc") {
        rec.dc = DublinCore::from_element(dc);
    }
    rec.typedoc = root.child_text("typedoc");
    rec.ocr_quality = root.child("nqamoyen").and_then(|e| e.parse_text());
    rec.provenance = root.child_text("provenance");
    rec.source = root.child_text("source");
    rec.title = root.child_text("title");
    if let Some(d) = root.child("date") {
        rec.date = Some(d.text());
        rec.nb_issue = d.attr("nbIssue").and_then(|s| s.parse().ok());
    }
    rec.mode_indexation = root.child_text("mode_indexation");
    rec.sdewey = root.child_text("sdewey");
    rec.first_indexation_date = root.child_text("first_indexation_date");
    rec.visibility_rights = root.child_text("visibility_rights");
    if let Some(sounds) = root.child("sounds") {
        for page in sounds.children("page") {
            let num = page.attr("num").and_then(|s| s.parse().ok());
            for media in page.children("media") {
                if let Some(file) = media.child_text("file") {
                    rec.sounds.push(MediaTrack {
                        page: num,
                        title: media.child_text("title"),
                        file,
                    });
                }
            }
        }
    }
    rec.video = root.child("video").and_then(|v| v.child_text("file"));
    Ok(rec)
}
