//! The `gallica library` commands: what was downloaded, on the terminal.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use gallica_core::gallica::Ark;
use gallica_core::library::{
    CollectionEntry, CorpusFormat, DEFAULT_PAGES, DocumentEntry, PageCard, PageResults, TitleEntry,
    parse_views,
};
use gallica_core::{
    Action, LibraryAnswer, LibraryRequest, PageQuery, PageSelection, ScanReport, format,
};
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use rust_i18n::t;
use serde::Serialize;

use crate::cli::Cli;
use crate::headless::{Printer, answered, field, lookup};
use crate::{EXIT_PARTIAL, EXIT_USAGE, fail, pad};

/// Options of every `gallica library` command.
#[derive(Debug, Clone, Args)]
pub struct LibraryArgs {
    /// Print the answer as JSON.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: LibraryCommand,
}

/// The `gallica library` commands.
#[derive(Debug, Clone, Subcommand)]
pub enum LibraryCommand {
    /// Bring the library up to date with the folders. To run after a
    /// download; images already known are not read again.
    Scan,
    /// List the periodicals and documents, or the issues of one periodical.
    List {
        /// Gallica URL or ARK of a periodical or of a document.
        #[arg(value_parser = parse_ark)]
        target: Option<Ark>,
    },
    /// Find pages by the words of their text, saved with --save-text.
    /// Accents and plurals do not matter. The criteria given must all hold;
    /// --years is one of them.
    Search {
        /// The words. Several in quotes are looked for together, and chev*
        /// finds what starts with it.
        words: Vec<String>,

        /// Only in this document or periodical: an ARK, a Gallica URL, or
        /// words of the title.
        #[arg(long = "in", value_name = "TITLE")]
        within: Option<String>,

        /// Only pages with this tag.
        #[arg(long, value_name = "TAG")]
        tag: Option<String>,

        /// Only pages of this collection.
        #[arg(long, value_name = "NAME")]
        collection: Option<String>,

        /// Position of the first result.
        #[arg(long, value_name = "N", default_value_t = 1)]
        start: u32,

        /// Number of results, 500 at most.
        #[arg(long, value_name = "N", default_value_t = DEFAULT_PAGES)]
        limit: u32,
    },
    /// Print all that is known of a page, its text included.
    Show {
        /// Gallica URL or ARK of the document.
        #[arg(value_parser = parse_ark)]
        ark: Ark,
        /// The view. Not needed with the URL of a page.
        view: Option<u32>,
    },
    /// Add tags to pages.
    Tag {
        /// Gallica URL or ARK of the document.
        #[arg(value_parser = parse_ark)]
        ark: Ark,
        /// The views: 3, 3-5 or 1,3-5.
        views: String,
        /// The tags.
        #[arg(required = true)]
        tags: Vec<String>,
        /// Remove them instead.
        #[arg(long)]
        remove: bool,
    },
    /// Write the note of a page, in place of the one it has.
    Note {
        /// Gallica URL or ARK of the document.
        #[arg(value_parser = parse_ark)]
        ark: Ark,
        /// The view.
        view: u32,
        /// The note.
        #[arg(required_unless_present = "remove")]
        text: Vec<String>,
        /// Remove the note instead.
        #[arg(long, conflicts_with = "text")]
        remove: bool,
    },
    /// Keep pages in named collections, and export them.
    #[command(subcommand)]
    Collection(CollectionCommand),
    /// Save the tags, the notes and the collections to a file: the backup of
    /// the library, as JSON lines. The rest comes back with a scan.
    Export {
        /// The file, compressed if its name ends in .gz. Kept if it exists,
        /// unless --overwrite is given.
        file: PathBuf,
    },
    /// Add the tags, the notes and the collections of a backup to the
    /// library. Of two notes on a page, the latest stays.
    Import {
        /// The file `export` wrote.
        file: PathBuf,
    },
}

/// The `gallica library collection` commands.
#[derive(Debug, Clone, Subcommand)]
pub enum CollectionCommand {
    /// List the collections.
    List,
    /// Add pages to a collection, created if needed.
    Add {
        /// Name of the collection.
        name: String,
        /// Gallica URL or ARK of the document.
        #[arg(value_parser = parse_ark)]
        ark: Ark,
        /// The views: 3, 3-5 or 1,3-5.
        views: String,
    },
    /// Take pages out of a collection.
    Remove {
        /// Name of the collection.
        name: String,
        /// Gallica URL or ARK of the document.
        #[arg(value_parser = parse_ark)]
        ark: Ark,
        /// The views: 3, 3-5 or 1,3-5.
        views: String,
    },
    /// Delete a collection. Its pages stay in the library.
    Delete {
        /// Name of the collection.
        name: String,
    },
    /// Write a collection to a file, one row per page.
    Export {
        /// Name of the collection.
        name: String,
        /// The file. Kept if it exists, unless --overwrite is given.
        file: PathBuf,
        /// csv or json. That of the file name by default.
        #[arg(long, value_name = "FORMAT")]
        format: Option<CorpusFormat>,
    },
}

