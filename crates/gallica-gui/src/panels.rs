//! The panels, built with egui.

use std::path::PathBuf;
use std::sync::mpsc;

use egui::{Color32, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use gallica_core::{
    Action, Confirm, DocumentKind, ItemState, ItemStatus, LogLevel, Lookup, Phase, SearchPage,
    TargetStatus, VariantSpec, format, lang,
};
use rust_i18n::t;

use crate::app::{GuiApp, warn};
use crate::thumbs::{self, Thumbnail};

pub const GREEN: Color32 = Color32::from_rgb(0x3c, 0xb0, 0x43);
pub const YELLOW: Color32 = Color32::from_rgb(0xd9, 0xa4, 0x00);
pub const RED: Color32 = Color32::from_rgb(0xd3, 0x3c, 0x3c);
const BLUE: Color32 = Color32::from_rgb(0x3a, 0x7b, 0xd5);

/// File and Help menus.
pub fn menu_bar(app: &mut GuiApp, ui: &mut Ui) {
    egui::Panel::top("menu").show(ui, |ui| {
        egui::MenuBar::new().ui(ui, |ui| {
            let open = app.gui.library.open;
            for (library, label) in [(false, t!("Downloads")), (true, t!("Library"))] {
                if ui.selectable_label(open == library, label).clicked() {
                    crate::library::show(app, library);
                }
            }
            ui.separator();
            ui.menu_button(t!("File"), |ui| {
                if ui.button(t!("Search the catalogue…")).clicked() {
                    ui.close();
                    app.gui.search.show();
                }
                if ui.button(t!("Open job…")).clicked() {
                    ui.close();
                    pick_job(app);
                }
                ui.separator();
                match app.gui.mcp.as_ref().map(|mcp| mcp.url()) {
                    None => {
                        if ui
                            .button(t!("Start MCP server"))
                            .on_hover_text(t!(
                                "Lets AI assistants on this machine search and download through this application, on %{address}",
                                address = format!(
                                    "http://{}{}",
                                    app.core.state.settings.mcp_listen(),
                                    gallica_mcp::http::PATH
                                )
                            ))
                            .clicked()
                        {
                            ui.close();
                            app.start_mcp();
                        }
                    }
                    Some(url) => {
                        if ui.button(t!("Stop MCP server")).clicked() {
                            ui.close();
                            app.stop_mcp();
                        }
                        if ui.button(t!("Copy the MCP address")).on_hover_text(&url).clicked() {
                            ui.close();
                            ui.ctx().copy_text(url);
                        }
                    }
                }
                ui.separator();
                if let Some(path) = gallica_core::Settings::config_path() {
                    ui.label(
                        RichText::new(t!("Settings: %{file}", file = path.display()))
                            .small()
                            .weak(),
                    );
                }
                ui.separator();
                if ui.button(t!("Quit")).clicked() {
                    ui.close();
                    app.request_quit();
                }
            });
            ui.menu_button(t!("Language"), |ui| {
                let setting = app.core.state.settings.language.clone();
                let system = t!("System (%{name})", name = language_name(app, lang::system()));
                if ui.radio(setting.is_none(), system).clicked() {
                    ui.close();
                    app.set_language(None);
                }
                ui.separator();
                for language in lang::LANGUAGES {
                    let chosen = setting.as_deref() == Some(language.code);
                    if ui.radio(chosen, language_name(app, language)).clicked() {
                        ui.close();
                        app.set_language(Some(language.code.to_string()));
                    }
                }
            });
            ui.menu_button(t!("Help"), |ui| {
                if ui.button(t!("Keys and panels")).clicked() {
                    ui.close();
                    app.gui.show_about = true;
                }
                if ui.button(t!("BnF API quotas (web)")).clicked() {
                    ui.close();
                    ui.ctx().open_url(egui::OpenUrl::new_tab("https://api.bnf.fr/fr/conditions-dutilisation-et-quotas-des-api-gallica"));
                }
                if ui.button(t!("Gallica conditions of use (web)")).clicked() {
                    ui.close();
                    ui.ctx().open_url(egui::OpenUrl::new_tab(
                        "https://gallica.bnf.fr/html/und/conditions-dutilisation-des-contenus-de-gallica",
                    ));
                }
            });
            if let Some(mcp) = &app.gui.mcp {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let text = if mcp.authenticated() {
                        t!("MCP server: %{address}", address = mcp.url())
                    } else {
                        t!("MCP server: %{address}, no token", address = mcp.url())
                    };
                    ui.label(RichText::new(text).small()).on_hover_text(t!(
                        "AI assistants reach the tools of this application at this address. File > Stop MCP server ends it."
                    ));
                    ui.colored_label(GREEN, "●");
                });
            }
        });
    });
}

