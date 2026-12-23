//! The application core of the Gallica bulk downloader, shared by the
//! terminal UI, the desktop GUI and the headless commands.
//!
//! The core follows an Elm-like shape:
//!
//! - [`AppState`] is everything a front end needs to draw;
//! - [`Action`] is what the user can do, [`Event`] what the engine reports;
//! - [`App::update`] and [`App::apply`] are pure state transitions returning
//!   [`Command`]s;
//! - [`Engine`] executes commands against the Gallica SDK on a tokio runtime
//!   and sends events back through a channel.
//!
//! See `docs/SPEC.md` at the repository root.

// The translations of the messages of this crate, by their English text.
rust_i18n::i18n!("locales", fallback = "en");

pub mod app;
pub mod engine;
pub mod files;
pub mod format;
pub mod job;
pub mod lang;
pub mod layout;
pub mod library;
pub mod log;
pub mod messages;
pub mod plan;
pub mod prompt;
pub mod search;
pub mod settings;
pub mod state;

pub use app::App;
pub use engine::Engine;
pub use lang::Language;
pub use library::{
    LibraryAnswer, LibraryRequest, LibraryState, PageQuery, PageSelection, ScanProgress,
    ScanReport, Topic,
};
pub use log::{LogBuffer, LogEntry, LogLevel, Verbosity};
pub use messages::{Action, Command, Event, Failure, ItemOutcome, Present, RequestId};
pub use prompt::Confirm;
pub use search::{
    DocumentKind, Lookup, SearchForm, SearchHit, SearchPage, SearchRequest, Searches, TextMatches,
    TextSearchRequest,
};
pub use settings::{Settings, Theme, VariantSpec};
pub use state::{
    AppState, Estimate, ItemId, ItemState, ItemStatus, Phase, Plan, PlanItem, Progress, Resolved,
    Run, Target, TargetStatus,
};

/// Re-export of the SDK for front ends that need its types.
pub use gallica;
