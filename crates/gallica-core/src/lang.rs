//! The language of the messages.
//!
//! Messages are written in English in the code, inside `t!`, and the files
//! of `locales/` in each crate give them in the other languages, by their
//! English text. A message without translation shows in English. The
//! language is one setting for the whole process.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// A language the applications speak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Language {
    /// Its code, as in the settings and the names of the files of `locales/`.
    pub code: &'static str,
    /// Its name, in itself.
    pub name: &'static str,
}

/// English, the language of the code.
pub const ENGLISH: Language = Language {
    code: "en",
    name: "English",
};

/// The languages, by number of speakers among those the two interfaces can
/// draw: the GUI does not lay out text from right to left, which leaves
/// Arabic and Urdu out.
pub const LANGUAGES: [Language; 9] = [
    ENGLISH,
    Language {
        code: "zh-CN",
        name: "简体中文",
    },
    Language {
        code: "hi",
        name: "हिन्दी",
    },
    Language {
        code: "es",
        name: "Español",
    },
    Language {
        code: "fr",
        name: "Français",
    },
    Language {
        code: "pt",
        name: "Português",
    },
    Language {
        code: "ru",
        name: "Русский",
    },
    Language {
        code: "id",
        name: "Bahasa Indonesia",
    },
    Language {
        code: "de",
        name: "Deutsch",
    },
];

impl Language {
    /// A character of its script, when the GUI needs a font of the system
    /// to draw it: the ones it carries have Latin, Greek and Cyrillic only.
    pub fn sample(&self) -> Option<char> {
        match self.code {
            "zh-CN" => Some('中'),
            "hi" => Some('ह'),
            _ => None,
        }
    }
}

