//! The non-interactive commands: drive the core and print to the terminal.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gallica_core::engine::{EventReceiver, channel};
use gallica_core::log::LogLayer;
use gallica_core::{
    Action, App, AppState, Command, Engine, Event, Failure, LogLevel, Lookup, Phase, Resolved,
    SearchPage, SearchRequest, TargetStatus, TextMatches, TextSearchRequest, format,
};
use indicatif::{MultiProgress, ProgressBar, ProgressDrawTarget, ProgressStyle};
use rust_i18n::t;

use crate::cli::{Cli, load_settings};
use crate::{EXIT_BLOCKED, EXIT_PARTIAL, EXIT_USAGE, fail};

/// What the command should do once the target is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Print the resolved target.
    Info,
    /// Print the plan and its estimate.
    Plan,
    /// Download.
    Download,
}

/// The log output of the headless commands: lines on stderr, above the
/// progress bars while they are shown.
#[derive(Clone, Default)]
pub struct Printer {
    bars: Arc<Mutex<Option<MultiProgress>>>,
}

impl Printer {
    /// The log output.
    pub fn layer(&self) -> LogLayer {
        let printer = self.clone();
        LogLayer::new(move |entry| printer.println(&entry.line()))
    }

    fn println(&self, line: &str) {
        let bars = self.bars.lock().ok().and_then(|b| b.clone());
        match bars {
            Some(multi) => {
                let _ = multi.println(line);
            }
            None => eprintln!("{line}"),
        }
    }

    pub(crate) fn set_bars(&self, multi: Option<MultiProgress>) {
        if let Ok(mut bars) = self.bars.lock() {
            *bars = multi;
        }
    }
}

/// Runs one headless command and returns the exit code. Settings are not
/// saved: what is given here is for one invocation.
pub async fn run(cli: &Cli, printer: &Printer, mode: Mode, target: &str) -> u8 {
    let settings = match load_settings(cli) {
        Ok((settings, _)) => settings,
        Err(e) => {
            fail(&e.to_string());
            return EXIT_USAGE;
        }
    };
    let (tx, rx) = channel();
    let engine = match Engine::new(&settings, tx, tokio::runtime::Handle::current()) {
        Ok(e) => e,
        Err(e) => {
            fail(&e.to_string());
            return EXIT_USAGE;
        }
    };
    let mut driver = Driver {
        app: App::new(settings),
        engine,
        rx,
        mode,
        yes: cli.overrides.yes,
        progress: None,
        printer: printer.clone(),
        blocked: false,
        interrupted: false,
    };
    driver.run(target).await
}

/// Searches the catalogue, prints one page of results and returns the exit
/// code.
pub async fn search(cli: &Cli, request: SearchRequest) -> u8 {
    let answer = lookup(cli, Action::Search(request), |state| {
        answered(&state.search.catalogue)
    });
    match answer.await {
        Ok(page) => {
            print_results(&page);
            0
        }
        Err(code) => code,
    }
}

/// Searches the text of a document, prints the matches and returns the exit
/// code.
pub async fn search_text(cli: &Cli, request: TextSearchRequest) -> u8 {
    let answer = lookup(cli, Action::SearchText(request), |state| {
        answered(&state.search.text)
    });
    match answer.await {
        Ok(matches) => {
            print_matches(&matches);
            0
        }
        Err(code) => code,
    }
}

/// The answer of a search, once it is there.
pub(crate) fn answered<T: Clone>(lookup: &Lookup<T>) -> Option<Result<T, Failure>> {
    match lookup {
        Lookup::Idle | Lookup::Running => None,
        Lookup::Done(answer) => Some(Ok(answer.clone())),
        Lookup::Failed(failure) => Some(Err(failure.clone())),
    }
}

/// Sends one action and waits for what `answer` finds in the state. The log
/// says why there is none; the error is the exit code.
pub(crate) async fn lookup<T>(
    cli: &Cli,
    action: Action,
    answer: impl Fn(&AppState) -> Option<Result<T, Failure>>,
) -> Result<T, u8> {
    let usage = |e: String| {
        fail(&e.to_string());
        EXIT_USAGE
    };
    let (settings, _) = load_settings(cli).map_err(usage)?;
    let (tx, mut rx) = channel();
    let mut engine = Engine::new(&settings, tx, tokio::runtime::Handle::current())
        .map_err(|e| usage(e.to_string()))?;
    let mut app = App::new(settings);
    for command in app.update(action) {
        engine.execute(command);
    }
    loop {
        match answer(&app.state) {
            Some(Ok(answer)) => return Ok(answer),
            Some(Err(failure)) if failure.blocked => return Err(EXIT_BLOCKED),
            Some(Err(_)) => return Err(EXIT_USAGE),
            None => {}
        }
        let event = rx.recv().await.ok_or(EXIT_USAGE)?;
        for command in app.apply(event) {
            engine.execute(command);
        }
    }
}

