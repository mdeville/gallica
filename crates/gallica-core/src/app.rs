//! The pure state machine: actions and events in, commands out.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rust_i18n::t;

use crate::library::{LibraryAnswer, LibraryRequest};
use crate::log::{self, LogLevel};
use crate::messages::{Action, Command, Event, Failure, ItemOutcome, Present, RequestId};
use crate::plan;
use crate::search::Lookup;
use crate::settings::Settings;
use crate::state::{
    AppState, Estimate, ItemId, ItemState, ItemStatus, Phase, Plan, PlanItem, Progress, Run,
    TargetStatus,
};

/// The application.
#[derive(Debug, Clone, Default)]
pub struct App {
    /// The state front ends draw.
    pub state: AppState,
    /// What gets saved: the settings file and the changes made since, without
    /// the overrides of the command line and the environment.
    saved: Settings,
    /// The latest request to the engine.
    request: RequestId,
    /// The latest catalogue search, which does not make the request above
    /// out of date.
    search_request: RequestId,
    /// The latest search in a text, likewise.
    text_request: RequestId,
    /// The scan in progress says nothing unless something changed.
    quiet_scan: bool,
    /// The latest request to the library, scans included, likewise.
    library_request: RequestId,
}

impl App {
    /// Creates an application with the given settings.
    pub fn new(settings: Settings) -> App {
        App::with_saved(settings.clone(), settings)
    }

    /// Creates an application with the given settings, of which only `saved`
    /// and the changes the user makes are to be saved.
    pub fn with_saved(settings: Settings, saved: Settings) -> App {
        App {
            state: AppState {
                settings,
                ..Default::default()
            },
            saved,
            request: 0,
            search_request: 0,
            text_request: 0,
            library_request: 0,
            quiet_scan: false,
        }
    }

    /// Numbers a new request, which makes the answers to the others out of
    /// date.
    fn next_request(&mut self) -> RequestId {
        self.request += 1;
        self.request
    }