/// The language of a tag as users and systems write them: `fr`, `fr-CA`,
/// `fr_FR.UTF-8`, `zh-Hans-CN`. The region is ignored.
pub fn find(tag: &str) -> Option<Language> {
    let tag = tag.trim();
    let primary = tag
        .split(['-', '_', '.', '@'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    LANGUAGES.into_iter().find(|language| {
        language.code.eq_ignore_ascii_case(tag)
            || language.code.split('-').next() == Some(primary.as_str())
    })
}

/// The language of the system, English when it is not one of ours.
pub fn system() -> Language {
    sys_locale::get_locales()
        .find_map(|tag| find(&tag))
        .unwrap_or(ENGLISH)
}

/// The language for a setting: the one it names, else the one of the system.
pub fn choose(setting: Option<&str>) -> Language {
    setting.and_then(find).unwrap_or_else(system)
}

/// Makes `language` the one of every message from now on.
pub fn set(language: Language) {
    rust_i18n::set_locale(language.code);
}

/// Applies a setting, see [`choose`], and returns the language chosen.
pub fn apply(setting: Option<&str>) -> Language {
    let language = choose(setting);
    set(language);
    language
}

/// The language of the messages now.
pub fn current() -> Language {
    find(&rust_i18n::locale()).unwrap_or(ENGLISH)
}

/// Checks the translations of a crate, for its tests: every message of
/// `src/` must be in each file of `locales/` with the same `%{variables}`,
/// and the files must hold nothing else. `translate` gives the translation
/// the crate was built with, for a language code and a message. Returns what
/// is wrong.
#[doc(hidden)]
pub fn check_translations(
    manifest_dir: &Path,
    translate: impl Fn(&str, &str) -> Option<String>,
) -> Vec<String> {
    let mut problems = vec![];
    let mut messages = BTreeSet::new();
    let mut sources = vec![manifest_dir.join("src")];
    while let Some(dir) = sources.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                messages.extend(messages_of(&std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    for language in LANGUAGES.into_iter().filter(|l| *l != ENGLISH) {
        let code = language.code;
        let path = manifest_dir.join(format!("locales/{code}.yml"));
        let file = match std::fs::read_to_string(&path) {
            Ok(text) => entries_of(&text),
            Err(e) => {
                problems.push(format!("{}: {e}", path.display()));
                continue;
            }
        };
        let file = match file {
            Ok(file) => file,
            Err(line) => {
                problems.push(format!(
                    "{code}: not `\"message\": \"translation\"`: {line}"
                ));
                continue;
            }
        };
        for message in &messages {
            match translate(code, message) {
                None => problems.push(format!("{code}: no translation of {message:?}")),
                Some(translation) if variables(&translation) != variables(message) => {
                    problems.push(format!("{code}: other variables in {translation:?}"));
                }
                Some(translation) if translation.trim().is_empty() => {
                    problems.push(format!("{code}: empty translation of {message:?}"));
                }
                Some(_) => {}
            }
        }
        for message in file.keys().filter(|m| !messages.contains(*m)) {
            problems.push(format!("{code}: no longer in the code: {message:?}"));
        }
    }
    problems
}

/// The messages of a source file: the string that opens each `t!(`.
fn messages_of(source: &str) -> Vec<String> {
    let mut found = vec![];
    let mut rest = source;
    // Not written whole, or this line would read as a message.
    let call = concat!("t", "!(");
    while let Some(at) = rest.find(call) {
        let before = rest[..at].chars().next_back();
        rest = &rest[at + 3..];
        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let Some(literal) = rest.trim_start().strip_prefix('"') else {
            continue;
        };
        let mut message = String::new();
        let mut chars = literal.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => match chars.next() {
                    Some('n') => message.push('\n'),
                    Some('\n') => {
                        // A line continuation: the blanks that follow go.
                        let tail = chars.as_str().trim_start();
                        chars = tail.chars();
                    }
                    Some(other) => message.push(other),
                    None => break,
                },
                c => message.push(c),
            }
        }
        found.push(message);
    }
    found
}

/// The lines of a file of `locales/`, each `"message": "translation"`.
fn entries_of(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut entries = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("_version") {
            continue;
        }
        let entry: BTreeMap<String, String> =
            serde_json::from_str(&format!("{{{line}}}")).map_err(|_| line.to_string())?;
        entries.extend(entry);
    }
    Ok(entries)
}

/// The `%{variables}` of a message.
fn variables(message: &str) -> BTreeSet<&str> {
    message
        .split("%{")
        .skip(1)
        .filter_map(|part| part.split('}').next())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_language() {
        assert_eq!(find("fr").unwrap().code, "fr");
        assert_eq!(find("fr_FR.UTF-8").unwrap().code, "fr");
        assert_eq!(find("FR-ca").unwrap().code, "fr");
        assert_eq!(find("pt-BR").unwrap().code, "pt");
        assert_eq!(find("zh-Hans-CN").unwrap().code, "zh-CN");
        assert_eq!(find("zh").unwrap().code, "zh-CN");
        assert_eq!(find("en_IE.UTF-8"), Some(ENGLISH));
        assert_eq!(find("tlh"), None);
        assert_eq!(find(""), None);
        assert_eq!(choose(Some("de")).code, "de");
        assert_eq!(find("hi_IN").unwrap().code, "hi");
        assert!(find("zh-CN").unwrap().sample().is_some());
        assert_eq!(ENGLISH.sample(), None);
    }

    #[test]
    fn reads_the_messages_of_a_source() {
        // `T!` for the macro, so that these are not messages of the crate.
        let source = r#"
            log(T!("Paused"));
            let a = T!(
                "Plan: %{items} items",
                items = 3
            );
            let b = T!("one \"two\"\nthree \
                        four");
            let not = format!("x"); let also_not = print!("y");
        "#
        .replace("T!", "t!");
        assert_eq!(
            messages_of(&source),
            ["Paused", "Plan: %{items} items", "one \"two\"\nthree four"]
        );
        assert_eq!(variables("%{a} of %{b}"), BTreeSet::from(["a", "b"]));
    }

    /// The messages of the core are translated in every language.
    #[test]
    fn the_translations_are_complete() {
        let problems = check_translations(Path::new(env!("CARGO_MANIFEST_DIR")), |code, text| {
            crate::_rust_i18n_try_translate(code, text).map(|t| t.into_owned())
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// A language is asked for by message, so that this test changes nothing
    /// for the others.
    #[test]
    fn translates() {
        use rust_i18n::t;
        assert_eq!(t!("Paused", locale = "fr"), "En pause");
        assert_eq!(
            t!("Search: %{count} results", locale = "fr", count = 3),
            "Recherche : 3 résultats"
        );
        assert_eq!(t!("Paused"), "Paused");
        assert_eq!(t!("Paused", locale = "tlh"), "Paused");
    }
}