/// Target input and resolution status.
pub fn target_panel(app: &mut GuiApp, ui: &mut Ui) {
    egui::Panel::top("target").show(ui, |ui| {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(t!("Target"));
            let busy = app.core.state.run.phase.is_active();
            let response = ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(&mut app.gui.buffers.target)
                    .hint_text("https://gallica.bnf.fr/ark:/12148/… or bpt6k…")
                    .desired_width(ui.available_width() - 180.0),
            );
            let submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui
                .add_enabled(!busy, egui::Button::new(t!("Resolve")))
                .clicked()
                || submitted)
                && !app.gui.buffers.target.trim().is_empty()
            {
                let text = app.gui.buffers.target.trim().to_string();
                app.dispatch(Action::SetInput(text));
                app.dispatch(Action::Resolve);
            }
            if ui
                .button(t!("🔍 Search…"))
                .on_hover_text(t!(
                    "Find documents and periodicals in the catalogue of Gallica"
                ))
                .clicked()
            {
                app.gui.search.show();
            }
        });
        ui.horizontal(|ui| {
            let state = &app.core.state;
            match &state.target.status {
                TargetStatus::Idle => {
                    ui.label(
                        RichText::new(t!("Paste a Gallica URL or an ARK and press Enter.")).weak(),
                    );
                }
                TargetStatus::Resolving => {
                    ui.spinner();
                    ui.label(t!("Resolving…"));
                }
                TargetStatus::Resolved => {
                    if let Some(r) = &state.target.resolved {
                        ui.colored_label(GREEN, "✔");
                        ui.label(RichText::new(r.title().unwrap_or(&t!("(no title)"))).strong());
                        ui.label(RichText::new(r.summary()).weak());
                    }
                }
                TargetStatus::Failed(e) => {
                    ui.colored_label(RED, format!("✖ {e}"));
                }
            }
        });
        ui.add_space(4.0);
    });
}

/// Details and settings.
pub fn side_panel(app: &mut GuiApp, ui: &mut Ui) {
    egui::Panel::left("side")
        .resizable(true)
        .default_size(340.0)
        .min_size(280.0)
        .show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading(t!("Details"));
                details(app, ui);
                ui.add_space(8.0);
                ui.separator();
                ui.heading(t!("Settings"));
                settings(app, ui);
            });
        });
}

