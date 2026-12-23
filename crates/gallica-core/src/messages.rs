//! Actions (from the user), events (from the engine) and commands (to the
//! engine).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gallica::{Ark, QuotaClass};

use crate::job::JobFile;
use crate::library::{LibraryAnswer, LibraryRequest, ScanProgress, ScanReport};
use crate::log::LogLevel;
use crate::search::{SearchPage, SearchRequest, TextMatches, TextSearchRequest};
use crate::settings::{Settings, Theme, VariantSpec};
use crate::state::{ItemId, Plan, Resolved};

/// Number of a request to the engine. An answer that does not carry the
/// number of the latest request is out of date and ignored.
pub type RequestId = u64;

/// Why the engine could not answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// What went wrong.
    pub message: String,
    /// `true` when the BnF refuses this client (HTTP 403).
    pub blocked: bool,
}

/// What the user can do. Identical for every front end.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// The target text changed.
    SetInput(String),
    /// Resolve the target text.
    Resolve,
    /// Restrict a periodical to these years (inclusive).
    SetYears(Option<(u16, u16)>),
    /// Keep only the first N items of the plan (test runs).
    SetMaxIssues(Option<usize>),
    /// How images are fetched.
    SetVariant(VariantSpec),
    /// Where files go.
    SetOutputDir(PathBuf),
    /// Overwrite existing files.
    SetOverwrite(bool),
    /// Also fetch the plain text of each item.
    SetSaveText(bool),
    /// Contact address for the User-Agent.
    SetContact(String),
    /// Language of the messages, by its code; `None` is the one of the
    /// system. The front end then applies it, see [`crate::lang::apply`].
    SetLanguage(Option<String>),
    /// Change the colours of the desktop application; `None` is those of the
    /// system.
    SetTheme(Option<Theme>),
    /// Build (or rebuild) the plan.
    BuildPlan,
    /// Start the run.
    Start,
    /// Pause the run.
    Pause,
    /// Resume the run.
    Resume,
    /// Cancel the run.
    Cancel,
    /// Run again the items that failed.
    RetryFailed,
    /// Leave these items of the plan out of the download, or take them back.
    /// During a run, it holds for those not started yet.
    LeaveOut {
        /// The items.
        items: Vec<ItemId>,
        /// `false` to take them back.
        out: bool,
    },
    /// Load a previous job file.
    OpenJob(PathBuf),
    /// Search the catalogue. Allowed at any time, a run included.
    Search(SearchRequest),
    /// Search the text of one document. Allowed at any time as well.
    SearchText(TextSearchRequest),
    /// Bring the library of the output directory up to date with its
    /// folders. Allowed at any time.
    ScanLibrary,
    /// The same without a word, unless something changed: for the scans the
    /// user did not ask for.
    RefreshLibrary,
    /// Read or change the library of the output directory. Allowed at any
    /// time.
    Library(LibraryRequest),
    /// Leave the application.
    Quit,
}

/// The items downloaded already with the settings of the plan, with their
/// number of views.
pub type Present = HashMap<ItemId, u32>;

