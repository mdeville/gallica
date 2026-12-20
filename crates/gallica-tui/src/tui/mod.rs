//! The terminal UI (ratatui).

pub mod input;
pub mod state;
pub mod ui;

use std::io::IsTerminal;
use std::time::{Duration, Instant};

use crossterm::event::{Event as TermEvent, EventStream, KeyEventKind};
use futures::StreamExt;
use gallica_core::engine::channel;
use gallica_core::{Action, App, Engine, LogBuffer, LogLevel, lang};
use rust_i18n::t;

use crate::EXIT_USAGE;
use crate::cli::{Cli, load_settings};
use state::UiState;

/// The least time between two draws. Events come faster than that when a
/// download resumes past thousands of finished items.
const FRAME: Duration = Duration::from_millis(33);

/// Events applied before looking at the keyboard again.
const EVENTS_AT_ONCE: usize = 1000;

/// Runs the terminal UI and returns the exit code.
pub async fn run(cli: &Cli, log: LogBuffer, target: Option<String>) -> u8 {
    if !std::io::stdout().is_terminal() {
        crate::fail(&t!(
            "the terminal UI needs a terminal; use `gallica download` for scripts"
        ));
        return EXIT_USAGE;
    }
    let (settings, saved) = match load_settings(cli) {
        Ok(both) => both,
        Err(e) => {
            crate::fail(&e.to_string());
            return EXIT_USAGE;
        }
    };
    let (tx, mut rx) = channel();
    let mut engine = match Engine::new(&settings, tx, tokio::runtime::Handle::current()) {
        Ok(e) => e.with_config_path(cli.config.clone()),
        Err(e) => {
            crate::fail(&e.to_string());
            return EXIT_USAGE;
        }
    };
    let mut app = App::with_saved(settings, saved);
    let mut ui = UiState {
        log_buffer: log,
        ..Default::default()
    };
    if let Some(t) = target {
        for cmd in app.update(Action::SetInput(t)) {
            engine.execute(cmd);
        }
        for cmd in app.update(Action::Resolve) {
            engine.execute(cmd);
        }
    } else {
        ui.edit = Some(state::Edit::new(state::Field::Target, String::new()));
    }

    let mut terminal = ratatui::init();
    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let mut changed = true;
    let mut next_draw = Instant::now();
    let result: std::io::Result<()> = loop {
        if changed && Instant::now() >= next_draw {
            ui.refresh_log();
            if let Err(e) = terminal.draw(|frame| ui::draw(frame, &mut ui, &app.state)) {
                break Err(e);
            }
            changed = false;
            next_draw = Instant::now() + FRAME;
        }
        tokio::select! {
            _ = tokio::time::sleep_until(next_draw.into()), if changed => continue,
            ev = events.next() => match ev {
                Some(Ok(TermEvent::Key(key))) if key.kind == KeyEventKind::Press => {
                    for action in input::handle_key(key, &mut ui, &app.state) {
                        let language = matches!(action, Action::SetLanguage(_));
                        for cmd in app.update(action) {
                            engine.execute(cmd);
                        }
                        if language {
                            let chosen = lang::apply(app.state.settings.language.as_deref());
                            app.log(
                                LogLevel::Info,
                                t!("Language: %{name}", name = chosen.name),
                            );
                        }
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => break Err(e),
                None => break Ok(()),
            },
            ev = rx.recv() => match ev {
                Some(event) => {
                    let mut next = Some(event);
                    for _ in 0..EVENTS_AT_ONCE {
                        let Some(event) = next else { break };
                        for cmd in app.apply(event) {
                            engine.execute(cmd);
                        }
                        next = rx.try_recv().ok();
                    }
                }
                None => break Ok(()),
            },
            _ = tick.tick() => {}
        }
        changed = true;
        if app.state.quit {
            break Ok(());
        }
    };
    ratatui::restore();
    engine.finish_saves().await;
    match result {
        Ok(()) => 0,
        Err(e) => {
            crate::fail(&t!("terminal: %{error}", error = e));
            EXIT_USAGE
        }
    }
}
