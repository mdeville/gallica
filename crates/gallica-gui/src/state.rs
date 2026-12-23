//! GUI-only state: text buffers, selection, dialogs.

use rust_i18n::t;
use std::path::PathBuf;
use std::sync::mpsc;

use gallica_core::{AppState, Confirm, SearchForm, VariantSpec, format};

use crate::library::LibraryView;
use crate::list::Selection;
use crate::thumbs::Thumbnails;

/// Width suggested for the `width:<px>` variant.
const DEFAULT_WIDTH: u32 = 1000;

/// Text buffers mirrored from the settings while they are edited.
#[derive(Debug, Default)]
pub struct Buffers {
    /// Target URL or ARK.
    pub target: String,
    /// Years, as `1921-1925` or empty.
    pub years: String,
    /// Max issues, as a number or empty.
    pub max_issues: String,
    /// Output directory.
    pub output_dir: String,
    /// Contact address.
    pub contact: String,
    /// Width for the `width:<px>` variant.
    pub width: String,
}

impl Buffers {
    /// Refreshes every buffer from the state (after settings changed outside
    /// the text fields, e.g. a loaded job).
    pub fn sync_from(&mut self, app: &AppState) {
        self.target = app.target.input.clone();
        self.years = app.settings.years.map(format::years).unwrap_or_default();
        self.max_issues = app
            .settings
            .max_issues
            .map(|n| n.to_string())
            .unwrap_or_default();
        self.output_dir = app.settings.output_dir.display().to_string();
        self.contact = app.settings.contact.clone().unwrap_or_default();
        if let VariantSpec::Width(w) = app.settings.variant {
            self.width = w.to_string();
        } else if self.width.is_empty() {
            self.width = DEFAULT_WIDTH.to_string();
        }
    }

    /// The variant for the width typed, or an error message and the field
    /// back to a valid value.
    pub fn take_width(&mut self, current: VariantSpec) -> Result<VariantSpec, String> {
        let text = self.width.trim().to_string();
        match text.parse::<u32>() {
            Ok(w) if w > 0 => Ok(VariantSpec::Width(w)),
            _ => {
                let width = match current {
                    VariantSpec::Width(w) => w,
                    _ => DEFAULT_WIDTH,
                };
                self.width = width.to_string();
                Err(t!("invalid width %{text}", text = format!("{text:?}")).into_owned())
            }
        }
    }
}

/// The search window. Its results are in the application state.
#[derive(Debug, Default)]
pub struct SearchWindow {
    /// The window is shown.
    pub open: bool,
    /// What is typed in the form.
    pub form: SearchForm,
    /// What is wrong with the form.
    pub error: Option<String>,
    /// The results selected, by their place in the page.
    pub selection: Selection<usize>,
    /// Put the keyboard in the first field: the window has just opened.
    pub focus: bool,
}

impl SearchWindow {
    /// Shows the window, ready to type.
    pub fn show(&mut self) {
        self.open = true;
        self.focus = true;
    }
}

/// All GUI-only state.
#[derive(Default)]
pub struct GuiState {
    /// Text buffers.
    pub buffers: Buffers,
    /// The rows of the queue selected.
    pub selection: Selection<gallica_core::ItemId>,
    /// Pending question.
    pub confirm: Option<Confirm>,
    /// About window shown.
    pub show_about: bool,
    /// The search window.
    pub search: SearchWindow,
    /// A language chosen in the menu, whose font is to load before the next
    /// frame.
    pub language: Option<gallica_core::Language>,
    /// The fonts of the system taken for the languages that need one.
    pub fonts: crate::fonts::Fonts,
    /// The MCP server, while it runs.
    pub mcp: Option<gallica_mcp::http::Running>,
    /// Log panel expanded.
    pub show_log: bool,
    /// Result channel of a folder picker in progress.
    pub folder_picker: Option<mpsc::Receiver<Option<PathBuf>>>,
    /// Result channel of a job file picker in progress.
    pub job_picker: Option<mpsc::Receiver<Option<PathBuf>>>,
    /// Small images of the pages, for all the views.
    pub thumbnails: Thumbnails,
    /// The library.
    pub library: LibraryView,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_is_read_or_restored() {
        let mut b = Buffers {
            width: " 1200 ".into(),
            ..Default::default()
        };
        assert_eq!(
            b.take_width(VariantSpec::HighRes),
            Ok(VariantSpec::Width(1200))
        );
        b.width.clear();
        assert!(b.take_width(VariantSpec::Width(800)).is_err());
        assert_eq!(b.width, "800");
        b.width = "0".into();
        assert!(b.take_width(VariantSpec::HighRes).is_err());
        assert_eq!(b.width, "1000");
    }
}
