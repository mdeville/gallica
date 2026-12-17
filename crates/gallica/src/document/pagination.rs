//! `Pagination`: the structure and page list of a document.

use crate::error::{Error, Result};
use crate::xml::{Element, parse_bool};

/// The structure and page list of a document, from the `Pagination` service.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Pagination {
    /// The view Gallica opens by default (title page, cover). `<1` means first.
    pub first_displayed_page: Option<i32>,
    /// Whether the document has a table of contents (`Toc` service usable).
    pub has_toc: bool,
    /// View number of the table of contents, if any.
    pub toc_location: Option<u32>,
    /// Whether the document has indexed text.
    pub has_content: bool,
    /// Shelfmark of the digital document (`NUMM-...`).
    pub id_upn: Option<String>,
    /// Number of image views.
    pub nb_vue_images: Option<u32>,
    /// Number of audio views (audio documents only).
    pub nb_vue_audio: Option<u32>,
    /// The pages, in view order.
    pub pages: Vec<Page>,
}

impl Pagination {
    /// The number of views: `nbVueImages` when present, else the page count.
    pub fn view_count(&self) -> u32 {
        self.nb_vue_images.unwrap_or(self.pages.len() as u32)
    }
}

/// One page (view) of a document.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Page {
    /// Sequential view number; the value to use in `f<N>` qualifiers.
    pub order: u32,
    /// Printed page label (`NP` when unnumbered).
    pub label: Option<String>,
    /// Type of the label: `N` (none), `A` (arabic), `R` (roman).
    pub pagination_type: Option<String>,
    /// Caption, for maps, image sets and manuscripts.
    pub legend: Option<String>,
    /// Width of the master image in pixels, when the service provides it.
    pub width: Option<u32>,
    /// Height of the master image in pixels, when the service provides it.
    pub height: Option<u32>,
}

impl Page {
    /// `true` if the page carries a printed number.
    pub fn is_numbered(&self) -> bool {
        self.pagination_type
            .as_deref()
            .map(|t| t != "N")
            .unwrap_or(false)
            && self.label.as_deref().map(|l| l != "NP").unwrap_or(false)
    }
}

/// Parses a `Pagination` answer.
pub fn parse_pagination(xml: &str) -> Result<Pagination> {
    let root = Element::parse(xml, "Pagination")?;
    if root.name != "livre" {
        return Err(Error::xml(
            "Pagination",
            format!("unexpected root <{}>", root.name),
        ));
    }
    let mut out = Pagination::default();
    if let Some(s) = root.child("structure") {
        out.first_displayed_page = s.child("firstDisplayedPage").and_then(|e| e.parse_text());
        out.has_toc = s
            .child_text("hasToc")
            .as_deref()
            .and_then(parse_bool)
            .unwrap_or(false);
        out.toc_location = s
            .child("TocLocation")
            .and_then(|e| e.parse_text::<u32>())
            .filter(|loc| *loc > 0);
        out.has_content = s
            .child_text("hasContent")
            .as_deref()
            .and_then(parse_bool)
            .unwrap_or(false);
        out.id_upn = s.child_text("idUPN");
        out.nb_vue_images = s.child("nbVueImages").and_then(|e| e.parse_text());
        out.nb_vue_audio = s.child("nbVueAudio").and_then(|e| e.parse_text());
    }
    if let Some(pages) = root.child("pages") {
        for (i, p) in pages.children("page").enumerate() {
            let order = p
                .child("ordre")
                .and_then(|e| e.parse_text())
                .unwrap_or(i as u32 + 1);
            out.pages.push(Page {
                order,
                label: p.child_text("numero"),
                pagination_type: p.child_text("pagination_type"),
                legend: p.child_text("legend"),
                width: p.child("image_width").and_then(|e| e.parse_text()),
                height: p.child("image_height").and_then(|e| e.parse_text()),
            });
        }
    }
    Ok(out)
}
