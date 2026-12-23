//! Command line definition.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use gallica_core::search::DEFAULT_LIMIT;
use gallica_core::{DocumentKind, Settings, VariantSpec, Verbosity, format, lang};
use rust_i18n::t;

use crate::library::LibraryArgs;

/// Bulk downloader for Gallica, the digital library of the BnF.
#[derive(Debug, Parser)]
#[command(name = "gallica", version, about, long_about = None)]
pub struct Cli {
    /// Settings file (default: the platform configuration directory).
    #[arg(long, global = true, value_name = "FILE")]
    pub config: Option<PathBuf>,

    /// More diagnostics (-v: info, and debug from gallica; -vv: as --debug).
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,

    /// Every diagnostic, dependencies included. The terminal UI also writes
    /// its log to gallica.log in the platform state directory.
    #[arg(long, global = true)]
    pub debug: bool,

    #[command(flatten)]
    pub overrides: Overrides,

    #[command(subcommand)]
    pub command: Option<Command>,
}

impl Cli {
    /// How much to log.
    pub fn verbosity(&self) -> Verbosity {
        match (self.debug, self.verbose) {
            (true, _) | (_, 2..) => Verbosity::Debug,
            (false, 1) => Verbosity::Verbose,
            (false, 0) => Verbosity::Normal,
        }
    }
}

/// Settings that can be overridden for one invocation.
#[derive(Debug, Clone, Default, Args)]
pub struct Overrides {
    /// Contact address sent to Gallica in the User-Agent.
    #[arg(long, global = true, value_name = "EMAIL")]
    pub contact: Option<String>,

    /// Output directory.
    #[arg(long, short = 'o', global = true, value_name = "DIR")]
    pub out: Option<PathBuf>,

    /// Image variant: highres, medres, lowres, thumbnail, width:<px> or full.
    #[arg(long, global = true, value_name = "VARIANT")]
    pub variant: Option<VariantSpec>,

    /// Year range for a periodical, e.g. 1921-1925 or 1921. With `search`,
    /// the years of publication.
    #[arg(long, global = true, value_name = "FROM-TO", value_parser = parse_years)]
    pub years: Option<(u16, u16)>,

    /// Keep only the first N issues (test runs).
    #[arg(long, global = true, value_name = "N")]
    pub max_issues: Option<usize>,

    /// Overwrite existing files.
    #[arg(long, global = true)]
    pub overwrite: bool,

    /// Also save the plain text of each issue (6 per minute quota).
    #[arg(long, global = true)]
    pub save_text: bool,

    /// Language of the messages: en, zh-CN, hi, es, fr, pt, ru, id or de. The
    /// one of the system by default.
    #[arg(long, global = true, value_name = "CODE", value_parser = parse_language)]
    pub lang: Option<String>,

    /// Do not ask for confirmation (needed for the `full` variant).
    #[arg(long, short = 'y', global = true)]
    pub yes: bool,

    /// Gallica base URL (tests and mirrors).
    #[arg(long, global = true, hide = true, value_name = "URL")]
    pub base_url: Option<String>,

    /// Minimum delay between requests in milliseconds.
    #[arg(long, global = true, hide = true, value_name = "MS")]
    pub min_interval_ms: Option<u64>,

    /// Disable the BnF quotas (tests only).
    #[arg(long, global = true, hide = true)]
    pub no_quotas: bool,
}

impl Overrides {
    /// Applies the overrides to loaded settings.
    pub fn apply(&self, settings: &mut Settings) {
        if let Some(c) = &self.contact {
            settings.contact = Some(c.clone());
        }
        if let Some(o) = &self.out {
            settings.output_dir = o.clone();
        }
        if let Some(v) = self.variant {
            settings.variant = v;
        }
        if let Some(y) = self.years {
            settings.years = Some(y);
        }
        if let Some(m) = self.max_issues {
            settings.max_issues = Some(m);
        }
        if self.overwrite {
            settings.overwrite = true;
        }
        if self.save_text {
            settings.save_text = true;
        }
        if let Some(code) = &self.lang {
            settings.language = Some(code.clone());
        }
        if let Some(u) = &self.base_url {
            settings.base_url = Some(u.clone());
        }
        if let Some(ms) = self.min_interval_ms {
            settings.min_request_interval_ms = Some(ms);
        }
        if self.no_quotas {
            settings.quotas = Some(gallica_core::gallica::Quotas::unlimited());
        }
    }
}