fn details(app: &GuiApp, ui: &mut Ui) {
    let state = &app.core.state;
    match &state.target.resolved {
        Some(r) => {
            ui.label(r.summary());
        }
        None => {
            ui.label(RichText::new(t!("No target resolved yet.")).weak());
            return;
        }
    }
    match (&state.plan, &state.run.phase) {
        (_, Phase::Planning) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t!("Building the plan…"));
            });
        }
        (Some(plan), _) => {
            let e = &plan.estimate;
            egui::Grid::new("estimate").num_columns(2).show(ui, |ui| {
                ui.label(t!("Items"));
                ui.label(format::count(e.items as u64));
                ui.end_row();
                ui.label(t!("Views"));
                ui.label(if e.views_known {
                    format::count(e.views)
                } else {
                    t!("about %{amount}", amount = format::count(e.views)).into_owned()
                });
                ui.end_row();
                ui.label(t!("Requests"));
                ui.label(format::count(
                    e.metadata_requests + e.image_requests + e.text_requests,
                ));
                ui.end_row();
                ui.label(t!("Size"));
                ui.label(t!("about %{amount}", amount = format::bytes(e.bytes_guess)));
                ui.end_row();
                ui.label(t!("Minimum time"));
                match e.minimum {
                    Some(d) if d.as_secs() > 0 => {
                        ui.colored_label(
                            YELLOW,
                            t!("%{time} (BnF quotas)", time = format::duration(d)),
                        );
                    }
                    _ => {
                        ui.label(RichText::new(t!("no per-minute quota for this variant")).weak());
                    }
                }
                ui.end_row();
            });
            ui.label(RichText::new(state.settings.variant.description()).weak());
        }
        (None, _) => {}
    }
}

fn settings(app: &mut GuiApp, ui: &mut Ui) {
    let busy = app.core.state.run.phase.is_active();
    ui.add_enabled_ui(!busy, |ui| {
        egui::Grid::new("settings")
            .num_columns(2)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                // Years
                ui.label(t!("Years"));
                let r = ui.add(
                    egui::TextEdit::singleline(&mut app.gui.buffers.years)
                        .hint_text(t!("all, 1921 or 1921-1925"))
                        .desired_width(160.0),
                );
                if r.lost_focus() {
                    match format::parse_years(&app.gui.buffers.years) {
                        Ok(years) => {
                            if years != app.core.state.settings.years {
                                app.dispatch(Action::SetYears(years));
                            }
                        }
                        Err(e) => warn(app, e),
                    }
                }
                ui.end_row();

                // Max issues
                ui.label(t!("Max issues"));
                let r = ui.add(
                    egui::TextEdit::singleline(&mut app.gui.buffers.max_issues)
                        .hint_text(t!("all"))
                        .desired_width(160.0),
                );
                if r.lost_focus() {
                    let text = app.gui.buffers.max_issues.trim();
                    let value = if text.is_empty() {
                        Ok(None)
                    } else {
                        text.parse::<usize>()
                            .map(Some)
                            .map_err(|_| t!("max issues must be a number").into_owned())
                    };
                    match value {
                        Ok(v) => {
                            if v != app.core.state.settings.max_issues {
                                app.dispatch(Action::SetMaxIssues(v));
                            }
                        }
                        Err(e) => warn(app, e),
                    }
                }
                ui.end_row();

                // Variant
                ui.label(t!("Images"));
                ui.vertical(|ui| {
                    let current = app.core.state.settings.variant;
                    let mut chosen = Ok(current);
                    for choice in VariantSpec::CHOICES {
                        ui.horizontal(|ui| {
                            if !matches!(choice, VariantSpec::Width(_)) {
                                if ui.radio(current == choice, choice.to_string()).clicked() {
                                    chosen = Ok(choice);
                                }
                                return;
                            }
                            let selected = matches!(current, VariantSpec::Width(_));
                            let clicked = ui.radio(selected, t!("width (px)")).clicked();
                            let field = ui.add(
                                egui::TextEdit::singleline(&mut app.gui.buffers.width)
                                    .desired_width(60.0),
                            );
                            if clicked || (selected && field.lost_focus()) {
                                chosen = app.gui.buffers.take_width(current);
                            }
                        });
                    }
                    match chosen {
                        Ok(variant) if variant != current => {
                            app.dispatch(Action::SetVariant(variant));
                        }
                        Ok(_) => {}
                        Err(e) => warn(app, e),
                    }
                    ui.label(
                        RichText::new(app.core.state.settings.variant.description())
                            .small()
                            .weak(),
                    );
                });
                ui.end_row();

                // Output dir
                ui.label(t!("Output"));
                ui.horizontal(|ui| {
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut app.gui.buffers.output_dir)
                            .desired_width(160.0),
                    );
                    if r.lost_focus() {
                        let text = app.gui.buffers.output_dir.trim().to_string();
                        if !text.is_empty()
                            && std::path::Path::new(&text)
                                != app.core.state.settings.output_dir.as_path()
                        {
                            app.dispatch(Action::SetOutputDir(PathBuf::from(text)));
                        }
                    }
                    if ui
                        .button("…")
                        .on_hover_text(t!("Choose a folder"))
                        .clicked()
                    {
                        pick_folder(app);
                    }
                });
                ui.end_row();

                // Flags
                ui.label(t!("Overwrite"));
                let mut overwrite = app.core.state.settings.overwrite;
                if ui
                    .checkbox(&mut overwrite, t!("replace existing files"))
                    .changed()
                {
                    app.dispatch(Action::SetOverwrite(overwrite));
                }
                ui.end_row();
                ui.label(t!("Save text"));
                let mut save_text = app.core.state.settings.save_text;
                if ui
                    .checkbox(&mut save_text, t!("also fetch the plain text (6/min)"))
                    .changed()
                {
                    app.dispatch(Action::SetSaveText(save_text));
                }
                ui.end_row();

                // Contact
                ui.label(t!("Contact"));
                let r = ui.add(
                    egui::TextEdit::singleline(&mut app.gui.buffers.contact)
                        .hint_text(t!("you@example.org (required)"))
                        .desired_width(160.0),
                );
                if r.lost_focus() {
                    let text = app.gui.buffers.contact.trim().to_string();
                    if Some(&text) != app.core.state.settings.contact.as_ref() {
                        app.dispatch(Action::SetContact(text));
                    }
                }
                ui.end_row();
            });
    });
    if !app.core.state.settings.has_contact() {
        ui.colored_label(
            RED,
            t!("A contact address is required: it is sent to Gallica with every request."),
        );
    }
}

