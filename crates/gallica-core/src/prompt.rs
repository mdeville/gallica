//! The questions front ends ask before an action.

use std::borrow::Cow;

use crate::messages::Action;
use rust_i18n::t;

/// A yes/no question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    /// Start a full resolution run.
    StartFullRes,
    /// Quit while a run is active.
    QuitRunning,
    /// Cancel the run.
    Cancel,
}

impl Confirm {
    /// The question.
    pub fn message(self) -> Cow<'static, str> {
        match self {
            Confirm::StartFullRes => t!(
                "The largest images are limited to 15 MB per minute by the BnF, about 10 pages.\nThe estimate in Details applies. Start anyway?"
            ),
            Confirm::QuitRunning => t!("A run is in progress. Quit and cancel it?"),
            Confirm::Cancel => t!("Cancel the run? Starting it again resumes it."),
        }
    }

    /// What to do when the answer is yes.
    pub fn action(self) -> Action {
        match self {
            Confirm::StartFullRes => Action::Start,
            Confirm::QuitRunning => Action::Quit,
            Confirm::Cancel => Action::Cancel,
        }
    }
}
