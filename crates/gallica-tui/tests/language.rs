//! The terminal UI in other languages. The language is one setting for the
//! whole process, so this file holds a single test: it shares its process
//! with no other.

use gallica_core::{AppState, lang};
use gallica_tui::tui::state::UiState;
use gallica_tui::tui::ui;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn screen(ui_state: &mut UiState, app: &AppState) -> String {
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| ui::draw(frame, ui_state, app))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..24 {
        for x in 0..80 {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    text
}

#[test]
fn draws_in_every_language() {
    let app = AppState::default();
    let mut ui_state = UiState::default();

    assert_eq!(lang::current(), lang::ENGLISH);
    let english = screen(&mut ui_state, &app);
    assert!(english.contains(" Settings "), "{english}");

    lang::apply(Some("fr"));
    assert_eq!(lang::current().code, "fr");
    let french = screen(&mut ui_state, &app);
    println!("{french}");
    for text in [" Cible ", " Réglages ", " Journal ", "Années", "requis"] {
        assert!(french.contains(text), "{text} is not in:\n{french}");
    }
    assert!(!french.contains("Settings"), "{french}");

    // The help and the search window, and every language: nothing panics on
    // wider characters or longer labels, and each one says something else.
    ui_state.show_help = true;
    let mut seen = vec![screen(&mut ui_state, &app)];
    ui_state.show_help = false;
    ui_state.search.open = true;
    for language in lang::LANGUAGES {
        lang::set(language);
        let drawn = screen(&mut ui_state, &app);
        // Shown by `cargo test -- --nocapture`, to look at a language.
        println!("{}\n{drawn}", language.code);
        assert!(!seen.contains(&drawn), "{} repeats another", language.code);
        seen.push(drawn);
    }
    lang::set(lang::find("zh-CN").unwrap());
    let chinese = screen(&mut ui_state, &app);
    assert!(
        chinese.contains('搜') || chinese.contains('检'),
        "{chinese}"
    );
}