fn parse_ark(s: &str) -> Result<Ark, String> {
    Ark::parse(s).map_err(|e| e.to_string())
}

/// Runs a `gallica library` command and returns the exit code.
pub async fn run(cli: &Cli, printer: &Printer, args: &LibraryArgs) -> u8 {
    let request = match &args.command {
        LibraryCommand::Scan => return scan(cli, printer, args.json).await,
        command => match request(cli, command) {
            Ok(request) => request,
            Err(message) => {
                fail(&message);
                return EXIT_USAGE;
            }
        },
    };
    let topic = request.topic();
    let answer = lookup(cli, Action::Library(request), |state| {
        state.library.outcome(topic)
    });
    match answer.await {
        Ok(answer) if args.json => print_json(&answer),
        Ok(answer) => print(&args.command, &answer),
        Err(code) => return code,
    }
    0
}

/// What a command asks of the library.
fn request(cli: &Cli, command: &LibraryCommand) -> Result<LibraryRequest, String> {
    let overwrite = cli.overrides.overwrite;
    let selection = |ark: &Ark, views: &str| {
        Ok::<_, String>(vec![PageSelection {
            ark: ark.clone(),
            views: parse_views(views)?,
        }])
    };
    Ok(match command.clone() {
        LibraryCommand::Scan => unreachable!("not a request"),
        LibraryCommand::List { target: None } => LibraryRequest::Titles,
        LibraryCommand::List { target: Some(ark) } => LibraryRequest::Documents(ark),
        LibraryCommand::Search {
            words,
            within,
            tag,
            collection,
            start,
            limit,
        } => LibraryRequest::Search(PageQuery {
            // The shell took the quotes off what was typed between them.
            words: words
                .iter()
                .map(|w| match w.contains(' ') && !w.contains('"') {
                    true => format!("\"{w}\""),
                    false => w.clone(),
                })
                .collect::<Vec<_>>()
                .join(" "),
            within,
            years: cli.overrides.years,
            tag,
            collection,
            start,
            limit,
        }),
        LibraryCommand::Show { ark, view } => {
            let view = view
                .or(ark.page())
                .ok_or_else(|| t!("Give the view to show").into_owned())?;
            LibraryRequest::Page(ark, view)
        }
        LibraryCommand::Tag {
            ark,
            views,
            tags,
            remove,
        } => LibraryRequest::Tag {
            pages: selection(&ark, &views)?,
            tags,
            remove,
        },
        LibraryCommand::Note {
            ark, view, text, ..
        } => LibraryRequest::Note {
            ark,
            view,
            text: text.join(" "),
        },
        LibraryCommand::Collection(command) => match command {
            CollectionCommand::List => LibraryRequest::Collections,
            CollectionCommand::Add { name, ark, views } => LibraryRequest::Collect {
                collection: name,
                pages: selection(&ark, &views)?,
                remove: false,
            },
            CollectionCommand::Remove { name, ark, views } => LibraryRequest::Collect {
                collection: name,
                pages: selection(&ark, &views)?,
                remove: true,
            },
            CollectionCommand::Delete { name } => LibraryRequest::DeleteCollection(name),
            CollectionCommand::Export { name, file, format } => LibraryRequest::ExportCollection {
                collection: name,
                format: match format {
                    Some(format) => format,
                    None => extension(&file).parse()?,
                },
                file,
                overwrite,
            },
        },
        LibraryCommand::Export { file } => LibraryRequest::Backup { file, overwrite },
        LibraryCommand::Import { file } => LibraryRequest::Restore(file),
    })
}

fn extension(file: &Path) -> &str {
    file.extension().and_then(|e| e.to_str()).unwrap_or("")
}

/// Scans the folders. The log says what was found.
async fn scan(cli: &Cli, printer: &Printer, json: bool) -> u8 {
    let bars = std::io::stderr().is_terminal().then(|| {
        let multi = MultiProgress::new();
        let bar = multi.add(ProgressBar::new(0));
        bar.set_style(
            ProgressStyle::with_template("[{bar:30}] {pos}/{len}")
                .expect("valid template")
                .progress_chars("=> "),
        );
        (multi, bar)
    });
    printer.set_bars(bars.as_ref().map(|(multi, _)| multi.clone()));
    let report = lookup(cli, Action::ScanLibrary, |state| {
        if let Some((_, bar)) = &bars {
            bar.set_length(state.library.progress.total);
            bar.set_position(state.library.progress.done);
        }
        answered(&state.library.scan)
    })
    .await;
    if let Some((multi, bar)) = bars {
        bar.finish_and_clear();
        let _ = multi.clear();
    }
    printer.set_bars(None);
    match report {
        Ok(report) => {
            if json {
                print_value(&report);
            }
            scan_code(&report)
        }
        Err(code) => code,
    }
}

fn scan_code(report: &ScanReport) -> u8 {
    if report.problems.is_empty() {
        0
    } else {
        EXIT_PARTIAL
    }
}

