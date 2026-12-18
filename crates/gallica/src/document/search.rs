//! `ContentSearch`: full text search inside one document.

use std::sync::LazyLock;

use regex::Regex;

use super::html::{TAG, decode_html, regex};
use crate::error::{Error, Result};
use crate::xml::Element;

/// Results of a full text search inside one document.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct ContentSearchResults {
    /// The query as echoed by the service.
    pub query: String,
    /// Number of matching pages (or words, when searching one page).
    pub count: u32,
    /// Matches.
    pub items: Vec<ContentMatch>,
}

/// A match of a full text search.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct ContentMatch {
    /// Page (view) number, parsed from `PAG_<n>`.
    pub page: Option<u32>,
    /// The page identifier as given (`PAG_173`).
    pub page_id: String,
    /// Plain text excerpt, with the highlighted words kept.
    pub excerpt: String,
    /// The highlighted words.
    pub highlights: Vec<String>,
    /// Width of the master image, when searching one page.
    pub page_width: Option<u32>,
    /// Height of the master image, when searching one page.
    pub page_height: Option<u32>,
    /// Word boxes on the master image, when searching one page.
    pub words: Vec<WordBox>,
}

/// The bounding box of an OCR word, in master image pixels.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct WordBox {
    /// ALTO string identifier.
    pub id: String,
    /// Left edge.
    pub x: u32,
    /// Top edge.
    pub y: u32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

static HIGHLIGHT: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"(?is)<span[^>]*class=['"]?highlight['"]?[^>]*>(.*?)</span>"#));

/// Parses a `ContentSearch` answer.
pub fn parse_content_search(xml: &str) -> Result<ContentSearchResults> {
    let root = Element::parse(xml, "ContentSearch")?;
    if root.name != "results" {
        return Err(Error::xml(
            "ContentSearch",
            format!("unexpected root <{}>", root.name),
        ));
    }
    let mut out = ContentSearchResults {
        query: root.child_text("query").unwrap_or_default(),
        count: root
            .attr("countResults")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        items: Vec::new(),
    };
    if let Some(items) = root.child("items") {
        for item in items.children("item") {
            let page_id = item.child_text("p_id").unwrap_or_default();
            let page = page_id.rsplit('_').next().and_then(|n| n.parse().ok());
            let (excerpt, highlights) = item
                .child("content")
                .map(excerpt_and_highlights)
                .unwrap_or_default();
            let mut words = Vec::new();
            if let Some(altoid) = item.child("altoid") {
                for w in altoid.children("altoidstring") {
                    let num = |n: &str| w.attr(n).and_then(|s| s.parse().ok());
                    if let (Some(x), Some(y), Some(width), Some(height)) =
                        (num("hpos"), num("vpos"), num("width"), num("height"))
                    {
                        words.push(WordBox {
                            id: w.text(),
                            x,
                            y,
                            width,
                            height,
                        });
                    }
                }
            }
            out.items.push(ContentMatch {
                page,
                page_id,
                excerpt,
                highlights,
                page_width: item.child("p_width").and_then(|e| e.parse_text()),
                page_height: item.child("p_height").and_then(|e| e.parse_text()),
                words,
            });
        }
    }
    Ok(out)
}

/// Turns a `<content>` element into plain text plus the highlighted words.
///
/// The documentation shows the highlight `<span>`s as XML children, but the
/// live service escapes the HTML (`&lt;span ...&gt;`) and double-escapes
/// entities (`&amp;#233;`), so the text is run through an HTML pass either way.
fn excerpt_and_highlights(content: &Element) -> (String, Vec<String>) {
    let mut html = String::new();
    serialize_html(content, &mut html);
    let highlights = HIGHLIGHT
        .captures_iter(&html)
        .map(|c| decode_html(&c[1]))
        .filter(|s| !s.is_empty())
        .collect();
    let text = decode_html(&TAG.replace_all(&html, ""));
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (text, highlights)
}

/// Re-serialises real child elements as HTML so both shapes look alike.
fn serialize_html(el: &Element, out: &mut String) {
    for node in &el.children {
        match node {
            crate::xml::Node::Text(t) => {
                if !out.is_empty()
                    && !out.ends_with(char::is_whitespace)
                    && !t.starts_with(char::is_whitespace)
                {
                    out.push(' ');
                }
                out.push_str(t);
            }
            crate::xml::Node::Element(e) => {
                out.push('<');
                out.push_str(&e.name);
                for (k, v) in &e.attrs {
                    out.push_str(&format!(" {k}='{v}'"));
                }
                out.push('>');
                serialize_html(e, out);
                out.push_str(&format!("</{}>", e.name));
            }
        }
    }
}