/// Queue table and thumbnails of the selected item.
pub fn queue_panel(app: &mut GuiApp, ui: &mut Ui) {
    egui::CentralPanel::default().show(ui, |ui| {
        let Some(plan) = app.core.state.plan.clone() else {
            ui.heading(t!("Queue"));
            ui.label(RichText::new(t!("The plan appears here once a target is resolved.")).weak());
            return;
        };
        ui.heading(t!("Queue (%{count} items)", count = plan.items.len()));
        let table_height = ui.available_height() * 0.7;
        let row_height = 20.0;
        let mut clicked = None;
        let default = ItemState::default();
        egui::ScrollArea::horizontal()
            .id_salt("queue")
            .max_height(table_height)
            .show(ui, |ui| {
                // Otherwise clicks on the text select it and not the row.
                ui.style_mut().interaction.selectable_labels = false;
                TableBuilder::new(ui)
                    .striped(true)
                    .sense(egui::Sense::click())
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::exact(90.0))
                    .column(Column::exact(120.0))
                    .column(Column::exact(70.0))
                    .column(Column::exact(70.0))
                    .column(Column::remainder().at_least(120.0))
                    .header(row_height, |mut header| {
                        for h in [
                            t!("date"),
                            "ark".into(),
                            t!("views"),
                            t!("state"),
                            t!("progress"),
                        ] {
                            header.col(|ui| {
                                ui.strong(h);
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(row_height, plan.items.len(), |mut row| {
                            let i = row.index();
                            let item = &plan.items[i];
                            let st = app.core.state.run.items.get(i).unwrap_or(&default);
                            row.set_selected(app.gui.selected == Some(i));
                            let total = st.total_views.or(item.views);
                            row.col(|ui| {
                                ui.label(
                                    item.date
                                        .map(|d| d.to_string())
                                        .or_else(|| item.year.map(|y| y.to_string()))
                                        .unwrap_or_default(),
                                );
                            });
                            row.col(|ui| {
                                ui.label(item.ark.name());
                            });
                            row.col(|ui| {
                                ui.label(match total {
                                    Some(t) => format!("{}/{}", st.done_views, t),
                                    None => String::new(),
                                });
                            });
                            row.col(|ui| {
                                let color = match st.status {
                                    ItemStatus::Pending => ui.visuals().weak_text_color(),
                                    ItemStatus::Fetching => YELLOW,
                                    ItemStatus::Done => GREEN,
                                    ItemStatus::Skipped => BLUE,
                                    ItemStatus::Failed => RED,
                                };
                                ui.colored_label(color, st.status.label());
                            });
                            row.col(|ui| {
                                if let Some(t) = total.filter(|t| *t > 0) {
                                    ui.add(
                                        egui::ProgressBar::new(st.done_views as f32 / t as f32)
                                            .desired_width(ui.available_width().max(60.0)),
                                    );
                                }
                            });
                            if row.response().clicked() {
                                clicked = Some(i);
                            }
                        });
                    });
            });
        if let Some(i) = clicked {
            app.gui.selected = Some(i);
        }
        ui.separator();
        if let Some(i) = app.gui.selected
            && let (Some(item), Some(st)) = (plan.items.get(i), app.core.state.run.items.get(i))
        {
            ui.horizontal(|ui| {
                ui.strong(item.ark.name());
                ui.label(&item.label);
                if let Some(e) = &st.error {
                    ui.colored_label(RED, e);
                }
            });
            if matches!(st.status, ItemStatus::Done | ItemStatus::Skipped) {
                thumbnails(app, ui, &plan, i);
            }
        }
    });
}

fn thumbnails(app: &mut GuiApp, ui: &mut Ui, plan: &gallica_core::Plan, index: usize) {
    let Some(resolved) = &app.core.state.target.resolved else {
        return;
    };
    let item = &plan.items[index];
    let target_dir =
        gallica_core::layout::target_dir(&app.core.state.settings.output_dir, resolved);
    let dir = gallica_core::layout::item_dir(&target_dir, resolved, item);
    let variant = app.core.state.settings.image_variant();
    let total = app.core.state.run.items[index]
        .total_views
        .or(item.views)
        .unwrap_or(0)
        .min(40);
    let ctx = ui.ctx().clone();
    app.gui.thumbnails.poll(&ctx);
    egui::ScrollArea::horizontal()
        .id_salt("thumbs")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for view in 1..=total {
                    let path = dir.join(gallica_core::layout::view_file_name(&variant, view));
                    match app.gui.thumbnails.get(&ctx, &app.handle, &path) {
                        Thumbnail::Ready(texture) => {
                            ui.add(egui::Image::new(&texture).fit_to_exact_size(thumbs::SIZE))
                                .on_hover_text(format!("f{view}"));
                        }
                        Thumbnail::Loading => {
                            ui.add_sized(thumbs::SIZE, egui::Spinner::new());
                        }
                        Thumbnail::Missing => {}
                    }
                }
            });
        });
}