    /// Applies a user action.
    pub fn update(&mut self, action: Action) -> Vec<Command> {
        let s = &mut self.state;
        match action {
            Action::SetInput(text) => {
                if text != s.target.input {
                    s.target.input = text;
                    s.target.status = TargetStatus::Idle;
                }
                vec![]
            }
            Action::Resolve => {
                let input = s.target.input.trim().to_string();
                if input.is_empty() {
                    self.log(LogLevel::Warn, t!("Enter a Gallica URL or ARK first"));
                    return vec![];
                }
                if s.run.phase.is_active() {
                    self.log(
                        LogLevel::Warn,
                        t!("A run is in progress; cancel it before resolving another target"),
                    );
                    return vec![];
                }
                s.target.status = TargetStatus::Resolving;
                s.target.resolved = None;
                s.plan = None;
                s.left_out.clear();
                s.run = Run {
                    phase: Phase::Resolving,
                    ..Default::default()
                };
                let request = self.next_request();
                vec![Command::Resolve { request, input }]
            }
            Action::SetYears(years) => {
                let years = years.map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
                self.change_settings(|st| st.years = years)
            }
            Action::SetMaxIssues(n) => {
                self.change_settings(|st| st.max_issues = n.filter(|n| *n > 0))
            }
            Action::SetVariant(v) => self.change_settings(|st| st.variant = v),
            Action::SetOutputDir(dir) => {
                let commands = self.change_settings(|st| st.output_dir = dir.clone());
                let output = &self.state.settings.output_dir;
                self.state.library.enter(output);
                commands
            }
            Action::SetOverwrite(b) => self.change_settings(|st| st.overwrite = b),
            Action::SetSaveText(b) => self.change_settings(|st| st.save_text = b),
            Action::SetLanguage(code) => {
                // Not a setting of the run: it may change during one.
                let code = code
                    .and_then(|code| crate::lang::find(&code))
                    .map(|language| language.code.to_string());
                s.settings.language = code.clone();
                self.saved.language = code;
                vec![Command::SaveSettings(self.saved.clone())]
            }
            Action::SetTheme(theme) => {
                s.settings.theme = theme;
                self.saved.theme = theme;
                vec![Command::SaveSettings(self.saved.clone())]
            }
            Action::SetContact(c) => {
                let c = c.trim().to_string();
                if !Settings::is_valid_contact(&c) {
                    self.log(
                        LogLevel::Error,
                        t!(
                            "The contact address can only hold unaccented letters, digits and signs"
                        ),
                    );
                    return vec![];
                }
                let before = s.settings.user_agent();
                let contact = (!c.is_empty()).then_some(c);
                let mut cmds = self.change_settings(|st| st.contact = contact.clone());
                let user_agent = self.state.settings.user_agent();
                if user_agent != before {
                    cmds.push(Command::SetUserAgent(user_agent));
                }
                cmds
            }
            Action::BuildPlan => self.build_plan(),
            Action::Start => self.start(None),
            Action::RetryFailed => {
                let failed: Vec<ItemId> = s
                    .run
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, it)| it.status == ItemStatus::Failed)
                    .map(|(i, _)| i)
                    .collect();
                if failed.is_empty() {
                    self.log(LogLevel::Info, t!("No failed item to retry"));
                    return vec![];
                }
                self.start(Some(failed))
            }
            Action::Pause => {
                if s.run.phase == Phase::Running {
                    s.run.phase = Phase::Paused;
                    self.log(LogLevel::Info, t!("Paused"));
                    vec![Command::Pause]
                } else {
                    vec![]
                }
            }
            Action::Resume => {
                if s.run.phase == Phase::Paused {
                    s.run.phase = Phase::Running;
                    self.log(LogLevel::Info, t!("Resumed"));
                    vec![Command::Resume]
                } else {
                    vec![]
                }
            }
            Action::Cancel => {
                if s.run.phase.is_active() {
                    s.run.cancel_requested = true;
                    self.log(LogLevel::Warn, t!("Cancelling..."));
                    vec![Command::Cancel]
                } else {
                    vec![]
                }
            }
            Action::LeaveOut { items, out } => self.leave_out(&items, out),
            Action::OpenJob(path) => {
                if s.run.phase.is_active() {
                    self.log(
                        LogLevel::Warn,
                        t!("A run is in progress; cancel it before opening a job"),
                    );
                    return vec![];
                }
                // An answer still on its way would replace the job.
                if matches!(s.run.phase, Phase::Resolving | Phase::Planning) {
                    s.run.phase = Phase::Idle;
                    if s.target.status == TargetStatus::Resolving {
                        s.target.status = TargetStatus::Idle;
                    }
                }
                let request = self.next_request();
                vec![Command::OpenJob { request, path }]
            }
            Action::Search(search) => {
                self.search_request += 1;
                s.search.request = Some(search.clone());
                if let Err(message) = search.cql() {
                    return self.search_failed(message);
                }
                s.search.catalogue = Lookup::Running;
                vec![Command::Search {
                    request: self.search_request,
                    search,
                }]
            }
            Action::SearchText(search) => {
                self.text_request += 1;
                s.search.text_request = Some(search.clone());
                let missing = if search.target.trim().is_empty() {
                    Some(t!("Give the document to search: a Gallica URL or an ARK"))
                } else if search.query.trim().is_empty() {
                    Some(t!("Give the words to search in the document"))
                } else {
                    None
                };
                if let Some(message) = missing {
                    s.search.text = Lookup::Failed(Failure {
                        message: message.to_string(),
                        blocked: false,
                    });
                    self.log(LogLevel::Warn, message);
                    return vec![];
                }
                s.search.text = Lookup::Running;
                vec![Command::SearchText {
                    request: self.text_request,
                    search,
                }]
            }
            Action::ScanLibrary | Action::RefreshLibrary => {
                let quiet = action == Action::RefreshLibrary;
                s.library.enter(&s.settings.output_dir);
                if s.library.scan.is_running() {
                    if !quiet {
                        self.log(LogLevel::Info, t!("The library is being scanned already"));
                    }
                    return vec![];
                }
                self.quiet_scan = quiet;
                self.library_request += 1;
                s.library.scanning(self.library_request);
                vec![Command::ScanLibrary {
                    request: self.library_request,
                    root: s.settings.output_dir.clone(),
                }]
            }
            Action::Library(
                LibraryRequest::DeleteDocuments(_) | LibraryRequest::DeleteTitle(_),
            ) if s.run.phase.is_active() => {
                self.log(
                    LogLevel::Warn,
                    t!("A run is in progress; cancel it before deleting a document"),
                );
                vec![]
            }
            Action::Library(request) => self.ask_library(request),
            Action::Quit => {
                s.quit = true;
                let active = s.run.phase.is_active();
                let mut cmds = vec![Command::SaveSettings(self.saved.clone())];
                if active {
                    cmds.insert(0, Command::Cancel);
                }
                cmds.push(Command::Quit);
                cmds
            }
        }
    }

    /// Asks the library of the output directory.
    fn ask_library(&mut self, what: LibraryRequest) -> Vec<Command> {
        let root = self.state.settings.output_dir.clone();
        self.library_request += 1;
        self.state.library.enter(&root);
        self.state.library.ask(self.library_request, what.clone());
        vec![Command::Library {
            request: self.library_request,
            root,
            what,
        }]
    }

    /// Asks again what a change made out of date. Not once the output
    /// directory is another one.
    fn ask_library_again(&mut self, requests: Vec<LibraryRequest>) -> Vec<Command> {
        if self.state.library.root != self.state.settings.output_dir {
            return vec![];
        }
        requests
            .into_iter()
            .flat_map(|request| self.ask_library(request))
            .collect()
    }

    /// Applies an engine event.
    pub fn apply(&mut self, event: Event) -> Vec<Command> {
        match event {
            Event::Resolved { request, .. }
            | Event::Planned { request, .. }
            | Event::ItemsChecked { request, .. }
            | Event::JobLoaded { request, .. }
                if request != self.request =>
            {
                vec![]
            }
            Event::Resolved {
                result: Ok(resolved),
                ..
            } => {
                self.log(
                    LogLevel::Info,
                    t!("Resolved: %{what}", what = resolved.summary()),
                );
                let s = &mut self.state;
                s.target.resolved = Some(resolved);
                s.target.status = TargetStatus::Resolved;
                s.run.phase = Phase::Idle;
                self.build_plan()
            }
            Event::Resolved { result: Err(e), .. } => {
                let e = e.message;
                self.state.target.status = TargetStatus::Failed(e.clone());
                self.state.run.phase = Phase::Idle;
                self.log(
                    LogLevel::Error,
                    t!("Could not resolve the target: %{error}", error = e),
                );
                vec![]
            }
            Event::Planned {
                result: Ok(plan),
                present,
                ..
            } => {
                self.set_plan(plan.items, &present);
                self.log_plan();
                vec![]
            }
            Event::ItemsChecked { present, .. } => {
                // A run that started since looks by itself.
                if self.state.run.phase == Phase::Ready
                    && let Some(plan) = self.state.plan.clone()
                {
                    self.set_plan(plan.items.clone(), &present);
                    self.log_plan();
                }
                vec![]
            }
            Event::Planned { result: Err(e), .. } => {
                self.state.plan = None;
                self.state.run.phase = Phase::Idle;
                self.log(
                    LogLevel::Error,
                    t!("Could not build the plan: %{error}", error = e.message),
                );
                vec![]
            }
            Event::ItemStarted(id) => {
                self.state.run.current = Some(id);
                let counted = self.is_counted(id);
                if let Some(it) = self.state.run.items.get_mut(id) {
                    // What was found on disk before may be gone.
                    *it = ItemState {
                        status: ItemStatus::Fetching,
                        total_views: it.total_views,
                        ..Default::default()
                    };
                }
                // It was left out too late.
                if !counted {
                    self.count_items();
                }
                vec![]
            }
            Event::ItemViews { item, total } => {
                self.set_total_views(item, total);
                vec![]
            }
            Event::ViewDone {
                item,
                bytes,
                skipped,
                ..
            } => {
                let s = &mut self.state;
                if let Some(it) = s.run.items.get_mut(item) {
                    it.done_views += 1;
                    it.bytes += bytes;
                }
                s.run.progress.views_done += 1;
                s.run.progress.views_fetched += u64::from(!skipped);
                s.run.progress.bytes += bytes;
                s.run.progress.quota_waiting = None;
                vec![]
            }
            Event::ViewFailed { item, view, error } => {
                let ark = self.item_ark(item);
                self.log(LogLevel::Warn, format!("{ark} f{view}: {error}"));
                vec![]
            }
            Event::ItemFinished { item, result } => {
                if let Ok(ItemOutcome::Skipped { views }) = result {
                    self.set_total_views(item, views);
                }
                let s = &mut self.state;
                s.run.current = None;
                let mut message = None;
                if let Some(it) = s.run.items.get_mut(item) {
                    match result {
                        Ok(ItemOutcome::Done) => it.status = ItemStatus::Done,
                        Ok(ItemOutcome::Skipped { views }) => {
                            it.status = ItemStatus::Skipped;
                            it.done_views = views;
                            s.run.progress.views_done += views as u64;
                        }
                        Err(e) => {
                            it.status = ItemStatus::Failed;
                            it.error = Some(e.clone());
                            s.run.progress.failed_items += 1;
                            message = Some(e);
                        }
                    }
                }
                s.run.progress.items_done += 1;
                if let Some(e) = message {
                    let ark = self.item_ark(item);
                    self.log(LogLevel::Error, format!("{ark}: {e}"));
                }
                vec![]
            }
            Event::QuotaWait { class, wait } => {
                let p = &mut self.state.run.progress;
                p.quota_waits += 1;
                p.quota_waiting = Some((class, wait, Instant::now()));
                if wait >= Duration::from_secs(5) {
                    self.log(
                        LogLevel::Info,
                        t!(
                            "Quota %{class}: waiting %{wait}",
                            class = format!("{class:?}"),
                            wait = crate::format::duration(wait)
                        ),
                    );
                }
                vec![]
            }
            Event::Log(level, message) => {
                self.log(level, message);
                vec![]
            }
            Event::Blocked(message) | Event::RunFailed(message) => {
                self.state.run.phase = Phase::Failed(message.clone());
                self.log(LogLevel::Error, message);
                vec![]
            }
            Event::RunFinished { failed, cancelled } => {
                let s = &mut self.state;
                s.run.progress.finished_at = Some(Instant::now());
                s.run.progress.quota_waiting = None;
                s.run.current = None;
                let aborted = matches!(s.run.phase, Phase::Failed(_));
                if !aborted {
                    s.run.phase = if cancelled {
                        Phase::Ready
                    } else {
                        Phase::Finished
                    };
                }
                s.run.cancel_requested = false;
                let outcome = match (aborted, cancelled) {
                    (true, _) => t!("Stopped"),
                    (false, true) => t!("Cancelled"),
                    (false, false) => t!("Finished"),
                };
                let summary = format!("{outcome}: {}", s.run.progress.summary());
                self.log(
                    if failed > 0 || aborted {
                        LogLevel::Warn
                    } else {
                        LogLevel::Info
                    },
                    summary,
                );
                vec![]
            }
            Event::JobLoaded {
                result: Ok(job), ..
            } => {
                let s = &mut self.state;
                s.target.input = job.input;
                s.target.resolved = Some(job.resolved);
                s.target.status = TargetStatus::Resolved;
                s.settings.apply_job(job.settings);
                s.left_out = job.left_out.into_iter().collect();
                s.run = Run {
                    phase: Phase::Ready,
                    items: vec![ItemState::default(); job.plan.items.len()],
                    ..Default::default()
                };
                s.plan = Some(job.plan);
                self.log(LogLevel::Info, t!("Job loaded; Start resumes it"));
                self.check_items()
            }
            Event::JobLoaded { result: Err(e), .. } => {
                self.log(
                    LogLevel::Error,
                    t!("Could not open the job: %{error}", error = e),
                );
                vec![]
            }
            Event::Searched { request, .. } if request != self.search_request => vec![],
            Event::TextSearched { request, .. } if request != self.text_request => vec![],
            Event::LibraryAnswered { request, result } => {
                if let Err(e) = &result {
                    self.log(LogLevel::Error, e.message.clone());
                }
                let deleted = matches!(result, Ok(LibraryAnswer::Deleted(_)));
                let again = self.state.library.answer(request, result);
                let mut commands = self.ask_library_again(again);
                if deleted {
                    commands.extend(self.check_items());
                }
                commands
            }
            Event::LibraryScanning { request, .. } | Event::LibraryScanned { request, .. }
                if !self.state.library.is_scan(request) =>
            {
                vec![]
            }
            Event::LibraryScanning { progress, .. } => {
                self.state.library.progress = progress;
                vec![]
            }
            Event::LibraryScanned {
                result: Ok(report), ..
            } => {
                let changed = report.added + report.updated + report.removed > 0;
                if self.quiet_scan && !changed {
                    self.state.library.scan = Lookup::Done(report);
                    return vec![];
                }
                for problem in &report.problems {
                    self.log(LogLevel::Warn, problem.clone());
                }
                self.log(
                    LogLevel::Info,
                    t!(
                        "Library: %{documents} documents, %{pages} pages (%{added} new documents, %{updated} changed, %{removed} removed)",
                        documents = crate::format::count(report.documents),
                        pages = crate::format::count(report.pages),
                        added = report.added,
                        updated = report.updated,
                        removed = report.removed
                    ),
                );
                self.state.library.scan = Lookup::Done(report);
                let again = self.state.library.to_refresh();
                self.ask_library_again(again)
            }
            Event::LibraryScanned { result: Err(e), .. } => {
                self.log(
                    LogLevel::Error,
                    t!("Could not scan the library: %{error}", error = e.message),
                );
                self.state.library.scan = Lookup::Failed(e);
                vec![]
            }
            Event::Searched {
                result: Ok(page), ..
            } => {
                self.log(
                    LogLevel::Info,
                    t!(
                        "Search: %{count} results",
                        count = crate::format::count(page.total.into())
                    ),
                );
                for diagnostic in &page.diagnostics {
                    self.log(LogLevel::Warn, format!("Search: {diagnostic}"));
                }
                self.state.search.catalogue = Lookup::Done(page);
                vec![]
            }
            Event::Searched { result: Err(e), .. } => {
                self.log(
                    LogLevel::Error,
                    t!("Search failed: %{error}", error = e.message),
                );
                self.state.search.catalogue = Lookup::Failed(e);
                vec![]
            }
            Event::TextSearched {
                result: Ok(matches),
                ..
            } => {
                self.log(
                    LogLevel::Info,
                    t!(
                        "Search in the text: %{count} matches",
                        count = matches.count
                    ),
                );
                self.state.search.text = Lookup::Done(matches);
                vec![]
            }
            Event::TextSearched { result: Err(e), .. } => {
                self.log(
                    LogLevel::Error,
                    t!("Search in the text failed: %{error}", error = e.message),
                );
                self.state.search.text = Lookup::Failed(e);
                vec![]
            }
        }
    }

    /// Records a catalogue search that cannot be sent.
    fn search_failed(&mut self, message: String) -> Vec<Command> {
        self.log(LogLevel::Warn, message.clone());
        self.state.search.catalogue = Lookup::Failed(Failure {
            message,
            blocked: false,
        });
        vec![]
    }

    /// Changes the settings in force and the ones to save alike.
    fn change_settings(&mut self, f: impl Fn(&mut Settings)) -> Vec<Command> {
        if self.state.run.phase.is_active() {
            self.log(LogLevel::Warn, t!("Settings cannot change during a run"));
            return vec![];
        }
        let before = self.state.settings.clone();
        let planned = self.state.plan.is_some() && self.state.run.phase != Phase::Planning;
        f(&mut self.state.settings);
        f(&mut self.saved);
        let s = &self.state;
        let after = &s.settings;
        let items_changed = before.years != after.years || before.max_issues != after.max_issues;
        let cost_changed = before.variant != after.variant || before.save_text != after.save_text;
        let files_changed =
            before.output_dir != after.output_dir || before.overwrite != after.overwrite;
        if s.target.resolved.is_none() {
            return vec![];
        }
        match &s.plan {
            // The same items at another cost: nothing to ask of Gallica.
            Some(plan) if planned && !items_changed && (cost_changed || files_changed) => {
                let items = plan.items.clone();
                self.set_plan(items, &Present::default());
                self.check_items()
            }
            _ if cost_changed || items_changed => self.build_plan(),
            _ if files_changed && s.run.phase == Phase::Planning => self.build_plan(),
            _ => vec![],
        }
    }

    /// Looks up again which items of the plan are on disk.
    fn check_items(&mut self) -> Vec<Command> {
        let s = &self.state;
        let (Some(resolved), Some(plan)) = (s.target.resolved.clone(), s.plan.clone()) else {
            return vec![];
        };
        if s.run.phase != Phase::Ready {
            return vec![];
        }
        let settings = s.settings.clone();
        vec![Command::CheckItems {
            request: self.next_request(),
            resolved,
            plan,
            settings,
        }]
    }

    /// The cost of the plan without what is left out or on disk already.
    fn estimate(&self, items: &[PlanItem]) -> Option<Estimate> {
        let s = &self.state;
        let resolved = s.target.resolved.as_ref()?;
        let mut wanted = items.to_vec();
        wanted.retain(|item| !s.is_left_out(item) && !s.is_present(item.id));
        Some(plan::estimate(resolved, &wanted, &s.settings))
    }

    /// Leaves items out of the download, or takes them back.
    fn leave_out(&mut self, items: &[ItemId], out: bool) -> Vec<Command> {
        let s = &mut self.state;
        let Some(plan) = s.plan.clone() else {
            return vec![];
        };
        for &id in items {
            // Nor is there anything to leave out of what is there already.
            let fetching = s.run.items.get(id).map(|it| it.status) == Some(ItemStatus::Fetching)
                || (out && s.is_present(id));
            let Some(item) = plan.items.get(id).filter(|_| !fetching) else {
                continue;
            };
            if out {
                s.left_out.insert(item.ark.clone());
            } else {
                s.left_out.remove(&item.ark);
            }
        }
        if let Some(estimate) = self.estimate(&plan.items) {
            self.state.plan = Some(Arc::new(Plan {
                items: plan.items.clone(),
                estimate,
            }));
        }
        if !self.state.run.phase.is_active() {
            return vec![];
        }
        self.count_items();
        vec![Command::LeaveOut(self.state.left_out.clone())]
    }

    /// `true` for the items that count in the progress of the run: the others
    /// are left out, and were not started.
    fn is_counted(&self, id: ItemId) -> bool {
        let s = &self.state;
        let started = s
            .run
            .items
            .get(id)
            .is_some_and(|it| it.status != ItemStatus::Pending);
        let item = s.plan.as_ref().and_then(|p| p.items.get(id));
        started || item.is_some_and(|item| !s.is_left_out(item))
    }

    /// Counts the items and the views of the run.
    fn count_items(&mut self) {
        let Some(plan) = self.state.plan.clone() else {
            return;
        };
        let counted: Vec<&PlanItem> = plan
            .items
            .iter()
            .filter(|item| self.is_counted(item.id))
            .collect();
        let run = &mut self.state.run;
        run.progress.items_total = counted.len();
        run.progress.views_total = Some(
            counted
                .iter()
                .filter_map(|item| Some(expected_views(run.items.get(item.id)?, item.views)))
                .sum(),
        );
    }

    /// Takes a new plan, ready to start.
    fn set_plan(&mut self, items: Vec<PlanItem>, present: &Present) {
        let states = items.iter().map(|item| match present.get(&item.id) {
            Some(&views) => ItemState {
                status: ItemStatus::Skipped,
                done_views: views,
                total_views: Some(views),
                ..Default::default()
            },
            None => ItemState::default(),
        });
        self.state.run = Run {
            phase: Phase::Ready,
            items: states.collect(),
            ..Default::default()
        };
        if let Some(estimate) = self.estimate(&items) {
            self.state.plan = Some(Arc::new(Plan { items, estimate }));
        }
    }

    fn log_plan(&mut self) {
        let Some(plan) = self.state.plan.clone() else {
            return;
        };
        let est = &plan.estimate;
        let requests = est.metadata_requests + est.image_requests + est.text_requests;
        let mut msg = if est.views_known {
            t!(
                "Plan: %{items} items, %{views} views, %{requests} requests",
                items = est.items,
                views = est.views,
                requests = requests
            )
        } else {
            t!(
                "Plan: %{items} items, about %{views} views, %{requests} requests",
                items = est.items,
                views = est.views,
                requests = requests
            )
        }
        .into_owned();
        if let Some(min) = est.minimum {
            msg.push_str(", ");
            msg.push_str(&t!("at least %{time}", time = crate::format::duration(min)));
        }
        let present = self.state.present_count();
        if present > 0 {
            msg.push_str(", ");
            msg.push_str(&t!("%{count} already downloaded", count = present));
        }
        self.log(LogLevel::Info, msg);
    }

    /// Records the number of views of an item and adjusts the total.
    fn set_total_views(&mut self, id: ItemId, total: u32) {
        let s = &mut self.state;
        let planned = s
            .plan
            .as_ref()
            .and_then(|p| p.items.get(id))
            .and_then(|i| i.views);
        let Some(item) = s.run.items.get_mut(id) else {
            return;
        };
        let before = expected_views(item, planned);
        item.total_views = Some(total);
        if let Some(sum) = &mut s.run.progress.views_total {
            *sum = (*sum + u64::from(total)).saturating_sub(before);
        }
    }

    fn build_plan(&mut self) -> Vec<Command> {
        let s = &mut self.state;
        let Some(resolved) = s.target.resolved.clone() else {
            return vec![];
        };
        if s.run.phase.is_active() {
            return vec![];
        }
        s.run.phase = Phase::Planning;
        let settings = s.settings.clone();
        vec![Command::BuildPlan {
            request: self.next_request(),
            resolved,
            settings,
        }]
    }

    fn start(&mut self, only: Option<Vec<ItemId>>) -> Vec<Command> {
        let s = &mut self.state;
        let (Some(resolved), Some(plan)) = (s.target.resolved.clone(), s.plan.clone()) else {
            self.log(LogLevel::Warn, t!("Resolve a target first"));
            return vec![];
        };
        if s.run.phase.is_active() || s.run.phase == Phase::Planning {
            return vec![];
        }
        if !s.settings.has_contact() {
            self.log(
                LogLevel::Error,
                t!(
                    "Set a contact address in the settings first; it is sent to Gallica with every request"
                ),
            );
            return vec![];
        }
        // Keep the state of the items that are not retried.
        let retried: Option<HashSet<ItemId>> =
            only.as_ref().map(|only| only.iter().copied().collect());
        let items: Vec<ItemState> = (0..plan.items.len())
            .map(|i| match &retried {
                Some(retried) if !retried.contains(&i) => {
                    s.run.items.get(i).cloned().unwrap_or_default()
                }
                // The run looks at those too, without a request.
                None if s.is_present(i) && !s.is_left_out(&plan.items[i]) => s.run.items[i].clone(),
                _ => ItemState::default(),
            })
            .collect();
        let selected = plan
            .items
            .iter()
            .filter(|item| !s.is_left_out(item))
            .filter(|item| retried.as_ref().is_none_or(|r| r.contains(&item.id)))
            .count();
        if selected == 0 {
            self.log(LogLevel::Warn, t!("Every item is left out of the download"));
            return vec![];
        }
        let kept: Vec<&ItemState> = items
            .iter()
            .filter(|it| retried.is_some() && it.status != ItemStatus::Pending)
            .collect();
        let kept_done = kept.len();
        let kept_views: u64 = kept.iter().map(|it| it.done_views as u64).sum();
        s.run = Run {
            phase: Phase::Running,
            items,
            progress: Progress {
                items_done: kept_done,
                views_done: kept_views,
                started_at: Some(Instant::now()),
                ..Default::default()
            },
            ..Default::default()
        };
        let folder = s.settings.output_dir.display().to_string();
        let variant = s.settings.variant;
        self.count_items();
        let message = t!(
            "Starting: %{items} items as %{variant} into %{folder}",
            items = selected,
            variant = variant,
            folder = folder
        );
        self.log(LogLevel::Info, message);
        vec![
            Command::SaveSettings(self.saved.clone()),
            Command::StartRun {
                resolved,
                plan,
                settings: self.state.settings.clone(),
                only,
                left_out: self.state.left_out.clone(),
            },
        ]
    }

    fn item_ark(&self, item: ItemId) -> String {
        self.state
            .plan
            .as_ref()
            .and_then(|p| p.items.get(item))
            .map(|i| i.ark.name().to_string())
            .unwrap_or_else(|| t!("item %{number}", number = item).into_owned())
    }

    /// Logs an application message (see [`crate::log`]).
    pub fn log(&mut self, level: LogLevel, message: impl Into<String>) {
        log::emit(level, &message.into());
    }
}