/// Prints a line of a card: a label, then its value in the same column
/// whatever the language.
pub(crate) fn field(label: &str, value: impl std::fmt::Display) {
    println!("{} {value}", crate::pad(label, 11));
}

fn print_results(page: &SearchPage) {
    let Some((first, last)) = page.range() else {
        println!("{}", t!("No result"));
        return;
    };
    println!(
        "{}",
        t!(
            "%{count} results, %{first}–%{last}",
            count = format::count(page.total.into()),
            first = first,
            last = last
        )
    );
    for (i, hit) in page.hits.iter().enumerate() {
        println!(
            "{:>5}  {:<13} {:<11} {:<12} {}",
            first + i as u32,
            hit.ark.as_ref().map_or("?", |ark| ark.name()),
            hit.date.as_deref().unwrap_or(""),
            hit.typedoc.as_deref().unwrap_or(""),
            hit.title.as_deref().unwrap_or("?"),
        );
    }
    if let Some(next) = page.next {
        println!("{}", t!("More with --start %{next}", next = next));
    }
}

fn print_matches(matches: &TextMatches) {
    let ark = matches.ark.as_ref().map_or("?", |ark| ark.name());
    match matches.view {
        Some(view) => println!(
            "{}",
            t!(
                "%{count} words match \"%{query}\" on view %{view} of %{ark}",
                count = matches.count,
                query = matches.query,
                view = view,
                ark = ark
            )
        ),
        None => println!(
            "{}",
            t!(
                "%{count} pages match \"%{query}\" in %{ark}",
                count = matches.count,
                query = matches.query,
                ark = ark
            )
        ),
    }
    for found in &matches.matches {
        if let Some(view) = found.page
            && !found.excerpt.is_empty()
        {
            println!("{:>7}  {}", format!("f{view}"), found.excerpt);
        }
        if let (Some(width), Some(height)) = (found.page_width, found.page_height) {
            println!(
                "  {}",
                t!(
                    "image of %{width}×%{height} px",
                    width = width,
                    height = height
                )
            );
        }
        for word in &found.words {
            println!(
                "  x {:<6} y {:<6} {}×{}",
                word.x, word.y, word.width, word.height
            );
        }
    }
}

struct Driver {
    app: App,
    engine: Engine,
    rx: EventReceiver,
    mode: Mode,
    yes: bool,
    progress: Option<Bars>,
    printer: Printer,
    blocked: bool,
    /// Ctrl-C was pressed.
    interrupted: bool,
}

struct Bars {
    multi: MultiProgress,
    overall: ProgressBar,
    item: ProgressBar,
}