/// Progress, buttons and log.
pub fn bottom_panel(app: &mut GuiApp, ui: &mut Ui) {
    egui::Panel::bottom("bottom")
        .resizable(true)
        .default_size(200.0)
        .show(ui, |ui| {
            ui.add_space(4.0);
            progress(app, ui);
            ui.separator();
            ui.horizontal(|ui| {
                ui.heading(t!("Log"));
                ui.toggle_value(&mut app.gui.show_log, t!("show"));
                if ui.small_button(t!("clear")).clicked() {
                    app.log.clear();
                }
            });
            if app.gui.show_log {
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        // Same lines as the headless commands print.
                        for entry in app.log.snapshot() {
                            let color = match entry.level {
                                LogLevel::Trace | LogLevel::Debug => ui.visuals().weak_text_color(),
                                LogLevel::Info if entry.target.is_some() => {
                                    ui.visuals().weak_text_color()
                                }
                                LogLevel::Info => ui.visuals().text_color(),
                                LogLevel::Warn => YELLOW,
                                LogLevel::Error => RED,
                            };
                            ui.colored_label(color, entry.line());
                        }
                    });
            }
        });
}

fn progress(app: &mut GuiApp, ui: &mut Ui) {
    let state = &app.core.state;
    let p = &state.run.progress;
    let phase = state.run.phase.clone();
    let text = state.run.status_line("  ·  ");
    let fraction = p.fraction() as f32;
    let can_start = state.plan.is_some() && !phase.is_active() && phase != Phase::Planning;
    let has_failed = p.failed_items > 0;
    let full_res = state.settings.variant.is_full_resolution();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(can_start, egui::Button::new(t!("▶ Start")))
            .clicked()
        {
            if full_res {
                app.gui.confirm = Some(Confirm::StartFullRes);
            } else {
                app.dispatch(Action::Start);
            }
        }
        match phase {
            Phase::Running => {
                if ui.button(t!("⏸ Pause")).clicked() {
                    app.dispatch(Action::Pause);
                }
            }
            Phase::Paused => {
                if ui.button(t!("▶ Resume")).clicked() {
                    app.dispatch(Action::Resume);
                }
            }
            _ => {
                let _ = ui.add_enabled(false, egui::Button::new(t!("⏸ Pause")));
            }
        }
        if ui
            .add_enabled(phase.is_active(), egui::Button::new(t!("■ Cancel")))
            .clicked()
        {
            app.gui.confirm = Some(Confirm::Cancel);
        }
        if ui
            .add_enabled(
                has_failed && !phase.is_active(),
                egui::Button::new(t!("↻ Retry failed")),
            )
            .clicked()
        {
            app.dispatch(Action::RetryFailed);
        }
    });
    let bar = egui::ProgressBar::new(fraction).text(text);
    let bar = match app.core.state.run.phase {
        Phase::Running => bar.fill(GREEN),
        Phase::Paused => bar.fill(YELLOW),
        Phase::Failed(_) => bar.fill(RED),
        _ => bar,
    };
    ui.add(bar);
}

