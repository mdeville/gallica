//! The eframe application: pumps engine events and draws the panels.

use std::sync::mpsc;

use gallica_core::engine::EventReceiver;
use gallica_core::{
    Action, App, Confirm, Engine, Event, ItemOutcome, LibraryAnswer, LogBuffer, LogLevel, Theme,
    lang,
};
use rust_i18n::t;

use crate::library;
use crate::state::GuiState;
use crate::{panels, queue, theme};

/// The application.
pub struct GuiApp {
    /// The core.
    pub core: App,
    /// The engine.
    pub engine: Engine,
    /// GUI-only state.
    pub gui: GuiState,
    /// What the log panel shows.
    pub log: LogBuffer,
    /// Events forwarded from the engine.
    events: mpsc::Receiver<Event>,
    /// Runtime handle for background tasks (file dialogs).
    pub handle: tokio::runtime::Handle,
}

impl GuiApp {
    /// Creates the application and starts forwarding engine events to the
    /// GUI thread, repainting on each.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        core: App,
        engine: Engine,
        mut rx: EventReceiver,
        handle: tokio::runtime::Handle,
        log: LogBuffer,
        target: Option<String>,
    ) -> GuiApp {
        let (tx, events) = mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        handle.spawn(async move {
            while let Some(event) = rx.recv().await {
                if tx.send(event).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        let mut app = GuiApp::with_events(core, engine, events, handle, log);
        app.gui.buffers.sync_from(&app.core.state);
        app.dress(&cc.egui_ctx);
        app.load_font(&cc.egui_ctx, lang::current());
        if let Some(t) = target {
            app.dispatch(Action::SetInput(t));
            app.dispatch(Action::Resolve);
            app.gui.buffers.target = app.core.state.target.input.clone();
        }
        app
    }

    /// The application, given the events of its engine.
    pub fn with_events(
        core: App,
        engine: Engine,
        events: mpsc::Receiver<Event>,
        handle: tokio::runtime::Handle,
        log: LogBuffer,
    ) -> GuiApp {
        GuiApp {
            core,
            engine,
            gui: GuiState {
                show_log: true,
                ..Default::default()
            },
            log,
            events,
            handle,
        }
    }

    /// Gives the application its font and its colours.
    pub fn dress(&mut self, ctx: &egui::Context) {
        self.gui.fonts.install(ctx);
        theme::install(ctx);
        ctx.set_theme(preference(self.core.state.settings.theme));
    }

    /// Changes the colours of the application; `None` is those of the
    /// system.
    pub fn set_theme(&mut self, ctx: &egui::Context, theme: Option<Theme>) {
        self.dispatch(Action::SetTheme(theme));
        ctx.set_theme(preference(theme));
    }

    /// Changes the language of the application; `None` is the one of the
    /// system.
    pub fn set_language(&mut self, code: Option<String>) {
        self.dispatch(Action::SetLanguage(code));
        let language = lang::apply(self.core.state.settings.language.as_deref());
        self.gui.language = Some(language);
    }

    /// Takes from the system the font `language` is written with, if it
    /// needs one.
    pub fn load_font(&mut self, ctx: &egui::Context, language: lang::Language) {
        if let Err(message) = self.gui.fonts.load(ctx, language) {
            self.core.log(LogLevel::Warn, message);
        }
    }

    /// Applies an action and executes the resulting commands.
    pub fn dispatch(&mut self, action: Action) {
        if matches!(action, Action::Start | Action::RetryFailed) {
            self.gui.thumbnails.clear();
        }
        for cmd in self.core.update(action) {
            self.engine.execute(cmd);
        }
    }

    /// Makes a URL or an ARK the target, and looks it up.
    pub fn set_target(&mut self, target: String) {
        self.gui.buffers.target.clone_from(&target);
        self.dispatch(Action::SetInput(target));
        self.dispatch(Action::Resolve);
    }

    /// Takes in what the engine reported since the last frame.
    pub fn pump_events(&mut self) {
        let mut resync = false;
        while let Ok(event) = self.events.try_recv() {
            if matches!(event, Event::JobLoaded { result: Ok(_), .. }) {
                resync = true;
            }
            if matches!(event, Event::JobLoaded { .. } | Event::Planned { .. }) {
                self.gui.selection.clear();
            }
            if let Event::ItemFinished {
                result: Ok(ItemOutcome::Done),
                ..
            } = event
            {
                library::downloaded(self);
            }
            let run_over = matches!(event, Event::RunFinished { .. });
            let scanned = matches!(event, Event::LibraryScanned { .. });
            let deleted = matches!(
                event,
                Event::LibraryAnswered {
                    result: Ok(LibraryAnswer::Deleted(_)),
                    ..
                }
            );
            for cmd in self.core.apply(event) {
                self.engine.execute(cmd);
            }
            if run_over {
                library::after_run(self);
            }
            if deleted {
                library::deleted(self);
            }
            if scanned {
                library::scanned(self);
            }
        }
        library::refresh(self);
        if resync {
            self.gui.buffers.sync_from(&self.core.state);
        }
        // The server may stop by itself.
        if self.gui.mcp.as_ref().is_some_and(|mcp| mcp.is_finished()) {
            self.gui.mcp = None;
        }
        if let Some(path) = self.gui.folder_picker.take() {
            self.gui.buffers.output_dir = path.display().to_string();
            self.dispatch(Action::SetOutputDir(path));
        }
        if let Some(path) = self.gui.job_picker.take() {
            self.dispatch(Action::OpenJob(path));
        }
    }

    /// Starts the MCP server on the address of the settings, for assistants
    /// on this machine. It works beside the application, on the same client,
    /// so that both count against the same quotas; the settings of now are
    /// the defaults of its tools.
    pub fn start_mcp(&mut self) {
        if self.gui.mcp.is_some() {
            return;
        }
        let settings = self.core.state.settings.clone();
        let addr = settings.mcp_listen();
        let server = gallica_mcp::Server::beside(
            settings,
            self.engine.client().clone(),
            self.handle.clone(),
        );
        let started = gallica_mcp::http::token(None).and_then(|token| {
            self.handle
                .block_on(gallica_mcp::http::start(server, addr, token, vec![]))
        });
        match started {
            Ok(running) => self.gui.mcp = Some(running),
            Err(e) => self.core.log(
                LogLevel::Error,
                t!("The MCP server did not start: %{error}", error = e),
            ),
        }
    }

    /// Stops the MCP server.
    pub fn stop_mcp(&mut self) {
        // Dropping it stops it.
        self.gui.mcp = None;
    }

    /// Draws the panels and the windows.
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.gui.thumbnails.poll(&ctx);
        panels::menu_bar(self, ui);
        if self.gui.library.open {
            library::library(self, ui);
        } else {
            panels::target_panel(self, ui);
            panels::side_panel(self, ui);
            panels::bottom_panel(self, ui);
            queue::queue_panel(self, ui);
        }
        panels::dialogs(self, &ctx);
        panels::search_window(self, &ctx);
    }

    /// Asks before quitting if a run is active, else quits.
    pub fn request_quit(&mut self) {
        if self.core.state.run.phase.is_active() {
            self.gui.confirm = Some(Confirm::QuitRunning);
        } else {
            self.dispatch(Action::Quit);
        }
    }
}

impl eframe::App for GuiApp {
    /// Engine events and window close requests; runs before [`Self::ui`],
    /// and also while the window is hidden.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump_events();
        if let Some(language) = self.gui.language.take() {
            self.load_font(ctx, language);
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                t!("Gallica downloader").into_owned(),
            ));
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.core.state.quit {
            if self.core.state.run.phase.is_active()
                && self.gui.confirm != Some(Confirm::QuitRunning)
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.gui.confirm = Some(Confirm::QuitRunning);
            } else {
                self.dispatch(Action::Quit);
            }
        }
    }

    /// The runtime stops right after: the settings must be on disk by then.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // One may be edited as the window closes.
        library::save_note(self);
        let handle = self.handle.clone();
        handle.block_on(self.engine.finish_saves());
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.draw(ui);

        if self.core.state.quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // Keep the progress line and ETA fresh during a run, and show log
        // lines from background tasks when idle. (Repainting from the log
        // output itself could re-enter egui, which logs too.)
        ctx.request_repaint_after(if self.core.state.run.phase.is_active() {
            std::time::Duration::from_millis(500)
        } else {
            std::time::Duration::from_secs(1)
        });
    }
}

/// Convenience for panels: log a line without going through the engine.
pub fn warn(app: &mut GuiApp, message: impl Into<String>) {
    app.core.log(LogLevel::Warn, message);
}

fn preference(theme: Option<Theme>) -> egui::ThemePreference {
    match theme {
        None => egui::ThemePreference::System,
        Some(Theme::Light) => egui::ThemePreference::Light,
        Some(Theme::Dark) => egui::ThemePreference::Dark,
    }
}
