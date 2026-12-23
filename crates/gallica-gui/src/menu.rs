//! Entries that the context menus share.

use std::path::Path;
use std::process::{Command, Stdio};

use egui::Ui;
use gallica_core::LogLevel;
use gallica_core::gallica::Ark;
use rust_i18n::t;

/// The pages of documents on Gallica, and their ARKs.
pub fn links(ui: &mut Ui, arks: &[&Ark]) {
    if let [ark] = arks
        && ui.button(t!("Open on Gallica")).clicked()
    {
        let url = ark.gallica_url().to_string();
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
    if ui.button(t!("Copy the ARK")).clicked() {
        let names: Vec<_> = arks.iter().map(|ark| ark.name()).collect();
        ui.ctx().copy_text(names.join("\n"));
    }
}

/// Deletes files, which waits for the end of a run. Returns `true` when it is
/// chosen.
pub fn delete(ui: &mut Ui, label: &str, running: bool) -> bool {
    ui.add_enabled(!running, egui::Button::new(label))
        .on_disabled_hover_text(t!("A run is in progress"))
        .clicked()
}

/// Shows a folder in the file manager of the system.
pub fn open_folder(dir: &Path) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let started = Command::new(program)
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match started {
        // Waited for, as the system keeps a trace of it until then.
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => gallica_core::log::emit(
            LogLevel::Warn,
            &t!(
                "Could not open %{folder}: %{error}",
                folder = dir.display(),
                error = e
            ),
        ),
    }
}