/// Confirmation and about windows.
pub fn dialogs(app: &mut GuiApp, ctx: &egui::Context) {
    if let Some(confirm) = app.gui.confirm {
        let mut answer: Option<bool> = None;
        egui::Window::new(t!("Confirm"))
            .id(egui::Id::unique("confirm"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.label(confirm.message());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(t!("Yes")).clicked() {
                        answer = Some(true);
                    }
                    if ui.button(t!("No")).clicked() {
                        answer = Some(false);
                    }
                });
            });
        if let Some(yes) = answer {
            app.gui.confirm = None;
            if yes {
                app.dispatch(confirm.action());
            }
        }
    }
    if app.gui.show_about {
        egui::Window::new(t!("Gallica downloader"))
            .id(egui::Id::unique("about"))
            .collapsible(false)
            .open(&mut app.gui.show_about)
            .show(ctx, |ui| {
                ui.label(t!("Paste a Gallica URL or ARK, check the plan and its cost in Details, adjust the settings, press Start."));
                ui.label(t!("Downloads go to <output>/<ark> - <title>/<year>/<date> <ark>/f0001.jpg with a metadata.json per issue."));
                ui.label(t!("Running the same target again resumes: finished issues are skipped without any request."));
                ui.label(t!("The BnF quotas are enforced by the client; IIIF images are limited to 15 MB per minute, and to half the master resolution."));
            });
    }
}