/// Views of an item: known from its page list or the plan, else a guess.
fn expected_views(item: &ItemState, planned: Option<u32>) -> u64 {
    item.total_views
        .or(planned)
        .unwrap_or(plan::DEFAULT_VIEWS_PER_ISSUE)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Theme;
    use crate::settings::VariantSpec;
    use crate::state::{Estimate, Plan, PlanItem, Resolved};
    use gallica::{Ark, QuotaClass};

    fn resolved() -> Resolved {
        Resolved::Periodical {
            ark: Ark::new("cb327110547").unwrap(),
            title: Some("Les Belles images".into()),
            years: vec![1921, 1922],
            total_issues: Some(2),
        }
    }

    fn plan() -> Plan {
        let items: Vec<PlanItem> = (0..2)
            .map(|i| PlanItem {
                id: i,
                ark: Ark::new(format!("bpt6k96126{i}c")).unwrap(),
                date: None,
                year: Some(1921),
                label: String::new(),
                views: None,
            })
            .collect();
        Plan {
            estimate: Estimate {
                items: 2,
                views: 16,
                views_known: false,
                metadata_requests: 5,
                image_requests: 16,
                image_class: QuotaClass::Preview,
                text_requests: 0,
                minimum: None,
                bytes_guess: 0,
            },
            items,
        }
    }

    fn planned(app: &mut App) {
        app.apply(Event::Planned {
            request: app.request,
            result: Ok(plan()),
            present: Present::default(),
        });
    }

    fn ready_app() -> App {
        let mut app = App::new(Settings {
            contact: Some("me@example.org".into()),
            ..Settings::default()
        });
        app.update(Action::SetInput("cb327110547".into()));
        let cmds = app.update(Action::Resolve);
        assert!(matches!(cmds[0], Command::Resolve { .. }));
        let cmds = app.apply(Event::Resolved {
            request: app.request,
            result: Ok(resolved()),
        });
        assert!(
            matches!(cmds[0], Command::BuildPlan { .. }),
            "auto-plans after resolve"
        );
        assert_eq!(app.state.run.phase, Phase::Planning);
        planned(&mut app);
        assert_eq!(app.state.run.phase, Phase::Ready);
        app
    }

    #[test]
    fn resolve_requires_input() {
        let (log, _guard) = log::capture();
        let mut app = App::new(Settings::default());
        assert!(app.update(Action::Resolve).is_empty());
        assert_eq!(log.snapshot().last().unwrap().level, LogLevel::Warn);
    }

    #[test]
    fn start_requires_contact() {
        let mut app = ready_app();
        let (log, _guard) = log::capture();
        app.state.settings.contact = None;
        assert!(app.update(Action::Start).is_empty());
        assert_eq!(app.state.run.phase, Phase::Ready);
        assert_eq!(log.snapshot().last().unwrap().level, LogLevel::Error);
    }

    #[test]
    fn full_run_flow() {
        let mut app = ready_app();
        let cmds = app.update(Action::Start);
        assert!(matches!(cmds[1], Command::StartRun { only: None, .. }));
        assert_eq!(app.state.run.phase, Phase::Running);
        assert_eq!(app.state.run.progress.views_total, Some(16));

        app.apply(Event::ItemStarted(0));
        app.apply(Event::ItemViews { item: 0, total: 3 });
        assert_eq!(app.state.run.progress.views_total, Some(3 + 8));
        for v in 1..=3 {
            app.apply(Event::ViewDone {
                item: 0,
                view: v,
                bytes: 100,
                skipped: false,
            });
        }
        app.apply(Event::ItemFinished {
            item: 0,
            result: Ok(ItemOutcome::Done),
        });
        assert_eq!(app.state.run.items[0].status, ItemStatus::Done);
        assert_eq!(app.state.run.progress.bytes, 300);

        app.apply(Event::ItemStarted(1));
        app.apply(Event::ItemFinished {
            item: 1,
            result: Err("boom".into()),
        });
        assert_eq!(app.state.run.items[1].status, ItemStatus::Failed);
        app.apply(Event::RunFinished {
            failed: 1,
            cancelled: false,
        });
        assert_eq!(app.state.run.phase, Phase::Finished);
        assert_eq!(app.state.run.progress.failed_items, 1);

        // Retry only the failed item, keeping the first one's state.
        let cmds = app.update(Action::RetryFailed);
        match &cmds[1] {
            Command::StartRun { only, .. } => assert_eq!(only, &Some(vec![1])),
            other => panic!("{other:?}"),
        }
        assert_eq!(app.state.run.items[0].status, ItemStatus::Done);
        assert_eq!(app.state.run.items[1].status, ItemStatus::Pending);
        assert_eq!(app.state.run.progress.items_done, 1);
    }

    #[test]
    fn pause_resume_cancel() {
        let mut app = ready_app();
        app.update(Action::Start);
        assert_eq!(app.update(Action::Pause), vec![Command::Pause]);
        assert_eq!(app.state.run.phase, Phase::Paused);
        assert!(app.update(Action::Pause).is_empty());
        assert_eq!(app.update(Action::Resume), vec![Command::Resume]);
        assert_eq!(app.update(Action::Cancel), vec![Command::Cancel]);
        assert!(app.state.run.cancel_requested);
        app.apply(Event::RunFinished {
            failed: 0,
            cancelled: true,
        });
        assert_eq!(app.state.run.phase, Phase::Ready);
        assert!(!app.state.run.cancel_requested);
    }

    #[test]
    fn settings_changes_replan_and_are_blocked_while_running() {
        let mut app = ready_app();
        // Another variant only changes the cost: no request is needed.
        let commands = app.update(Action::SetVariant(VariantSpec::Full));
        assert!(matches!(*commands, [Command::CheckItems { .. }]));
        assert_eq!(app.state.run.phase, Phase::Ready);
        let estimate = &app.state.plan.as_ref().unwrap().estimate;
        assert_eq!(estimate.image_class, QuotaClass::IiifImage);
        assert!(
            matches!(
                *app.update(Action::SetOverwrite(true)),
                [Command::CheckItems { .. }]
            ),
            "the plan is the same, what is there no longer counts"
        );
        assert!(app.update(Action::SetYears(Some((1930, 1920)))).len() == 1);
        assert_eq!(app.state.settings.years, Some((1920, 1930)));
        planned(&mut app);

        app.update(Action::Start);
        assert!(
            app.update(Action::SetVariant(VariantSpec::MedRes))
                .is_empty()
        );
        assert_eq!(app.state.settings.variant, VariantSpec::Full);
    }

    #[test]
    fn blocked_marks_run_failed() {
        let mut app = ready_app();
        app.update(Action::Start);
        app.apply(Event::Blocked("challenge".into()));
        app.apply(Event::RunFinished {
            failed: 1,
            cancelled: false,
        });
        assert_eq!(app.state.run.phase, Phase::Failed("challenge".into()));
    }

    #[test]
    fn quit_saves_settings() {
        let mut app = ready_app();
        let cmds = app.update(Action::Quit);
        assert!(app.state.quit);
        assert!(matches!(cmds[0], Command::SaveSettings(_)));
        assert_eq!(cmds.last(), Some(&Command::Quit));
    }

    #[test]
    fn answers_out_of_date_are_ignored() {
        let mut app = ready_app();
        app.update(Action::SetMaxIssues(Some(1)));
        let first = app.request;
        app.update(Action::SetMaxIssues(Some(2)));
        app.apply(Event::Planned {
            request: first,
            result: Ok(plan()),
            present: Present::default(),
        });
        assert_eq!(app.state.run.phase, Phase::Planning);
        planned(&mut app);
        app.update(Action::Start);
        app.apply(Event::Planned {
            request: first,
            result: Ok(plan()),
            present: Present::default(),
        });
        assert_eq!(app.state.run.phase, Phase::Running);
        assert!(
            app.update(Action::OpenJob("job.json".into())).is_empty(),
            "not during a run"
        );
    }

    #[test]
    fn a_new_contact_changes_the_user_agent() {
        let mut app = ready_app();
        let cmds = app.update(Action::SetContact("other@example.org".into()));
        match &cmds[..] {
            [Command::SetUserAgent(ua)] => assert!(ua.ends_with("contact:other@example.org")),
            other => panic!("{other:?}"),
        }
        assert!(
            app.update(Action::SetContact("é@example.org".into()))
                .is_empty()
        );
        assert_eq!(
            app.state.settings.contact.as_deref(),
            Some("other@example.org")
        );
    }

    #[test]
    fn the_language_is_a_setting() {
        let mut app = App::new(Settings::default());
        let cmds = app.update(Action::SetLanguage(Some("fr_FR.UTF-8".into())));
        assert_eq!(app.state.settings.language.as_deref(), Some("fr"));
        match &cmds[..] {
            [Command::SaveSettings(saved)] => assert_eq!(saved.language.as_deref(), Some("fr")),
            other => panic!("{other:?}"),
        }
        app.update(Action::SetLanguage(Some("klingon".into())));
        assert_eq!(app.state.settings.language, None, "the one of the system");
    }

    #[test]
    fn the_theme_is_a_setting() {
        let mut app = App::new(Settings::default());
        let cmds = app.update(Action::SetTheme(Some(Theme::Light)));
        match &cmds[..] {
            [Command::SaveSettings(saved)] => {
                assert_eq!(saved.theme, Some(Theme::Light));
                assert_eq!(saved.for_job().theme, None);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn overrides_are_not_saved() {
        let saved = Settings::default();
        let overridden = Settings {
            variant: VariantSpec::Full,
            contact: Some("me@example.org".into()),
            ..saved.clone()
        };
        let mut app = App::with_saved(overridden, saved.clone());
        app.update(Action::SetSaveText(true));
        assert_eq!(
            app.update(Action::Quit)[0],
            Command::SaveSettings(Settings {
                save_text: true,
                ..saved
            })
        );
    }

    #[test]
    fn a_job_keeps_the_personal_settings() {
        let mut app = ready_app();
        let job = crate::job::JobFile {
            left_out: vec![],
            version: crate::job::JOB_VERSION,
            input: "cb327110547".into(),
            resolved: resolved(),
            settings: Settings {
                variant: VariantSpec::LowRes,
                contact: Some("someone@else.org".into()),
                quotas: Some(gallica::Quotas::unlimited()),
                ..Settings::default()
            },
            plan: Arc::new(plan()),
            saved_at: 0,
        };
        assert_eq!(job.settings.for_job().contact, None);
        app.update(Action::OpenJob("job.json".into()));
        app.apply(Event::JobLoaded {
            request: app.request,
            result: Ok(Box::new(job)),
        });
        let s = &app.state.settings;
        assert_eq!(s.variant, VariantSpec::LowRes);
        assert_eq!(s.contact.as_deref(), Some("me@example.org"));
        assert_eq!(s.quotas, None);
        assert_eq!(app.saved.variant, VariantSpec::HighRes);
    }

    #[test]
    fn skipped_views_do_not_speed_up_the_eta() {
        let mut app = ready_app();
        app.update(Action::Start);
        app.apply(Event::ItemStarted(0));
        app.apply(Event::ItemFinished {
            item: 0,
            result: Ok(ItemOutcome::Skipped { views: 100 }),
        });
        let p = &app.state.run.progress;
        assert_eq!((p.views_done, p.views_total), (100, Some(108)));
        assert_eq!(p.eta(), None);
    }

    #[test]
    fn a_local_failure_fails_the_run() {
        let mut app = ready_app();
        app.update(Action::Start);
        app.apply(Event::RunFailed("disk full".into()));
        app.apply(Event::RunFinished {
            failed: 0,
            cancelled: false,
        });
        assert_eq!(app.state.run.phase, Phase::Failed("disk full".into()));
    }
}
