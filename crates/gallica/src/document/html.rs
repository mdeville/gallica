//! The HTML found inside the answers of some services.

use std::sync::LazyLock;

use regex::Regex;

pub(super) static TAG: LazyLock<Regex> = LazyLock::new(|| regex(r"<[^>]+>"));

pub(super) fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

/// Decodes the entities and trims the result. Non-breaking spaces become
/// plain ones.
pub(super) fn decode_html(s: &str) -> String {
    html_escape::decode_html_entities(s)
        .replace('\u{a0}', " ")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_entities() {
        assert_eq!(
            decode_html("PLAGE D&apos;&#201;TRETAT &amp; C&eacute;"),
            "PLAGE D'ÉTRETAT & Cé"
        );
    }
}
