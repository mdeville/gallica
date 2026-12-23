//! The application state: everything a front end needs to draw.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gallica::document::Date;
use gallica::{Ark, QuotaClass};
use rust_i18n::t;
use serde::{Deserialize, Serialize};

use crate::format;
use crate::library::LibraryState;
use crate::search::Searches;
use crate::settings::Settings;

/// Index of an item in the plan.
pub type ItemId = usize;

/// The whole state.
#[derive(Debug, Clone, Default)]
pub struct AppState {
    /// What the user asked for and what it resolved to.
    pub target: Target,
    /// Current settings.
    pub settings: Settings,
    /// What a run would download, once planned.
    pub plan: Option<Arc<Plan>>,
    /// The documents of the plan the user does not want. By ARK: they stay
    /// out when the plan is built again.
    pub left_out: HashSet<Ark>,
    /// The current or last run.
    pub run: Run,
    /// The searches, which go on beside the rest.
    pub search: Searches,
    /// The library of the output directory.
    pub library: LibraryState,
    /// Set once the user asked to quit.
    pub quit: bool,
}

impl AppState {
    /// `true` when the user does not want an item of the plan.
    pub fn is_left_out(&self, item: &PlanItem) -> bool {
        self.left_out.contains(&item.ark)
    }

    /// `true` when an item is on disk already with these settings, and was not
    /// downloaded by the current run.
    pub fn is_present(&self, id: ItemId) -> bool {
        let item = self.run.items.get(id);
        item.is_some_and(|it| it.status == ItemStatus::Skipped)
    }

    /// Number of items on disk already, as [`AppState::is_present`].
    pub fn present_count(&self) -> usize {
        (0..self.run.items.len())
            .filter(|id| self.is_present(*id))
            .count()
    }

    /// What to show as the state of an item.
    pub fn status_label(&self, item: &PlanItem) -> Cow<'static, str> {
        match self.run.items.get(item.id).map(|it| it.status) {
            Some(ItemStatus::Pending) | None if self.is_left_out(item) => t!("left out"),
            status => status.unwrap_or_default().label(),
        }
    }
}

/// The target input and its resolution.
#[derive(Debug, Clone, Default)]
pub struct Target {
    /// Text typed by the user (URL or ARK).
    pub input: String,
    /// Resolution status.
    pub status: TargetStatus,
    /// What the input resolved to.
    pub resolved: Option<Resolved>,
}

/// Status of the target resolution.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TargetStatus {
    /// Nothing resolved yet.
    #[default]
    Idle,
    /// Resolution in progress.
    Resolving,
    /// Resolved.
    Resolved,
    /// Resolution failed with this message.
    Failed(String),
}

/// What a target resolved to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Resolved {
    /// A periodical title.
    Periodical {
        /// The periodical ARK.
        ark: Ark,
        /// Title, when it could be found.
        title: Option<String>,
        /// Years with issues online.
        years: Vec<u16>,
        /// Total number of issues online.
        total_issues: Option<u32>,
    },
    /// A single document.
    Document {
        /// The document ARK.
        ark: Ark,
        /// Title.
        title: Option<String>,
        /// Date as given by the record.
        date: Option<String>,
        /// Document type (`fascicule`, `monographie`...).
        typedoc: Option<String>,
        /// Number of views.
        views: u32,
        /// Rights statements.
        rights: Vec<String>,
    },
}

impl Resolved {
    /// The ARK.
    pub fn ark(&self) -> &Ark {
        match self {
            Resolved::Periodical { ark, .. } | Resolved::Document { ark, .. } => ark,
        }
    }

    /// The title, if known.
    pub fn title(&self) -> Option<&str> {
        match self {
            Resolved::Periodical { title, .. } | Resolved::Document { title, .. } => {
                title.as_deref()
            }
        }
    }

    /// `true` for a periodical.
    pub fn is_periodical(&self) -> bool {
        matches!(self, Resolved::Periodical { .. })
    }

    /// One line description.
    pub fn summary(&self) -> String {
        match self {
            Resolved::Periodical {
                years,
                total_issues,
                ..
            } => {
                let span = match (years.first(), years.last()) {
                    (Some(a), Some(b)) if a != b => format!("{a}–{b}"),
                    (Some(a), _) => a.to_string(),
                    _ => t!("no year").into_owned(),
                };
                match total_issues {
                    Some(n) => t!(
                        "Periodical, %{years}, %{issues} issues",
                        years = span,
                        issues = n
                    ),
                    None => t!("Periodical, %{years}", years = span),
                }
                .into_owned()
            }
            Resolved::Document {
                date,
                typedoc,
                views,
                ..
            } => {
                let mut s = typedoc
                    .clone()
                    .unwrap_or_else(|| t!("Document").into_owned());
                if let Some(d) = date {
                    s.push_str(&format!(", {d}"));
                }
                s.push_str(", ");
                s.push_str(&t!("%{count} views", count = views));
                s
            }
        }
    }
}