/// The search window: the form, then one page of results. A result becomes
/// the target.
pub fn search_window(app: &mut GuiApp, ctx: &egui::Context) {
    if !app.gui.search.open {
        return;
    }
    let mut open = true;
    // What the window asks for, done once it is drawn.
    let mut search = false;
    let mut turn = None;
    let mut take = None;
    egui::Window::new(t!("Search Gallica"))
        .id(egui::Id::unique("search"))
        .open(&mut open)
        .collapsible(false)
        .default_size([760.0, 480.0])
        .min_size([520.0, 320.0])
        .show(ctx, |ui| {
            let window = &mut app.gui.search;
            let mut submitted = false;
            egui::Grid::new("search form")
                .num_columns(2)
                .spacing([8.0, 6.0])
                .show(ui, |ui| {
                    let width = (ui.available_width() - 80.0).max(200.0);
                    let mut line = |ui: &mut Ui, label: &str, text: &mut String, hint: &str| {
                        ui.label(label);
                        let field = ui.add(
                            egui::TextEdit::singleline(text)
                                .hint_text(hint)
                                .desired_width(width),
                        );
                        submitted |=
                            field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.end_row();
                        field
                    };
                    let form = &mut window.form;
                    let first = line(
                        ui,
                        &t!("Words"),
                        &mut form.text,
                        &t!("anywhere: record and text"),
                    );
                    if std::mem::take(&mut window.focus) {
                        first.request_focus();
                    }
                    line(ui, &t!("Title"), &mut form.title, "");
                    line(ui, &t!("Author"), &mut form.author, "");
                    ui.label(t!("Kind"));
                    egui::ComboBox::from_id_salt("search kind")
                        .selected_text(form.kind.map_or(t!("any"), DocumentKind::label))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut form.kind, None, "any");
                            for kind in DocumentKind::ALL {
                                ui.selectable_value(&mut form.kind, Some(kind), kind.label());
                            }
                        });
                    ui.end_row();
                    line(ui, &t!("Years"), &mut form.years, &t!("1921 or 1921-1925"));
                });
            let state = &app.core.state.search;
            ui.horizontal(|ui| {
                let running = state.catalogue.is_running();
                search = ui
                    .add_enabled(!running, egui::Button::new(t!("Search")))
                    .clicked()
                    || (submitted && !running);
                match (&window.error, &state.catalogue) {
                    (Some(error), _) => {
                        ui.colored_label(RED, error);
                    }
                    (None, Lookup::Idle) => {
                        ui.label(RichText::new(t!("All the lines given must match.")).weak());
                    }
                    (None, Lookup::Running) => {
                        ui.spinner();
                        ui.label(t!("Searching…"));
                    }
                    (None, Lookup::Failed(failure)) => {
                        ui.colored_label(RED, format!("✖ {}", failure.message));
                    }
                    (None, Lookup::Done(page)) => match page.range() {
                        Some((first, last)) => {
                            ui.label(format!(
                                "{}",
                                t!(
                                    "%{count} results, %{first}–%{last}",
                                    count = format::count(page.total.into()),
                                    first = first,
                                    last = last
                                )
                            ));
                            let previous = state.previous_page();
                            let next = state.next_page();
                            if ui
                                .add_enabled(
                                    previous.is_some(),
                                    egui::Button::new(t!("◀ Previous")),
                                )
                                .clicked()
                            {
                                turn = previous;
                            }
                            if ui
                                .add_enabled(next.is_some(), egui::Button::new(t!("Next ▶")))
                                .clicked()
                            {
                                turn = next;
                            }
                        }
                        None => {
                            ui.colored_label(YELLOW, t!("No result"));
                        }
                    },
                }
            });
            ui.separator();
            if let Some(page) = state.catalogue.done().filter(|p| !p.hits.is_empty()) {
                let busy = app.core.state.run.phase.is_active();
                take = search_results(ui, page, busy);
            }
        });

    let window = &mut app.gui.search;
    window.open = open;
    if search {
        match window.form.request() {
            Ok(request) => {
                window.error = None;
                app.dispatch(Action::Search(request));
            }
            Err(message) => window.error = Some(message),
        }
    }
    if let Some(request) = turn {
        app.dispatch(Action::Search(request));
    }
    if let Some(target) = take {
        app.gui.search.open = false;
        app.gui.buffers.target = target.clone();
        app.dispatch(Action::SetInput(target));
        app.dispatch(Action::Resolve);
    }
}

