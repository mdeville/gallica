//! `Toc`: the table of contents of a document.

use std::sync::LazyLock;

use regex::Regex;

use super::html::{TAG, decode_html, regex};
use crate::xml::Element;

/// Format of a table of contents answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TocFormat {
    /// Legacy HTML with `allerA(...)` links.
    Html,
    /// TEI XML (`tdmNum`).
    Tei,
}

/// A table of contents.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Toc {
    /// Which format the service returned.
    pub format: TocFormat,
    /// The raw body.
    pub raw: String,
    /// Best effort list of entries.
    pub entries: Vec<TocEntry>,
}

/// One entry of a table of contents.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct TocEntry {
    /// Entry text.
    pub text: String,
    /// Printed page label as shown in the table.
    pub page_label: Option<String>,
    /// View number to use in `f<N>` qualifiers.
    pub view: Option<u32>,
}

/// A link to a view in an HTML table of contents.
static TOC_LINK: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"(?s)allerA\('[^']*',\s*'(\d+)'\)"[^>]*>(.*?)</a>"#));
static DIV: LazyLock<Regex> = LazyLock::new(|| regex(r"(?s)<div[^>]*>(.*?)</div>"));
/// The view number in a TEI image reference.
static TEI_VIEW: LazyLock<Regex> = LazyLock::new(|| regex(r"/(\d+)\.\w+\)?$"));

/// Parses a `Toc` answer in either of its formats.
pub fn parse_toc(raw: String) -> Toc {
    let head: String = raw
        .trim_start()
        .chars()
        .take(512)
        .collect::<String>()
        .to_ascii_lowercase();
    let is_html =
        head.starts_with("<!doctype html") || head.starts_with("<html") || head.contains("<html");
    if is_html {
        let entries = parse_toc_html(&raw);
        Toc {
            format: TocFormat::Html,
            raw,
            entries,
        }
    } else {
        let entries = parse_toc_tei(&raw);
        Toc {
            format: TocFormat::Tei,
            raw,
            entries,
        }
    }
}

fn parse_toc_html(html: &str) -> Vec<TocEntry> {
    // <div ...> ENTRY TEXT <a href="javascript:allerA('0083037', '140')">108</a>. = <a ...>111</a> </div>
    let mut entries = Vec::new();
    for d in DIV.captures_iter(html) {
        let inner = &d[1];
        let mut text_end = inner.len();
        let mut links = Vec::new();
        for l in TOC_LINK.captures_iter(inner) {
            let whole = l.get(0).unwrap();
            // The entry text is what precedes the first link (minus the "<a href=" prefix).
            if links.is_empty() {
                text_end = inner[..whole.start()].rfind("<a").unwrap_or(whole.start());
            }
            links.push((l[1].parse::<u32>().ok(), decode_html(&l[2])));
        }
        if links.is_empty() {
            continue;
        }
        let text = decode_html(&TAG.replace_all(&inner[..text_end], " "));
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        for (view, label) in links {
            entries.push(TocEntry {
                text: text.clone(),
                page_label: Some(label).filter(|l| !l.is_empty()),
                view,
            });
        }
    }
    entries
}

fn parse_toc_tei(xml: &str) -> Vec<TocEntry> {
    let Ok(root) = Element::parse(xml, "Toc") else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for row in root.find_all("row") {
        let segs = row.find_all("seg");
        let xrefs = row.find_all("xref");
        if segs.is_empty() && xrefs.is_empty() {
            continue;
        }
        let text = segs
            .iter()
            .map(|s| s.text())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let xref = xrefs.first();
        let view = xref
            .and_then(|x| x.attr("from"))
            .and_then(|from| TEI_VIEW.captures(from.trim_end_matches(')')))
            .and_then(|c| c[1].parse().ok());
        if text.is_empty() && view.is_none() {
            continue;
        }
        entries.push(TocEntry {
            text,
            page_label: xref.map(|x| x.text()).filter(|t| !t.is_empty()),
            view,
        });
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toc_html_entries() {
        let html = r#"<html><body>
        <div class="Texte" style="font-size: 80%"> ABBEVILLE. Naud&eacute; y meurt, <a href="javascript:allerA('0083037', '140')">108</a>. = <a href="javascript:allerA('0083037', '143')">111</a>. </div>
        <div class="Titre2">No links</div></body></html>"#;
        let toc = parse_toc(html.to_string());
        assert_eq!(toc.format, TocFormat::Html);
        assert_eq!(toc.entries.len(), 2);
        assert_eq!(toc.entries[0].text, "ABBEVILLE. Naudé y meurt,");
        assert_eq!(toc.entries[0].view, Some(140));
        assert_eq!(toc.entries[0].page_label.as_deref(), Some("108"));
        assert_eq!(toc.entries[1].view, Some(143));
    }

    #[test]
    fn toc_tei_entries() {
        let xml = r#"<TEI.2><text id="tdm.9754046"><body><div0 type="TdM"><head>TABLE</head><div1><table>
          <row><cell/><cell>Pages</cell></row>
          <row><cell><seg n="int.000001">AVANT-PROPOS</seg></cell>
               <cell><xref n="lie.000001" type="image" from="FOREIGN(9754046/000011.jp2)">V</xref></cell></row>
        </table></div1></div0></body></text></TEI.2>"#;
        let toc = parse_toc(xml.to_string());
        assert_eq!(toc.format, TocFormat::Tei);
        assert_eq!(toc.entries.len(), 1);
        assert_eq!(toc.entries[0].text, "AVANT-PROPOS");
        assert_eq!(toc.entries[0].view, Some(11));
        assert_eq!(toc.entries[0].page_label.as_deref(), Some("V"));
    }
}