fn print_json(answer: &LibraryAnswer) {
    match answer {
        LibraryAnswer::Titles(titles) => print_value(titles),
        LibraryAnswer::Documents(documents) => print_value(documents),
        LibraryAnswer::DocumentPages(pages) => print_value(pages),
        LibraryAnswer::Pages(results) => print_value(results),
        LibraryAnswer::Page(card) => print_value(card),
        LibraryAnswer::Collections(collections) => print_value(collections),
        LibraryAnswer::Count(count) => print_value(count),
        LibraryAnswer::Deleted(_) => unreachable!("no command asks for it"),
    }
}

fn print_value(value: &impl Serialize) {
    match serde_json::to_string_pretty(value) {
        Ok(json) => println!("{json}"),
        Err(e) => fail(&e.to_string()),
    }
}

fn print(command: &LibraryCommand, answer: &LibraryAnswer) {
    match answer {
        LibraryAnswer::Titles(titles) => print_titles(titles),
        LibraryAnswer::Documents(documents) => print_documents(documents),
        LibraryAnswer::DocumentPages(_) | LibraryAnswer::Deleted(_) => {
            unreachable!("no command asks for it")
        }
        LibraryAnswer::Pages(results) => print_pages(results),
        LibraryAnswer::Page(card) => print_card(card),
        LibraryAnswer::Collections(collections) => print_collections(collections),
        LibraryAnswer::Count(count) => {
            let count = format::count(*count);
            let message = match command {
                LibraryCommand::Export { file } => {
                    t!(
                        "%{count} records written to %{file}",
                        count = count,
                        file = file.display()
                    )
                }
                LibraryCommand::Import { .. } => t!("%{count} records added", count = count),
                LibraryCommand::Collection(CollectionCommand::Export { file, .. }) => t!(
                    "%{count} pages written to %{file}",
                    count = count,
                    file = file.display()
                ),
                LibraryCommand::Collection(CollectionCommand::Delete { .. }) => {
                    t!("Collection of %{count} pages deleted", count = count)
                }
                _ => t!("%{count} changes", count = count),
            };
            println!("{message}");
        }
    }
}

fn print_titles(titles: &[TitleEntry]) {
    if titles.is_empty() {
        println!("{}", t!("The library is empty"));
    }
    for title in titles {
        let years = title.years.map(format::years).unwrap_or_default();
        let size = t!(
            "%{documents} documents, %{pages} pages",
            documents = format::count(title.documents),
            pages = format::count(title.pages)
        );
        let incomplete = match title.incomplete {
            0 => String::new(),
            n => format!(" ({})", t!("%{count} incomplete", count = n)),
        };
        println!(
            "{:<13} {years:<9}  {}  {size}{incomplete}",
            title.ark,
            pad(title.title.as_deref().unwrap_or("?"), 30),
        );
    }
}

fn print_documents(documents: &[DocumentEntry]) {
    for document in documents {
        println!(
            "{:<13} {:<11} {:>9}  {}{}",
            document.ark,
            document.date.as_deref().unwrap_or(""),
            format!("{}/{}", document.pages, document.views),
            document.title.as_deref().unwrap_or("?"),
            match document.complete {
                true => String::new(),
                false => format!(" ({})", t!("incomplete")),
            }
        );
    }
}

fn print_pages(results: &PageResults) {
    if results.hits.is_empty() {
        println!("{}", t!("No result"));
        return;
    }
    println!(
        "{}",
        t!(
            "%{count} results, %{first}–%{last}",
            count = format::count(results.total),
            first = results.start,
            last = u64::from(results.start) + results.hits.len() as u64 - 1
        )
    );
    for hit in &results.hits {
        println!(
            "{:<13} {:<6} {:<11} {}",
            hit.ark,
            hit.view.map_or("?".into(), |v| format!("f{v}")),
            hit.date.as_deref().unwrap_or(""),
            hit.title.as_deref().unwrap_or("?"),
        );
        if let Some(excerpt) = &hit.excerpt {
            println!("    {excerpt}");
        }
    }
    if let Some(next) = results.next() {
        println!("{}", t!("More with --start %{next}", next = next));
    }
}

fn print_card(card: &PageCard) {
    field(&t!("Title"), card.title.as_deref().unwrap_or("?"));
    field(&t!("Date"), card.date.as_deref().unwrap_or("?"));
    field(&t!("Page"), card.label.as_deref().unwrap_or("?"));
    field(&t!("Address"), &card.url);
    let size = card.size.map(|(w, h)| format!(" ({w}×{h})"));
    field(
        &t!("Image"),
        format!("{}{}", card.path, size.unwrap_or_default()),
    );
    if !card.tags.is_empty() {
        field(&t!("Tags"), card.tags.join(", "));
    }
    if !card.collections.is_empty() {
        field(&t!("Collections"), card.collections.join(", "));
    }
    if let Some(note) = &card.note {
        field(&t!("Note"), note);
    }
    if let Some(text) = &card.text {
        println!("\n{text}");
    }
}

fn print_collections(collections: &[CollectionEntry]) {
    if collections.is_empty() {
        println!("{}", t!("There is no collection"));
    }
    for collection in collections {
        println!(
            "{}  {}",
            pad(&collection.name, 30),
            t!("%{count} pages", count = format::count(collection.pages))
        );
    }
}