/// What a run would download.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// One item per issue (periodical) or one item (document).
    pub items: Vec<PlanItem>,
    /// Cost estimate.
    pub estimate: Estimate,
}

/// One unit of work: a document to download.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanItem {
    /// Position in the plan.
    pub id: ItemId,
    /// The document ARK.
    pub ark: Ark,
    /// Publication date, when known.
    pub date: Option<Date>,
    /// Publication year, when known.
    pub year: Option<u16>,
    /// Label as given by Gallica (`03 novembre 1921`, a title...).
    pub label: String,
    /// Number of views, when already known.
    pub views: Option<u32>,
}

impl PlanItem {
    /// When it was published, as far as known: the day, else the year.
    pub fn date_label(&self) -> Option<String> {
        let year = || self.year.map(|year| year.to_string());
        self.date.map(|date| date.to_string()).or_else(year)
    }
}

/// Cost estimate of a plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Estimate {
    /// Number of items.
    pub items: usize,
    /// Number of views (images).
    pub views: u64,
    /// `false` when `views` is a guess from an average.
    pub views_known: bool,
    /// Metadata requests (records, page lists).
    pub metadata_requests: u64,
    /// Image requests.
    pub image_requests: u64,
    /// Quota class the images fall in.
    pub image_class: QuotaClass,
    /// Text requests, when `save_text` is on.
    pub text_requests: u64,
    /// Least duration under the quotas, `None` when unlimited.
    pub minimum: Option<Duration>,
    /// Rough size of the download.
    pub bytes_guess: u64,
}

/// The current or last run.
#[derive(Debug, Clone, Default)]
pub struct Run {
    /// Where we are.
    pub phase: Phase,
    /// One entry per plan item.
    pub items: Vec<ItemState>,
    /// The item being downloaded.
    pub current: Option<ItemId>,
    /// Counters.
    pub progress: Progress,
    /// Set when the user asked to cancel the current run.
    pub cancel_requested: bool,
}

impl Run {
    /// The phase and the counters on one line, parts separated by `sep`.
    pub fn status_line(&self, sep: &str) -> String {
        let p = &self.progress;
        let mut parts = vec![self.phase.label().into_owned()];
        if p.items_total > 0 {
            let items = format!("{}/{}", p.items_done, p.items_total);
            parts.push(t!("%{count} items", count = items).into_owned());
            let views = match p.views_total {
                Some(total) => format!("{}/{total}", p.views_done),
                None => format!("{}/?", p.views_done),
            };
            parts.push(t!("%{count} views", count = views).into_owned());
            parts.push(format::bytes(p.bytes));
            if self.phase.is_active() {
                parts.extend(p.pace());
            } else if p.finished_at.is_some() {
                parts.push(t!("in %{time}", time = format::duration(p.elapsed())).into_owned());
            }
            if p.failed_items > 0 {
                parts.push(t!("%{count} failed", count = p.failed_items).into_owned());
            }
        }
        parts.join(sep)
    }
}

/// Phase of the application.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Phase {
    /// Nothing to do.
    #[default]
    Idle,
    /// Resolving the target.
    Resolving,
    /// Building the plan.
    Planning,
    /// Plan ready, waiting for Start.
    Ready,
    /// Downloading.
    Running,
    /// Paused by the user.
    Paused,
    /// Run finished (possibly with failed items).
    Finished,
    /// Run aborted with this message.
    Failed(String),
}

impl Phase {
    /// `true` while a run is in progress (running or paused).
    pub fn is_active(&self) -> bool {
        matches!(self, Phase::Running | Phase::Paused)
    }

    /// Short label.
    pub fn label(&self) -> Cow<'static, str> {
        match self {
            Phase::Idle => t!("Idle"),
            Phase::Resolving => t!("Resolving"),
            Phase::Planning => t!("Planning"),
            Phase::Ready => t!("Ready"),
            Phase::Running => t!("Running"),
            Phase::Paused => t!("Paused"),
            Phase::Finished => t!("Finished"),
            Phase::Failed(_) => t!("Failed"),
        }
    }
}