/// What the engine reports.
#[derive(Debug, Clone)]
pub enum Event {
    /// The target was resolved, or not.
    Resolved {
        /// The request answered.
        request: RequestId,
        /// What the target is.
        result: Result<Resolved, Failure>,
    },
    /// The plan was built, or not.
    Planned {
        /// The request answered.
        request: RequestId,
        /// The plan.
        result: Result<Plan, Failure>,
        /// The items there already.
        present: Present,
    },
    /// Work on an item started.
    ItemStarted(ItemId),
    /// The number of views of an item is known.
    ItemViews {
        /// Item.
        item: ItemId,
        /// Number of views.
        total: u32,
    },
    /// One view was fetched or skipped.
    ViewDone {
        /// Item.
        item: ItemId,
        /// View number.
        view: u32,
        /// Bytes written (0 when skipped).
        bytes: u64,
        /// `true` when the file already existed.
        skipped: bool,
    },
    /// One view failed for good.
    ViewFailed {
        /// Item.
        item: ItemId,
        /// View number.
        view: u32,
        /// Why.
        error: String,
    },
    /// What is on disk of the plan was looked up again.
    ItemsChecked {
        /// The request answered.
        request: RequestId,
        /// The items there already.
        present: Present,
    },
    /// Work on an item finished.
    ItemFinished {
        /// Item.
        item: ItemId,
        /// Outcome.
        result: Result<ItemOutcome, String>,
    },
    /// A request is waiting for a quota.
    QuotaWait {
        /// Which quota.
        class: QuotaClass,
        /// For how long.
        wait: Duration,
    },
    /// A log line.
    Log(LogLevel, String),
    /// Gallica refuses our requests; the run stops.
    Blocked(String),
    /// The run cannot go on, for a reason on this side (disk full, folder not
    /// writable) or because the BnF asks for a long wait.
    RunFailed(String),
    /// The run is over.
    RunFinished {
        /// Items that failed.
        failed: u32,
        /// `true` when stopped by Cancel.
        cancelled: bool,
    },
    /// A job file was loaded, or not.
    JobLoaded {
        /// The request answered.
        request: RequestId,
        /// The job.
        result: Result<Box<JobFile>, String>,
    },
    /// A catalogue search was answered, or not.
    Searched {
        /// The request answered, numbered apart from the others.
        request: RequestId,
        /// One page of results.
        result: Result<SearchPage, Failure>,
    },
    /// A search in the text of a document was answered, or not.
    TextSearched {
        /// The request answered, numbered apart from the others.
        request: RequestId,
        /// The matches.
        result: Result<TextMatches, Failure>,
    },
    /// The scan of the library goes on.
    LibraryScanning {
        /// The request answered, numbered with those to the library.
        request: RequestId,
        /// How far it is.
        progress: ScanProgress,
    },
    /// The scan of the library is over, or could not be made.
    LibraryScanned {
        /// The request answered.
        request: RequestId,
        /// What was found.
        result: Result<ScanReport, Failure>,
    },
    /// The library answered, or not.
    LibraryAnswered {
        /// The request answered, numbered apart from the others.
        request: RequestId,
        /// The answer.
        result: Result<LibraryAnswer, Failure>,
    },
}

/// How an item ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemOutcome {
    /// Fetched in this run.
    Done,
    /// Already complete from a previous run.
    Skipped {
        /// Views recorded by the previous run.
        views: u32,
    },
}

/// What the engine is asked to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Resolve a target.
    Resolve {
        /// Comes back with the answer.
        request: RequestId,
        /// URL or ARK.
        input: String,
    },
    /// Build the plan.
    BuildPlan {
        /// Comes back with the answer.
        request: RequestId,
        /// The resolved target.
        resolved: Resolved,
        /// Settings (years, max issues, variant...).
        settings: Settings,
    },
    /// Look up which items of the plan are on disk already.
    CheckItems {
        /// Comes back with the answer.
        request: RequestId,
        /// The resolved target.
        resolved: Resolved,
        /// The plan.
        plan: Arc<Plan>,
        /// Settings (folder, variant...).
        settings: Settings,
    },
    /// Start a run.
    StartRun {
        /// The resolved target.
        resolved: Resolved,
        /// The plan.
        plan: Arc<Plan>,
        /// Settings.
        settings: Settings,
        /// Restrict to these items (retry), else all.
        only: Option<Vec<ItemId>>,
        /// The documents left out.
        left_out: HashSet<Ark>,
    },
    /// Leave these documents, and no other, out of the current run.
    LeaveOut(HashSet<Ark>),
    /// Pause the run.
    Pause,
    /// Resume the run.
    Resume,
    /// Cancel the run.
    Cancel,
    /// Read a job file.
    OpenJob {
        /// Comes back with the answer.
        request: RequestId,
        /// The job file.
        path: PathBuf,
    },
    /// Search the catalogue.
    Search {
        /// Comes back with the answer.
        request: RequestId,
        /// What to search.
        search: SearchRequest,
    },
    /// Search the text of one document.
    SearchText {
        /// Comes back with the answer.
        request: RequestId,
        /// What to search, and where.
        search: TextSearchRequest,
    },
    /// Scan a library.
    ScanLibrary {
        /// Comes back with the answer.
        request: RequestId,
        /// Its folder.
        root: PathBuf,
    },
    /// Read or change a library.
    Library {
        /// Comes back with the answer.
        request: RequestId,
        /// Its folder.
        root: PathBuf,
        /// What to do.
        what: LibraryRequest,
    },
    /// Identify as this `User-Agent` from now on.
    SetUserAgent(String),
    /// Save settings to the config file.
    SaveSettings(Settings),
    /// The front end should exit.
    Quit,
}