impl Driver {
    async fn run(&mut self, target: &str) -> u8 {
        self.act(Action::SetInput(target.to_string()));
        self.act(Action::Resolve);

        // Resolution (and automatic planning).
        loop {
            let Some(event) = self.rx.recv().await else {
                return EXIT_USAGE;
            };
            self.handle(event);
            match (&self.app.state.target.status, &self.app.state.run.phase) {
                (TargetStatus::Failed(_), _) => {
                    return if self.blocked {
                        EXIT_BLOCKED
                    } else {
                        EXIT_USAGE
                    };
                }
                (TargetStatus::Resolved, _) if self.mode == Mode::Info => {
                    self.print_info();
                    return 0;
                }
                (TargetStatus::Resolved, Phase::Ready) => break,
                (TargetStatus::Resolved, Phase::Idle) if self.app.state.plan.is_none() => {
                    // Planning failed; the log said why.
                    return if self.blocked {
                        EXIT_BLOCKED
                    } else {
                        EXIT_USAGE
                    };
                }
                _ => {}
            }
        }

        self.print_plan();
        if self.mode == Mode::Plan {
            return 0;
        }

        // Download.
        if !self.app.state.settings.has_contact() {
            fail(&t!(
                "a contact address is required; pass --contact or set it in the settings file"
            ));
            return EXIT_USAGE;
        }
        if self.app.state.settings.variant.is_full_resolution() && !self.yes {
            fail(&t!(
                "the largest images are limited to 15 MB per minute by the BnF, about 10 pages; re-run with --yes to confirm the estimate above"
            ));
            return EXIT_USAGE;
        }
        self.start_bars();
        self.act(Action::Start);
        let mut ctrl_c = Box::pin(tokio::signal::ctrl_c());
        loop {
            tokio::select! {
                event = self.rx.recv() => {
                    let Some(event) = event else { break };
                    self.handle(event);
                    if !self.app.state.run.phase.is_active() && self.app.state.run.progress.finished_at.is_some() {
                        break;
                    }
                }
                _ = &mut ctrl_c => {
                    if self.interrupted {
                        self.finish_bars();
                        return EXIT_PARTIAL;
                    }
                    self.interrupted = true;
                    ctrl_c = Box::pin(tokio::signal::ctrl_c());
                    self.app.log(LogLevel::Warn, t!("Interrupted (Ctrl-C again to abort at once)"));
                    self.act(Action::Cancel);
                }
            }
        }
        self.finish_bars();
        let run = &self.app.state.run;
        if self.blocked {
            EXIT_BLOCKED
        } else if run.progress.failed_items > 0 || matches!(run.phase, Phase::Failed(_)) {
            EXIT_PARTIAL
        } else {
            0
        }
    }

    fn act(&mut self, action: Action) {
        let commands = self.app.update(action);
        self.execute(commands);
    }

    fn handle(&mut self, event: Event) {
        self.blocked |= match &event {
            Event::Blocked(_) => true,
            Event::Resolved { result: Err(e), .. } | Event::Planned { result: Err(e), .. } => {
                e.blocked
            }
            _ => false,
        };
        let commands = self.app.apply(event);
        self.execute(commands);
        self.update_bars();
    }

    fn execute(&mut self, commands: Vec<Command>) {
        for command in commands {
            if !matches!(command, Command::SaveSettings(_)) {
                self.engine.execute(command);
            }
        }
    }

    fn print_info(&self) {
        let Some(resolved) = &self.app.state.target.resolved else {
            return;
        };
        match resolved {
            Resolved::Periodical {
                ark,
                title,
                years,
                total_issues,
            } => {
                field(&t!("Periodical"), ark.gallica_url());
                field(&t!("Title"), title.as_deref().unwrap_or("?"));
                let span = match (years.first(), years.last()) {
                    (Some(a), Some(b)) => format!("{a}–{b}"),
                    _ => t!("none").into_owned(),
                };
                field(
                    &t!("Years"),
                    t!(
                        "%{span} (%{count} years with issues online)",
                        span = span,
                        count = years.len()
                    ),
                );
                if let Some(n) = total_issues {
                    field(&t!("Issues"), format::count(*n as u64));
                }
            }
            Resolved::Document {
                ark,
                title,
                date,
                typedoc,
                views,
                rights,
            } => {
                field(&t!("Document"), ark.gallica_url());
                field(&t!("Title"), title.as_deref().unwrap_or("?"));
                field(&t!("Date"), date.as_deref().unwrap_or("?"));
                field(&t!("Type"), typedoc.as_deref().unwrap_or("?"));
                field(&t!("Views"), views);
                if !rights.is_empty() {
                    field(&t!("Rights"), rights.join(" / "));
                }
            }
        }
    }