/// Subcommands.
#[derive(Debug, Clone, Subcommand)]
pub enum Command {
    /// Resolve a URL or ARK and print what it is.
    Info {
        /// Gallica URL or ARK.
        target: String,
    },
    /// Print what a download would fetch and what it would cost.
    Plan {
        /// Gallica URL or ARK.
        target: String,
    },
    /// Download the target.
    Download {
        /// Gallica URL or ARK.
        target: String,
    },
    /// Search the catalogue of Gallica and list the results with their ARKs.
    /// The criteria given must all hold; --years is one of them.
    Search {
        /// Words to find anywhere: in the record or in the text.
        words: Vec<String>,

        /// Words of the title.
        #[arg(long, value_name = "WORDS")]
        title: Option<String>,

        /// Words of the name of an author.
        #[arg(long, value_name = "WORDS")]
        author: Option<String>,

        /// Kind of document: book, periodical, manuscript, image, map, score,
        /// sound, object or video.
        #[arg(long, value_name = "KIND")]
        kind: Option<DocumentKind>,

        /// A CQL query sent as it is, instead of the criteria.
        #[arg(long, value_name = "QUERY", conflicts_with_all = ["words", "title", "author", "kind"])]
        cql: Option<String>,

        /// Position of the first result.
        #[arg(long, value_name = "N", default_value_t = 1)]
        start: u32,

        /// Number of results, 50 at most.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_LIMIT)]
        limit: u32,
    },
    /// Search the text of one document and list the pages that match.
    SearchText {
        /// Gallica URL or ARK of a document: a book, or one issue.
        target: String,

        /// The words to find.
        #[arg(required = true)]
        words: Vec<String>,

        /// List where the words are on the image of this view instead.
        #[arg(long, value_name = "N")]
        view: Option<u32>,
    },
    /// Work on what was downloaded, in the output directory: list it, search
    /// it, annotate it. Never contacts Gallica.
    Library(LibraryArgs),
    /// Open the terminal UI.
    Tui {
        /// Gallica URL or ARK to start with.
        target: Option<String>,
    },
    /// Serve the Model Context Protocol for AI assistants: on standard input
    /// and output, or over HTTP with --listen. The other options are the
    /// defaults of its tools.
    Mcp(McpArgs),
}

/// How the MCP server is reached.
#[derive(Debug, Clone, Default, Args)]
pub struct McpArgs {
    /// Serve over HTTP on this address, at /mcp, instead of standard input
    /// and output, e.g. 127.0.0.1:8080. Clients must send the bearer token
    /// of GALLICA_MCP_TOKEN or --token-file; without either, the server is
    /// open to whoever reaches it. The traffic is not encrypted: put a TLS
    /// reverse proxy in front for anything but the local machine.
    #[arg(long, value_name = "ADDR")]
    pub listen: Option<std::net::SocketAddr>,

    /// File holding the bearer token, instead of GALLICA_MCP_TOKEN.
    #[arg(long, value_name = "FILE", requires = "listen")]
    pub token_file: Option<PathBuf>,

    /// Host name clients reach the HTTP server under, e.g. the one of the
    /// reverse proxy. May be repeated. Only local names are accepted
    /// otherwise.
    #[arg(long, value_name = "HOST", requires = "listen")]
    pub allowed_host: Vec<String>,
}

fn parse_years(s: &str) -> Result<(u16, u16), String> {
    format::parse_years(s)?.ok_or_else(|| t!("expected a year or a range of years").into_owned())
}

fn parse_language(s: &str) -> Result<String, String> {
    match lang::find(s) {
        Some(language) => Ok(language.code.to_string()),
        None => {
            let codes: Vec<&str> = lang::LANGUAGES.iter().map(|l| l.code).collect();
            Err(t!(
                "unknown language \"%{code}\": expected %{codes}",
                code = s,
                codes = codes.join(", ")
            )
            .into_owned())
        }
    }
}

/// Loads the settings file and applies the environment and the overrides.
/// Returns the settings in force, then those of the file alone.
pub fn load_settings(cli: &Cli) -> Result<(Settings, Settings), String> {
    let (mut settings, saved) =
        Settings::load_both(cli.config.as_deref()).map_err(|e| e.to_string())?;
    cli.overrides.apply(&mut settings);
    // Without one, the language stays the one the program started with: the
    // one of the system.
    if settings.language.is_some() {
        lang::apply(settings.language.as_deref());
    }
    Ok((settings, saved))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_years() {
        assert_eq!(parse_years("1921-1925").unwrap(), (1921, 1925));
        assert_eq!(parse_years("1925 - 1921").unwrap(), (1921, 1925));
        assert_eq!(parse_years("1921").unwrap(), (1921, 1921));
        assert!(parse_years("abc").is_err());
    }

    #[test]
    fn parses_command_line() {
        let cli = Cli::try_parse_from([
            "gallica",
            "download",
            "cb327110547",
            "--years",
            "1921",
            "--variant",
            "width:800",
            "-y",
            "--out",
            "/tmp/x",
        ])
        .unwrap();
        assert!(matches!(cli.command, Some(Command::Download { .. })));
        let search = Cli::try_parse_from([
            "gallica",
            "search",
            "belles",
            "images",
            "--kind",
            "Periodical",
            "--years",
            "1921",
        ])
        .unwrap();
        match search.command {
            Some(Command::Search {
                words, kind, limit, ..
            }) => {
                assert_eq!(words, ["belles", "images"]);
                assert_eq!(kind, Some(DocumentKind::Periodical));
                assert_eq!(limit, 20);
            }
            other => panic!("{other:?}"),
        }
        assert!(Cli::try_parse_from(["gallica", "search", "x", "--cql", "y"]).is_err());
        assert!(Cli::try_parse_from(["gallica", "search-text", "bpt6k961263c"]).is_err());
        assert_eq!(cli.overrides.variant, Some(VariantSpec::Width(800)));
        assert_eq!(cli.overrides.years, Some((1921, 1921)));
        assert!(cli.overrides.yes);
        let mut s = Settings::default();
        cli.overrides.apply(&mut s);
        assert_eq!(s.output_dir, PathBuf::from("/tmp/x"));
        assert_eq!(s.variant, VariantSpec::Width(800));
    }
}
