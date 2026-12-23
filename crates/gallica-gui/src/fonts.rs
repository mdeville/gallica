//! Fonts of the system for the languages egui's own fonts cannot write.
//!
//! egui carries Latin, Greek and Cyrillic. Chinese and Hindi are drawn with
//! a font found on the machine, added after egui's as a fallback.

use std::collections::BTreeSet;
use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};
use gallica_core::Language;
use rust_i18n::t;

/// Families that write Chinese, the common ones of each system first.
const CHINESE: &[&str] = &[
    "Noto Sans CJK SC",
    "Noto Sans SC",
    "Source Han Sans SC",
    "Source Han Sans CN",
    "Microsoft YaHei",
    "PingFang SC",
    "Hiragino Sans GB",
    "WenQuanYi Micro Hei",
    "WenQuanYi Zen Hei",
    "Droid Sans Fallback",
    "SimHei",
    "SimSun",
    "Heiti SC",
    "STHeiti",
    "Noto Serif CJK SC",
    "AR PL UMing CN",
    "Noto Sans CJK TC",
    "Noto Sans CJK JP",
    "Noto Sans CJK KR",
];

/// Families that write Hindi.
const DEVANAGARI: &[&str] = &[
    "Noto Sans Devanagari",
    "Nirmala UI",
    "Mangal",
    "Kohinoor Devanagari",
    "Devanagari Sangam MN",
    "Lohit Devanagari",
    "Noto Serif Devanagari",
    "Samyak Devanagari",
    "Gargi",
    "FreeSans",
    "Arial Unicode MS",
];

/// The fonts taken from the system so far.
#[derive(Default)]
pub struct Fonts {
    /// The fonts of the system, listed at the first need.
    system: Option<fontdb::Database>,
    /// The languages whose font is loaded.
    loaded: BTreeSet<&'static str>,
    /// What egui draws with: its own fonts, then the ones added.
    definitions: FontDefinitions,
}

impl std::fmt::Debug for Fonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fonts")
            .field("loaded", &self.loaded)
            .finish_non_exhaustive()
    }
}

impl Fonts {
    /// Writes with the font of the application, and where it lacks a letter
    /// or a symbol with those of egui.
    pub fn install(&mut self, ctx: &egui::Context) {
        let font = FontData::from_static(include_bytes!("../assets/SourceSans3-Regular.ttf"));
        self.definitions
            .font_data
            .insert("Source Sans 3".into(), Arc::new(font));
        self.definitions
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "Source Sans 3".into());
        ctx.set_fonts(self.definitions.clone());
    }

    /// Whether `language` can be written: it needs no font, or its font is
    /// loaded.
    pub fn has(&self, language: Language) -> bool {
        language.sample().is_none() || self.loaded.contains(language.code)
    }

    /// Finds on the system a font for `language`, if it needs one, and gives
    /// it to egui. The error is a message for the user.
    pub fn load(&mut self, ctx: &egui::Context, language: Language) -> Result<(), String> {
        if self.has(language) {
            return Ok(());
        }
        let families = match language.code {
            "zh-CN" => CHINESE,
            "hi" => DEVANAGARI,
            _ => return Ok(()),
        };
        let system = self.system.get_or_insert_with(|| {
            let mut system = fontdb::Database::new();
            system.load_system_fonts();
            system
        });
        let Some((name, font)) = find(system, families) else {
            return Err(t!(
                "No font for %{language} was found on this system: its texts may show as squares. One of these would do: %{fonts}",
                language = language.name,
                fonts = families[..3].join(", ")
            )
            .into_owned());
        };
        tracing::debug!("font for {}: {name}", language.code);
        self.definitions
            .font_data
            .insert(name.clone(), Arc::new(font));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            self.definitions
                .families
                .entry(family)
                .or_default()
                .push(name.clone());
        }
        ctx.set_fonts(self.definitions.clone());
        self.loaded.insert(language.code);
        Ok(())
    }
}

/// The first family of `families` the system has, in its regular face.
fn find(system: &fontdb::Database, families: &[&str]) -> Option<(String, FontData)> {
    families.iter().find_map(|family| {
        let face = system.query(&fontdb::Query {
            families: &[fontdb::Family::Name(family)],
            ..fontdb::Query::default()
        })?;
        // A family that is absent can be answered with another one.
        let named = system
            .face(face)?
            .families
            .iter()
            .any(|(name, _)| name == family);
        if !named {
            return None;
        }
        let font = system.with_face_data(face, |data, index| {
            let mut font = FontData::from_owned(data.to_vec());
            font.index = index;
            font
        })?;
        Some((family.to_string(), font))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_some_languages_need_a_font() {
        let fonts = Fonts::default();
        assert!(fonts.has(gallica_core::lang::ENGLISH));
        assert!(fonts.has(gallica_core::lang::find("ru").unwrap()));
        assert!(!fonts.has(gallica_core::lang::find("zh-CN").unwrap()));
        assert!(!fonts.has(gallica_core::lang::find("hi").unwrap()));
    }

    #[test]
    fn an_absent_family_is_not_found() {
        assert!(find(&fontdb::Database::new(), CHINESE).is_none());
    }

    /// The messages of the GUI are translated in every language.
    #[test]
    fn the_translations_are_complete() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let problems = gallica_core::lang::check_translations(dir, |code, text| {
            crate::_rust_i18n_try_translate(code, text).map(|t| t.into_owned())
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }
}