    fn print_plan(&self) {
        let Some(plan) = &self.app.state.plan else {
            return;
        };
        let settings = &self.app.state.settings;
        let est = &plan.estimate;
        let views = format::count(est.views);
        let plan_line = if est.views_known {
            t!(
                "Plan: %{items} items, %{views} views as %{variant} (%{description})",
                items = est.items,
                views = views,
                variant = settings.variant,
                description = settings.variant.description()
            )
        } else {
            t!(
                "Plan: %{items} items, about %{views} views as %{variant} (%{description})",
                items = est.items,
                views = views,
                variant = settings.variant,
                description = settings.variant.description()
            )
        };
        println!("{plan_line}");
        let metadata = format::count(est.metadata_requests);
        let images = format::count(est.image_requests);
        let size = format::bytes(est.bytes_guess);
        let mut cost = if est.text_requests > 0 {
            t!(
                "%{metadata} metadata + %{images} image + %{texts} text requests, about %{size}",
                metadata = metadata,
                images = images,
                texts = est.text_requests,
                size = size
            )
        } else {
            t!(
                "%{metadata} metadata + %{images} image requests, about %{size}",
                metadata = metadata,
                images = images,
                size = size
            )
        }
        .into_owned();
        if let Some(d) = est.minimum.filter(|d| *d > Duration::ZERO) {
            cost.push_str(", ");
            cost.push_str(&t!(
                "at least %{time} under the BnF quotas",
                time = format::duration(d)
            ));
        }
        println!("      {cost}");
        let present = self.app.state.present_count();
        if present > 0 {
            println!(
                "      {}",
                t!("%{count} more are already downloaded", count = present)
            );
        }
        println!(
            "      {}",
            t!("into %{folder}", folder = settings.output_dir.display())
        );
        if self.mode == Mode::Plan {
            const MAX: usize = 60;
            for item in plan.items.iter().take(MAX) {
                println!(
                    "{} {:<12} {:<16} {}",
                    if self.app.state.is_present(item.id) {
                        "✓"
                    } else {
                        " "
                    },
                    item.date
                        .map(|d| d.to_string())
                        .or_else(|| item.year.map(|y| y.to_string()))
                        .unwrap_or_default(),
                    item.ark.name(),
                    item.label
                );
            }
            if plan.items.len() > MAX {
                println!(
                    "  {}",
                    t!("... %{count} more", count = plan.items.len() - MAX)
                );
            }
        }
    }

    fn start_bars(&mut self) {
        let multi = MultiProgress::new();
        if !std::io::IsTerminal::is_terminal(&std::io::stderr()) {
            multi.set_draw_target(ProgressDrawTarget::hidden());
        }
        let overall = multi.add(ProgressBar::new(
            self.app.state.run.progress.views_total.unwrap_or(0),
        ));
        overall.set_style(
            ProgressStyle::with_template(&format!(
                "{{prefix:>8}} [{{bar:30}}] {} {{msg}}",
                t!("%{count} views", count = "{pos}/{len}")
            ))
            .expect("valid template")
            .progress_chars("=> "),
        );
        overall.set_prefix(t!("total"));
        let item = multi.add(ProgressBar::new(0));
        item.set_style(
            ProgressStyle::with_template("{prefix:>8} [{bar:30}] {pos}/{len} {msg}")
                .expect("valid template")
                .progress_chars("=> "),
        );
        item.set_prefix(t!("item"));
        overall.enable_steady_tick(Duration::from_millis(250));
        self.printer.set_bars(Some(multi.clone()));
        self.progress = Some(Bars {
            multi,
            overall,
            item,
        });
    }

    fn update_bars(&mut self) {
        let Some(bars) = &self.progress else { return };
        let run = &self.app.state.run;
        let p = &run.progress;
        bars.overall.set_length(p.views_total.unwrap_or(0));
        bars.overall.set_position(p.views_done);
        bars.overall.set_message(format!(
            "{}, {}, {}",
            t!(
                "%{count} items",
                count = format!("{}/{}", p.items_done, p.items_total)
            ),
            format::bytes(p.bytes),
            p.pace().join(", ")
        ));
        if let Some(i) = run.current
            && let Some(it) = run.items.get(i)
        {
            let name = self
                .app
                .state
                .plan
                .as_ref()
                .and_then(|pl| pl.items.get(i))
                .map(|pi| {
                    pi.date
                        .map(|d| d.to_string())
                        .unwrap_or_else(|| pi.ark.name().to_string())
                })
                .unwrap_or_default();
            bars.item.set_length(it.total_views.unwrap_or(0) as u64);
            bars.item.set_position(it.done_views as u64);
            bars.item.set_message(name);
        }
    }

    fn finish_bars(&mut self) {
        if let Some(bars) = self.progress.take() {
            bars.item.finish_and_clear();
            bars.overall.finish_and_clear();
            let _ = bars.multi.clear();
            self.printer.set_bars(None);
        }
        let run = &self.app.state.run;
        let outcome = if self.interrupted {
            t!("Cancelled")
        } else {
            run.phase.label()
        };
        println!("{outcome}: {}", run.progress.summary());
    }
}
