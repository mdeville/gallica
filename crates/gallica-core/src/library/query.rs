//! From what the user types to a full-text query.
//!
//! The index folds case and accents. What it does not know is French: elided
//! words, plurals and ligatures are handled here, on the words asked, so
//! that the index does not depend on it.

use rust_i18n::t;

/// The words that lose their vowel before an apostrophe.
const ELIDED: [&str; 14] = [
    "l", "d", "j", "m", "n", "s", "t", "c", "qu", "lorsqu", "puisqu", "jusqu", "quoiqu", "quelqu",
];

/// Text without blanks around it nor repeated ones inside.
pub(super) fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Views written as `3`, `3-5` or `1,3-5`.
pub fn parse_views(s: &str) -> Result<Vec<u32>, String> {
    /// More than any document has.
    const MAX: u32 = 100_000;
    let wrong = || t!("expected views such as 3, 3-5 or 1,3-5").into_owned();
    let number = |s: &str| {
        let n = s.trim().parse::<u32>().map_err(|_| wrong())?;
        (1..=MAX).contains(&n).then_some(n).ok_or_else(wrong)
    };
    let mut views = vec![];
    for part in s.split(',') {
        match part.split_once('-') {
            Some((from, to)) => {
                let (from, to) = (number(from)?, number(to)?);
                if from > to {
                    return Err(wrong());
                }
                views.extend(from..=to);
            }
            None => views.push(number(part)?),
        }
    }
    views.sort_unstable();
    views.dedup();
    Ok(views)
}

/// The FTS5 expression for what the user typed, or `None` without any word.
pub(super) fn match_expression(input: &str) -> Option<String> {
    let mut terms = vec![];
    // Every other part is between quotes. A quote left open runs to the end.
    for (i, part) in input.split(['"', '«', '»', '“', '”']).enumerate() {
        if i % 2 == 1 {
            terms.extend(phrase(&tokens(part)));
        } else {
            terms.extend(part.split_whitespace().filter_map(word));
        }
    }
    (!terms.is_empty()).then(|| terms.join(" AND "))
}

/// One word typed outside quotes.
fn word(word: &str) -> Option<String> {
    let mut word = word;
    if let Some((before, after)) = word.split_once(['\'', '’'])
        && ELIDED.contains(&before.to_lowercase().as_str())
        && !tokens(after).is_empty()
    {
        word = after;
    }
    let tokens = tokens(word);
    match tokens.as_slice() {
        [one] if word.ends_with('*') => Some(format!("\"{one}\"*")),
        [one] => {
            let forms: Vec<String> = forms(one).iter().map(|f| format!("\"{f}\"")).collect();
            Some(format!("({})", forms.join(" OR ")))
        }
        several => phrase(several),
    }
}

/// Words that follow each other.
fn phrase(tokens: &[String]) -> Option<String> {
    (!tokens.is_empty()).then(|| format!("\"{}\"", tokens.join(" ")))
}

/// The words of a text, cut where the index cuts them. Only letters and
/// digits remain: nothing the user types can be read as query syntax.
fn tokens(text: &str) -> Vec<String> {
    let accent = |c: char| ('\u{300}'..='\u{36f}').contains(&c);
    text.split(|c: char| !c.is_alphanumeric() && !accent(c))
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .map(str::to_lowercase)
        .collect()
}

/// A word with its singular or plural, and with its ligatures written both
/// ways.
fn forms(word: &str) -> Vec<String> {
    let mut forms = vec![word.to_string()];
    if word.chars().count() > 3 && word.chars().all(char::is_alphabetic) {
        if let Some(stem) = word.strip_suffix("aux") {
            forms.push(format!("{stem}al"));
        }
        if let Some(stem) = word.strip_suffix(['s', 'x']) {
            forms.push(stem.to_string());
        } else {
            forms.push(format!("{word}s"));
            if word.ends_with("au") || word.ends_with("eu") {
                forms.push(format!("{word}x"));
            }
            if let Some(stem) = word.strip_suffix("al") {
                forms.push(format!("{stem}aux"));
            }
        }
    }
    for (one, two) in [("œ", "oe"), ("æ", "ae")] {
        let other: Vec<String> = forms
            .iter()
            .filter_map(|f| {
                if f.contains(one) {
                    Some(f.replace(one, two))
                } else {
                    f.contains(two).then(|| f.replace(two, one))
                }
            })
            .collect();
        forms.extend(other);
    }
    forms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views() {
        assert_eq!(parse_views("3").unwrap(), [3]);
        assert_eq!(parse_views("7, 1,3-5,4").unwrap(), [1, 3, 4, 5, 7]);
        for wrong in ["", "0", "5-3", "a", "1-", "-1", "1-4000000000"] {
            assert!(parse_views(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn expressions() {
        let expression = |s| match_expression(s).unwrap();
        assert_eq!(expression("roi"), r#"("roi")"#);
        assert_eq!(expression("l’Enfant"), r#"("enfant" OR "enfants")"#);
        assert_eq!(
            expression("chevaux"),
            r#"("chevaux" OR "cheval" OR "chevau")"#
        );
        assert_eq!(expression("aujourd'hui"), r#""aujourd hui""#);
        assert_eq!(
            expression("cœur"),
            r#"("cœur" OR "cœurs" OR "coeur" OR "coeurs")"#
        );
        assert_eq!(
            expression(r#"roi "Moyen Âge" chev*"#),
            r#"("roi") AND "moyen âge" AND "chev"*"#
        );
        assert_eq!(match_expression("  \" - * "), None);
        // Query syntax is only words.
        assert_eq!(expression("NOT (a)"), r#"("not") AND ("a")"#);
    }
}