/// State of one plan item during a run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemState {
    /// Status.
    pub status: ItemStatus,
    /// Views fetched (or skipped) so far.
    pub done_views: u32,
    /// Total views, once known.
    pub total_views: Option<u32>,
    /// Bytes written for this item.
    pub bytes: u64,
    /// Error message, when failed.
    pub error: Option<String>,
}

/// Status of one item.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ItemStatus {
    /// Not started.
    #[default]
    Pending,
    /// In progress.
    Fetching,
    /// Completed in this run.
    Done,
    /// Already complete from a previous run.
    Skipped,
    /// Failed.
    Failed,
}

impl ItemStatus {
    /// Short label.
    pub fn label(&self) -> Cow<'static, str> {
        match self {
            ItemStatus::Pending => t!("pending"),
            ItemStatus::Fetching => t!("fetching"),
            ItemStatus::Done => t!("done"),
            ItemStatus::Skipped => t!("skipped"),
            ItemStatus::Failed => t!("failed"),
        }
    }
}

/// Run counters.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    /// Items finished (done, skipped or failed).
    pub items_done: usize,
    /// Items in the run.
    pub items_total: usize,
    /// Views fetched or skipped.
    pub views_done: u64,
    /// Views fetched by this run, leaving out those already there.
    pub views_fetched: u64,
    /// Total views, refined as page lists arrive.
    pub views_total: Option<u64>,
    /// Bytes written.
    pub bytes: u64,
    /// When the run started.
    pub started_at: Option<Instant>,
    /// When the run finished.
    pub finished_at: Option<Instant>,
    /// Number of quota waits so far.
    pub quota_waits: u32,
    /// Current quota wait, if any: class, duration, when it started.
    pub quota_waiting: Option<(QuotaClass, Duration, Instant)>,
    /// Items that failed.
    pub failed_items: u32,
}

impl Progress {
    /// Elapsed time of the run.
    pub fn elapsed(&self) -> Duration {
        match (self.started_at, self.finished_at) {
            (Some(s), Some(f)) => f.duration_since(s),
            (Some(s), None) => s.elapsed(),
            _ => Duration::ZERO,
        }
    }

    /// Fraction done in `0.0..=1.0`, by views when known, else by items.
    pub fn fraction(&self) -> f64 {
        match self.views_total {
            Some(total) if total > 0 => (self.views_done as f64 / total as f64).min(1.0),
            _ if self.items_total > 0 => self.items_done as f64 / self.items_total as f64,
            _ => 0.0,
        }
    }

    /// Average download rate in bytes per second.
    pub fn rate(&self) -> f64 {
        let secs = self.elapsed().as_secs_f64();
        if secs <= 0.0 {
            0.0
        } else {
            self.bytes as f64 / secs
        }
    }

    /// Estimated remaining time, from the pace of the views fetched: those
    /// skipped take no time and say nothing about the others.
    pub fn eta(&self) -> Option<Duration> {
        let total = self.views_total?;
        if self.views_fetched == 0 || self.finished_at.is_some() {
            return None;
        }
        let remaining = total.saturating_sub(self.views_done);
        let per_view = self.elapsed().as_secs_f64() / self.views_fetched as f64;
        Some(Duration::from_secs_f64(per_view * remaining as f64))
    }

    /// The rate, the remaining time and the quota wait, in words.
    pub fn pace(&self) -> Vec<String> {
        let mut parts = vec![format::rate(self.rate())];
        if let Some(eta) = self.eta() {
            parts.push(t!("ETA %{time}", time = format::duration(eta)).into_owned());
        }
        if let Some((class, left)) = self.current_quota_wait() {
            parts.push(
                t!(
                    "quota %{class} %{time}",
                    class = format!("{class:?}"),
                    time = format::duration(left)
                )
                .into_owned(),
            );
        }
        parts
    }

    /// What the run did, in words.
    pub fn summary(&self) -> String {
        let mut s = t!(
            "%{items} items, %{views} views, %{size} in %{time}",
            items = self.items_done,
            views = self.views_done,
            size = format::bytes(self.bytes),
            time = format::duration(self.elapsed())
        )
        .into_owned();
        if self.failed_items > 0 {
            s.push_str(", ");
            s.push_str(&t!("%{count} failed", count = self.failed_items));
        }
        s
    }

    /// The quota wait still in progress, if any.
    pub fn current_quota_wait(&self) -> Option<(QuotaClass, Duration)> {
        let (class, wait, since) = self.quota_waiting?;
        let remaining = wait.checked_sub(since.elapsed())?;
        Some((class, remaining))
    }
}
