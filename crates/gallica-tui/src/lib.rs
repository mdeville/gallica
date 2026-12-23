//! The `gallica` binary: headless commands (`info`, `plan`, `download`,
//! `search`, `search-text`, `library`), the
//! MCP server (`mcp`) and the terminal UI (`tui`).

// The translations of the messages of this crate, by their English text.
rust_i18n::i18n!("locales", fallback = "en");

pub mod cli;
pub mod headless;
pub mod library;
pub mod mcp;
pub mod tui;

use std::ffi::OsString;
use std::process::ExitCode;

use clap::Parser;
use gallica_core::log::{self, LogLayer};
use gallica_core::{LogBuffer, SearchRequest, TextSearchRequest};
use rust_i18n::t;

use cli::{Cli, Command};

/// Exit code when some items failed.
pub const EXIT_PARTIAL: u8 = 1;
/// Exit code for bad arguments or configuration.
pub const EXIT_USAGE: u8 = 2;
/// Exit code when Gallica refuses automated access.
pub const EXIT_BLOCKED: u8 = 3;

/// Prints an error the way clap does.
pub(crate) fn fail(message: &str) {
    eprintln!("{}", t!("error: %{message}", message = message));
}

/// `text` followed by blanks up to `width` columns of the terminal, where
/// a Chinese character takes two.
pub(crate) fn pad(text: &str, width: usize) -> String {
    let blanks = width.saturating_sub(unicode_width::UnicodeWidthStr::width(text));
    format!("{text}{}", " ".repeat(blanks))
}

/// Parses the arguments and runs.
pub fn main_with<I, T>(args: I) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() {
                ExitCode::from(EXIT_USAGE)
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            fail(&t!("cannot start the async runtime: %{error}", error = e));
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let headless = matches!(
        cli.command,
        Some(
            Command::Info { .. }
                | Command::Plan { .. }
                | Command::Download { .. }
                | Command::Search { .. }
                | Command::SearchText { .. }
                | Command::Library(_)
        )
    );
    let printer = headless::Printer::default();
    let buffer = LogBuffer::new();
    if headless {
        log::init(cli.verbosity(), vec![printer.layer().boxed()]);
    } else if matches!(cli.command, Some(Command::Mcp(_))) {
        // Standard output may carry the protocol.
        log::init(cli.verbosity(), vec![LogLayer::stderr().boxed()]);
    } else {
        let mut outputs = vec![buffer.layer().boxed()];
        let path = log::create_file("gallica").map(|(path, file)| {
            outputs.push(LogLayer::file(file).boxed());
            path
        });
        log::init(cli.verbosity(), outputs);
        if let Some(path) = path {
            tracing::debug!("log file: {}", path.display());
        }
    }
    let code = match cli.command.clone() {
        Some(Command::Info { target }) => {
            runtime.block_on(headless::run(&cli, &printer, headless::Mode::Info, &target))
        }
        Some(Command::Plan { target }) => {
            runtime.block_on(headless::run(&cli, &printer, headless::Mode::Plan, &target))
        }
        Some(Command::Download { target }) => runtime.block_on(headless::run(
            &cli,
            &printer,
            headless::Mode::Download,
            &target,
        )),
        Some(Command::Search {
            words,
            title,
            author,
            kind,
            cql,
            start,
            limit,
        }) => {
            let request = SearchRequest {
                text: words.join(" "),
                title: title.unwrap_or_default(),
                author: author.unwrap_or_default(),
                kind,
                years: cli.overrides.years,
                cql,
                start,
                limit,
            };
            runtime.block_on(headless::search(&cli, request))
        }
        Some(Command::SearchText {
            target,
            words,
            view,
        }) => {
            let request = TextSearchRequest {
                target,
                query: words.join(" "),
                view,
            };
            runtime.block_on(headless::search_text(&cli, request))
        }
        Some(Command::Library(args)) => runtime.block_on(library::run(&cli, &printer, &args)),
        Some(Command::Mcp(args)) => runtime.block_on(mcp::run(&cli, &args)),
        Some(Command::Tui { target }) => runtime.block_on(tui::run(&cli, buffer, target)),
        None => runtime.block_on(tui::run(&cli, buffer, None)),
    };
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    /// The messages of the commands and of the terminal UI are translated in
    /// every language.
    #[test]
    fn the_translations_are_complete() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let problems = gallica_core::lang::check_translations(dir, |code, text| {
            crate::_rust_i18n_try_translate(code, text).map(|t| t.into_owned())
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn pads_to_columns() {
        assert_eq!(crate::pad("Date", 6), "Date  ");
        assert_eq!(crate::pad("日期", 6), "日期  ");
        assert_eq!(crate::pad("Périodique", 4), "Périodique");
    }
}