/// The table of results. Returns the target of the one the user takes.
fn search_results(ui: &mut Ui, page: &SearchPage, busy: bool) -> Option<String> {
    let mut take = None;
    let row_height = 20.0;
    egui::ScrollArea::horizontal()
        .id_salt("search results")
        .show(ui, |ui| {
            ui.style_mut().interaction.selectable_labels = false;
            TableBuilder::new(ui)
                .striped(true)
                .sense(egui::Sense::click())
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::exact(44.0))
                .column(Column::exact(90.0))
                .column(Column::exact(90.0))
                .column(Column::exact(100.0))
                .column(Column::remainder().at_least(160.0).clip(true))
                .column(Column::exact(100.0))
                .header(row_height, |mut header| {
                    for h in [
                        "#".into(),
                        t!("date"),
                        t!("type"),
                        "ark".into(),
                        t!("title"),
                        "".into(),
                    ] {
                        header.col(|ui| {
                            ui.strong(h);
                        });
                    }
                })
                .body(|body| {
                    body.rows(row_height, page.hits.len(), |mut row| {
                        let i = row.index();
                        let hit = &page.hits[i];
                        let target = hit.target();
                        row.col(|ui| {
                            ui.label((page.start as usize + i).to_string());
                        });
                        row.col(|ui| {
                            ui.label(hit.date.as_deref().unwrap_or(""));
                        });
                        row.col(|ui| {
                            ui.label(hit.typedoc.as_deref().unwrap_or(""));
                        });
                        row.col(|ui| {
                            ui.label(hit.ark.as_ref().map_or("?", |ark| ark.name()));
                        });
                        row.col(|ui| {
                            let untitled = t!("(no title)");
                            let title = hit.title.as_deref().unwrap_or(&untitled);
                            let authors = hit.authors.join("; ");
                            let label = ui.label(title);
                            if !authors.is_empty() {
                                label.on_hover_text(authors);
                            }
                        });
                        let mut clicked = false;
                        row.col(|ui| {
                            clicked = ui
                                .add_enabled(
                                    target.is_some() && !busy,
                                    egui::Button::new(t!("Use as target")).small(),
                                )
                                .on_disabled_hover_text(if busy {
                                    t!("A run is in progress")
                                } else {
                                    t!("This result has no ARK")
                                })
                                .clicked();
                        });
                        if (clicked || row.response().double_clicked()) && !busy {
                            take = target;
                        }
                    });
                });
        });
    take
}

/// The name of a language for the menu. Its own, unless the font to write
/// it is missing.
fn language_name(app: &GuiApp, language: lang::Language) -> String {
    if language.sample().is_some() && !app.gui.fonts.has(language) {
        language.code.to_string()
    } else {
        language.name.to_string()
    }
}

fn pick_folder(app: &mut GuiApp) {
    let (tx, rx) = mpsc::channel();
    let start = app.core.state.settings.output_dir.clone();
    app.handle.spawn(async move {
        let picked = rfd::AsyncFileDialog::new()
            .set_directory(&start)
            .pick_folder()
            .await
            .map(|f| f.path().to_path_buf());
        let _ = tx.send(picked);
    });
    app.gui.folder_picker = Some(rx);
}

fn pick_job(app: &mut GuiApp) {
    let (tx, rx) = mpsc::channel();
    let start = app.core.state.settings.output_dir.clone();
    let filter = t!("job file").into_owned();
    app.handle.spawn(async move {
        let picked = rfd::AsyncFileDialog::new()
            .set_directory(&start)
            .add_filter(filter, &["json"])
            .pick_file()
            .await
            .map(|f| f.path().to_path_buf());
        let _ = tx.send(picked);
    });
    app.gui.job_picker = Some(rx);
}
