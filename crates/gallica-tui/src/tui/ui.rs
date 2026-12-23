//! Drawing the six panels and the search window.

use std::borrow::Cow;

use gallica_core::{
    AppState, ItemState, ItemStatus, LogLevel, Lookup, Phase, PlanItem, SearchPage, TargetStatus,
    format,
};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, Gauge, Paragraph, Row, Table, TableState, Wrap,
};
use rust_i18n::t;
use unicode_width::UnicodeWidthStr;

use super::state::{Field, Focus, SearchRow, SettingsRow, UiState};

/// Draws the whole screen.
pub fn draw(frame: &mut Frame, ui: &mut UiState, app: &AppState) {
    let area = frame.area();
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(12),
            Constraint::Length(3),
            Constraint::Length(5),
            Constraint::Length(1),
        ])
        .split(area);
    draw_target(frame, rows[0], ui, app);

    let middle = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
        .split(rows[1]);
    let left = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(9)])
        .split(middle[0]);
    draw_details(frame, left[0], app);
    draw_settings(frame, left[1], ui, app);
    draw_queue(frame, middle[1], ui, app);
    draw_progress(frame, rows[2], app);
    draw_log(frame, rows[3], ui);
    draw_footer(frame, rows[4], ui, app);

    if ui.search.open {
        draw_search(frame, area, ui, app);
    }
    if let Some(confirm) = ui.confirm {
        draw_dialog(
            frame,
            area,
            &t!("Confirm"),
            &format!("{}\n\n{}", confirm.message(), t!("[y] yes   [n] no")),
        );
    }
    if ui.show_help {
        draw_dialog(frame, area, &t!("Keys"), &help());
    }
}

/// The keys and what they do, in two columns.
fn help() -> String {
    let keys = [
        ("Tab / Shift-Tab", t!("move between panels")),
        ("Enter", t!("Target: edit the URL or ARK (Enter resolves)")),
        ("", t!("Settings: edit / toggle / cycle the selected row")),
        ("↑ / ↓", t!("move in Settings, Queue and Log")),
        ("← / →", t!("Settings: previous / next image variant")),
        ("s", t!("start the run")),
        ("p", t!("pause / resume")),
        ("c", t!("cancel the run")),
        ("r", t!("retry failed items")),
        ("/", t!("search the catalogue of Gallica")),
        ("x", t!("Queue: leave out / take back the selected item")),
        ("", t!("Log: clear")),
        ("L", t!("next language")),
        ("?", t!("this help")),
        ("q", t!("quit")),
    ];
    let mut text = String::new();
    for (key, what) in keys {
        text.push_str(&crate::pad(key, 18));
        text.push_str(&what);
        text.push('\n');
    }
    text.push('\n');
    text.push_str(&t!("Any key closes this window."));
    text
}

fn block(title: &str, focused: bool) -> Block<'static> {
    let b = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {title} "));
    if focused {
        b.border_style(Style::default().fg(Color::Cyan))
    } else {
        b
    }
}

fn draw_target(frame: &mut Frame, area: Rect, ui: &UiState, app: &AppState) {
    let focused = ui.focus == Focus::Target;
    let editing = ui.edit.as_ref().filter(|e| e.field == Field::Target);
    let text = match editing {
        Some(e) => e.text.clone(),
        None => app.target.input.clone(),
    };
    let status: Span = match &app.target.status {
        TargetStatus::Idle if text.is_empty() => t!("Enter a Gallica URL or ARK").dim(),
        TargetStatus::Idle => t!("Enter to resolve").dim(),
        TargetStatus::Resolving => t!("resolving...").yellow(),
        TargetStatus::Resolved => match app.target.resolved.as_ref().and_then(|r| r.title()) {
            Some(title) => format!("✓ {title}").green(),
            None => format!("✓ {}", t!("resolved")).green(),
        },
        TargetStatus::Failed(e) => format!("✗ {e}").red(),
    };
    let inner_width = area.width.saturating_sub(2) as usize;
    let status_width = status.content.width() + 1;
    let field_width = inner_width.saturating_sub(status_width + 2).max(10);
    let shown: String = if editing.is_some() {
        text.clone()
    } else {
        text.chars().take(field_width).collect()
    };
    let line = Line::from(vec![
        "> ".into(),
        Span::raw(format!("{shown:<field_width$}")),
        " ".into(),
        status,
    ]);
    frame.render_widget(
        Paragraph::new(line).block(block(&t!("Target"), focused)),
        area,
    );
    if let Some(e) = editing {
        let x = area.x + 1 + 2 + e.cursor.min(field_width) as u16;
        frame.set_cursor_position((x.min(area.x + area.width - 2), area.y + 1));
    }
}

fn draw_details(frame: &mut Frame, area: Rect, app: &AppState) {
    let mut lines: Vec<Line> = Vec::new();
    match &app.target.resolved {
        Some(resolved) => {
            lines.push(Line::from(resolved.summary()));
        }
        None => lines.push(t!("No target resolved yet.").dim().into()),
    }
    match (&app.plan, &app.run.phase) {
        (_, Phase::Planning) => lines.push(t!("Building the plan...").yellow().into()),
        (Some(plan), _) => {
            let e = &plan.estimate;
            let views = format::count(e.views);
            lines.push(Line::from(t!(
                "Plan: %{items} items, %{views} views",
                items = e.items,
                views = if e.views_known {
                    views
                } else {
                    format!("~{views}")
                }
            )));
            lines.push(Line::from(t!(
                "%{requests} requests, ~%{size}",
                requests = format::count(e.metadata_requests + e.image_requests + e.text_requests),
                size = format::bytes(e.bytes_guess)
            )));
            match e.minimum {
                Some(d) if d.as_secs() > 0 => lines.push(
                    Line::from(t!(
                        "At least %{time} under the quotas",
                        time = format::duration(d)
                    ))
                    .yellow(),
                ),
                _ => lines.push(t!("No per-minute quota for this variant").dim().into()),
            }
            lines.push(Line::from(app.settings.variant.description()).dim());
        }
        (None, _) => {}
    }
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: true })
            .block(block(&t!("Details"), false)),
        area,
    );
}

fn draw_settings(frame: &mut Frame, area: Rect, ui: &UiState, app: &AppState) {
    let focused = ui.focus == Focus::Settings;
    let s = &app.settings;
    let mut lines: Vec<Line> = Vec::new();
    let labels = column(SettingsRow::ALL.iter().map(|row| row.label()), 11);
    for (i, row) in SettingsRow::ALL.iter().enumerate() {
        let editing = ui.edit.as_ref().filter(|e| {
            matches!(
                (e.field, row),
                (Field::Years, SettingsRow::Years)
                    | (Field::MaxIssues, SettingsRow::MaxIssues)
                    | (Field::OutputDir, SettingsRow::OutputDir)
                    | (Field::Contact, SettingsRow::Contact)
                    | (Field::Width, SettingsRow::Variant)
            )
        });
        let value = match editing {
            Some(e) if e.field == Field::Width => format!("width:{}_", e.text),
            Some(e) => format!("{}_", e.text),
            None => match row {
                SettingsRow::Years => s
                    .years
                    .map(format::years)
                    .unwrap_or_else(|| t!("all").into_owned()),
                SettingsRow::MaxIssues => s
                    .max_issues
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| t!("all").into_owned()),
                SettingsRow::Variant => format!("◂ {} ▸", s.variant),
                SettingsRow::OutputDir => s.output_dir.display().to_string(),
                SettingsRow::Overwrite => if s.overwrite { "[x]" } else { "[ ]" }.to_string(),
                SettingsRow::SaveText => if s.save_text { "[x]" } else { "[ ]" }.to_string(),
                SettingsRow::Contact => s
                    .contact
                    .clone()
                    .unwrap_or_else(|| t!("required").into_owned()),
            },
        };
        let selected = focused && ui.settings_row == i;
        let mut line = Line::from(vec![
            Span::raw(crate::pad(&row.label(), labels)).dim(),
            Span::raw(value),
        ]);
        if selected {
            line = line.style(Style::default().add_modifier(Modifier::REVERSED));
        }
        if *row == SettingsRow::Contact && !s.has_contact() {
            line = line.patch_style(Style::default().fg(Color::Red));
        }
        lines.push(line);
    }
    frame.render_widget(
        Paragraph::new(lines).block(block(&t!("Settings"), focused)),
        area,
    );
}

fn draw_queue(frame: &mut Frame, area: Rect, ui: &mut UiState, app: &AppState) {
    let focused = ui.focus == Focus::Queue;
    let Some(plan) = &app.plan else {
        frame.render_widget(
            Paragraph::new(t!("The plan appears here once a target is resolved.").dim())
                .wrap(Wrap { trim: true })
                .block(block(&t!("Queue"), focused)),
            area,
        );
        return;
    };
    if ui.table.selected().is_none() && !plan.items.is_empty() {
        ui.table.select(Some(0));
    }
    let error = ui
        .table
        .selected()
        .and_then(|i| app.run.items.get(i))
        .and_then(|it| it.error.as_deref());
    let (table_area, error_area) = match error {
        Some(_) => {
            let split = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(3), Constraint::Length(2)])
                .split(area);
            (split[0], Some(split[1]))
        }
        None => (area, None),
    };

    // A plan can hold tens of thousands of items: only the rows in view are
    // built. The borders and the header take three lines.
    let height = usize::from(table_area.height.saturating_sub(3)).max(1);
    let first = first_row(
        ui.table.offset(),
        ui.table.selected(),
        height,
        plan.items.len(),
    );
    *ui.table.offset_mut() = first;
    let rows = plan
        .items
        .iter()
        .enumerate()
        .skip(first)
        .take(height)
        .map(|(i, item)| queue_row(item, app.run.items.get(i), app.status_label(item)));
    let header = Row::new(vec![
        t!("date"),
        "ark".into(),
        t!("views"),
        t!("state"),
        "".into(),
    ])
    .style(Style::default().add_modifier(Modifier::BOLD));
    let widths = [
        Constraint::Length(10),
        Constraint::Length(14),
        Constraint::Length(9),
        Constraint::Length(8),
        Constraint::Length(BAR_WIDTH as u16),
    ];
    let title = t!("Queue (%{count} items)", count = plan.items.len());
    let table = Table::new(rows, widths)
        .header(header)
        .block(block(&title, focused))
        .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("▶ ");
    let mut in_view =
        TableState::default().with_selected(ui.table.selected().map(|i| i.saturating_sub(first)));
    frame.render_stateful_widget(table, table_area, &mut in_view);
    if let (Some(area), Some(e)) = (error_area, error) {
        frame.render_widget(Paragraph::new(e).red().wrap(Wrap { trim: true }), area);
    }
}

/// Width of the progress bar of a queue row.
const BAR_WIDTH: usize = 10;

/// The first row to show so that the selected one is in view, moving as
/// little as possible.
fn first_row(current: usize, selected: Option<usize>, height: usize, len: usize) -> usize {
    let first = match selected {
        Some(i) if i < current => i,
        Some(i) if i >= current + height => i + 1 - height,
        _ => current,
    };
    first.min(len.saturating_sub(height))
}

fn queue_row<'a>(
    item: &'a PlanItem,
    state: Option<&ItemState>,
    status: Cow<'static, str>,
) -> Row<'a> {
    let default = ItemState::default();
    let st = state.unwrap_or(&default);
    let date = item
        .date
        .map(|d| d.to_string())
        .or_else(|| item.year.map(|y| y.to_string()))
        .unwrap_or_default();
    let total = st.total_views.or(item.views);
    let views = total
        .map(|t| format!("{}/{t}", st.done_views))
        .unwrap_or_default();
    let bar = match total {
        Some(t) if t > 0 => {
            let filled = (st.done_views as usize * BAR_WIDTH / t as usize).min(BAR_WIDTH);
            format!("{}{}", "▇".repeat(filled), "░".repeat(BAR_WIDTH - filled))
        }
        _ => String::new(),
    };
    let status_style = match st.status {
        ItemStatus::Pending => Style::default().dim(),
        ItemStatus::Fetching => Style::default().fg(Color::Yellow),
        ItemStatus::Done => Style::default().fg(Color::Green),
        ItemStatus::Skipped => Style::default().fg(Color::Blue),
        ItemStatus::Failed => Style::default().fg(Color::Red),
    };
    Row::new(vec![
        Cell::from(date),
        Cell::from(item.ark.name()),
        Cell::from(views),
        Cell::from(Span::styled(status, status_style)),
        Cell::from(bar),
    ])
}

fn draw_progress(frame: &mut Frame, area: Rect, app: &AppState) {
    let phase = &app.run.phase;
    let color = match phase {
        Phase::Running => Color::Green,
        Phase::Paused => Color::Yellow,
        Phase::Failed(_) => Color::Red,
        _ => Color::Blue,
    };
    let gauge = Gauge::default()
        .block(block(&t!("Progress"), false))
        .gauge_style(Style::default().fg(color).bg(Color::DarkGray))
        .ratio(app.run.progress.fraction().clamp(0.0, 1.0))
        .label(app.run.status_line("  "));
    frame.render_widget(gauge, area);
}

fn draw_log(frame: &mut Frame, area: Rect, ui: &UiState) {
    let focused = ui.focus == Focus::Log;
    let height = area.height.saturating_sub(2) as usize;
    let total = ui.log.len();
    let end = total.saturating_sub(ui.log_scroll);
    let start = end.saturating_sub(height);
    let lines: Vec<Line> = ui
        .log
        .iter()
        .skip(start)
        .take(end - start)
        .map(|entry| {
            let time = format::clock(entry.at);
            // Same layout as the headless commands' lines: level, then text.
            let label = format!("{:<5}", entry.level.label());
            let level = match entry.level {
                LogLevel::Trace | LogLevel::Debug => Span::raw(label).dark_gray(),
                LogLevel::Info => Span::raw(label).dim(),
                LogLevel::Warn => Span::raw(label).yellow(),
                LogLevel::Error => Span::raw(label).red(),
            };
            let text = Span::raw(entry.text());
            Line::from(vec![
                Span::raw(format!("{time} ")).dim(),
                level,
                Span::raw(" "),
                if entry.target.is_some() {
                    text.dim()
                } else {
                    text
                },
            ])
        })
        .collect();
    let title = if ui.log_scroll > 0 {
        format!("{} (↑{})", t!("Log"), ui.log_scroll)
    } else {
        t!("Log").into_owned()
    };
    frame.render_widget(Paragraph::new(lines).block(block(&title, focused)), area);
}

fn draw_footer(frame: &mut Frame, area: Rect, ui: &UiState, app: &AppState) {
    let keys = if ui.search.open {
        t!("Search · Esc back to the download")
    } else if ui.edit.is_some() {
        t!("Enter apply · Esc cancel · Ctrl-U clear")
    } else {
        match (ui.focus, &app.run.phase) {
            (_, Phase::Running) => t!("p pause · c cancel · Tab focus · ? help · q quit"),
            (_, Phase::Paused) => t!("p resume · c cancel · Tab focus · ? help · q quit"),
            (Focus::Target, _) => {
                t!("Enter edit target · / search · Tab focus · s start · ? help · q quit")
            }
            (Focus::Settings, _) => {
                t!("↑↓ row · Enter edit/toggle · ←→ variant · s start · ? help · q quit")
            }
            (Focus::Queue, _) => {
                t!("↑↓ select · x leave out · r retry failed · s start · ? help · q quit")
            }
            (Focus::Log, _) => t!("↑↓ scroll · x clear · s start · ? help · q quit"),
        }
    };
    frame.render_widget(Paragraph::new(Line::from(keys).dim()), area);
}

/// The search window, over the panels: the form, then one page of results.
fn draw_search(frame: &mut Frame, area: Rect, ui: &mut UiState, app: &AppState) {
    let popup = Rect {
        x: area.x + area.width.min(4) / 2,
        y: area.y + area.height.min(2) / 2,
        width: area.width.saturating_sub(4),
        height: area.height.saturating_sub(2),
    };
    if popup.width < 20 || popup.height < 10 {
        return;
    }
    frame.render_widget(Clear, popup);
    let title = t!("Search Gallica");
    let frame_block = block(&title, true);
    let inner = frame_block.inner(popup);
    frame.render_widget(frame_block, popup);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(SearchRow::ALL.len() as u16),
            Constraint::Length(1),
            Constraint::Min(2),
            Constraint::Length(1),
        ])
        .split(inner);
    let search = &mut ui.search;

    // The form.
    let label_width = column(SearchRow::ALL.iter().map(|row| row.label()), 8);
    let lines: Vec<Line> = SearchRow::ALL
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let selected = !search.in_results && i == search.row;
            let value: Span = match (search.edit(*row), search.kind) {
                (Some(edit), _) => Span::raw(edit.text.clone()),
                (None, Some(kind)) => Span::raw(format!("◀ {} ▶", kind.label())),
                (None, None) => format!("◀ {} ▶", t!("any")).dim(),
            };
            let marker = if selected { "> " } else { "  " };
            let label = format!("{marker}{}", crate::pad(&row.label(), label_width));
            let label = if selected { label.cyan() } else { label.into() };
            Line::from(vec![label, value])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), rows[0]);
    if !search.in_results
        && let Some(edit) = search.edit(search.row())
    {
        let x = rows[0].x + 2 + label_width as u16 + edit.cursor as u16;
        let y = rows[0].y + search.row as u16;
        frame.set_cursor_position((x.min(rows[0].x + rows[0].width.saturating_sub(1)), y));
    }

    // What happened to the latest search.
    let page = app.search.catalogue.done();
    let status: Line = match (&search.error, &app.search.catalogue) {
        (Some(error), _) => error.clone().red().into(),
        (None, Lookup::Idle) => t!("Enter searches. All the lines given must match.")
            .dim()
            .into(),
        (None, Lookup::Running) => t!("searching...").yellow().into(),
        (None, Lookup::Failed(failure)) => format!("✗ {}", failure.message).red().into(),
        (None, Lookup::Done(page)) => match page.range() {
            Some((first, last)) => t!(
                "%{count} results, %{first}–%{last}",
                count = format::count(page.total.into()),
                first = first,
                last = last
            )
            .green()
            .into(),
            None => t!("No result").yellow().into(),
        },
    };
    frame.render_widget(Paragraph::new(status), rows[1]);

    // The results.
    if let Some(page) = page.filter(|page| !page.hits.is_empty()) {
        draw_results(frame, rows[2], search, page);
    }

    let keys = if search.in_results && page.is_some_and(|p| !p.hits.is_empty()) {
        t!("↑↓ select · Enter take as target · ←→ page · Tab form · Esc close")
    } else {
        t!("↑↓ line · Enter search · ←→ kind · Tab results · Esc close")
    };
    frame.render_widget(Paragraph::new(Line::from(keys).dim()), rows[3]);
}

fn draw_results(
    frame: &mut Frame,
    area: Rect,
    search: &mut super::state::SearchUi,
    page: &SearchPage,
) {
    let selected = search
        .table
        .selected()
        .unwrap_or(0)
        .min(page.hits.len() - 1);
    search.table.select(Some(selected));
    let rows = page.hits.iter().enumerate().map(|(i, hit)| {
        Row::new(vec![
            Cell::from(format!("{:>5}", page.start as usize + i)),
            Cell::from(hit.ark.as_ref().map_or("?", |ark| ark.name()).to_string()),
            Cell::from(hit.date.clone().unwrap_or_default()),
            Cell::from(hit.typedoc.clone().unwrap_or_default()),
            Cell::from(hit.title.clone().unwrap_or_else(|| "?".into())),
        ])
    });
    let header = Row::new(vec![
        "    #".into(),
        "ark".into(),
        t!("date"),
        t!("type"),
        t!("title"),
    ])
    .style(Style::default().add_modifier(Modifier::BOLD));
    let widths = [
        Constraint::Length(5),
        Constraint::Length(13),
        Constraint::Length(10),
        Constraint::Length(12),
        Constraint::Min(10),
    ];
    let mut table = Table::new(rows, widths).header(header);
    if search.in_results {
        table = table
            .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED))
            .highlight_symbol("▶ ");
    } else {
        table = table.highlight_symbol("  ");
    }
    frame.render_stateful_widget(table, area, &mut search.table);
}

/// The width of a column of labels: the widest one and a blank, `least`
/// at least.
fn column<'a>(labels: impl Iterator<Item = std::borrow::Cow<'a, str>>, least: usize) -> usize {
    labels
        .map(|label| label.width() + 1)
        .max()
        .unwrap_or(0)
        .max(least)
}

fn draw_dialog(frame: &mut Frame, area: Rect, title: &str, text: &str) {
    let lines: Vec<&str> = text.lines().collect();
    let width = (lines.iter().map(|l| l.width()).max().unwrap_or(20) as u16 + 4).min(area.width);
    let height = (lines.len() as u16 + 2).min(area.height);
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .block(block(title, true)),
        popup,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use gallica_core::gallica::document::Date;
    use gallica_core::gallica::{Ark, QuotaClass};
    use gallica_core::{
        Confirm, DocumentKind, Estimate, Plan, Resolved, Run, SearchHit, Settings, Target,
    };
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn sample_state() -> AppState {
        let items: Vec<PlanItem> = (0..3)
            .map(|i| PlanItem {
                id: i,
                ark: Ark::new(format!("bpt6k96126{i}c")).unwrap(),
                date: Date::from_day_of_year(1921, 307 + 7 * i as u16),
                year: Some(1921),
                label: String::new(),
                views: None,
            })
            .collect();
        let mut run = Run {
            phase: Phase::Running,
            items: vec![ItemState::default(); 3],
            ..Default::default()
        };
        run.items[0] = ItemState {
            status: ItemStatus::Done,
            done_views: 8,
            total_views: Some(8),
            bytes: 800,
            error: None,
        };
        run.items[1] = ItemState {
            status: ItemStatus::Failed,
            done_views: 2,
            total_views: Some(8),
            bytes: 200,
            error: Some("boom".into()),
        };
        run.progress.items_total = 3;
        run.progress.items_done = 2;
        run.progress.views_total = Some(24);
        run.progress.views_done = 10;
        run.progress.bytes = 1000;
        run.progress.started_at = Some(std::time::Instant::now());
        AppState {
            target: Target {
                input: "https://gallica.bnf.fr/ark:/12148/cb327110547/".into(),
                status: TargetStatus::Resolved,
                resolved: Some(Resolved::Periodical {
                    ark: Ark::new("cb327110547").unwrap(),
                    title: Some("Les Belles images".into()),
                    years: vec![1905, 1936],
                    total_issues: Some(1186),
                }),
            },
            settings: Settings {
                contact: Some("me@example.org".into()),
                years: Some((1921, 1921)),
                ..Settings::default()
            },
            plan: Some(std::sync::Arc::new(Plan {
                items,
                estimate: Estimate {
                    items: 3,
                    views: 24,
                    views_known: false,
                    metadata_requests: 7,
                    image_requests: 24,
                    image_class: QuotaClass::Preview,
                    text_requests: 0,
                    minimum: None,
                    bytes_guess: 7_200_000,
                },
            })),
            run,
            ..Default::default()
        }
    }

    fn render(width: u16, height: u16, ui: &mut UiState, app: &AppState) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, ui, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn renders_all_panels() {
        let app = sample_state();
        let mut ui = UiState {
            focus: Focus::Queue,
            log: vec![
                gallica_core::LogEntry::new(LogLevel::Warn, "quota: waiting 12s"),
                gallica_core::LogEntry {
                    target: Some("gallica::client".into()),
                    ..gallica_core::LogEntry::new(LogLevel::Debug, "GET attempt=1")
                },
            ],
            ..Default::default()
        };
        ui.table.select(Some(1));
        let text = render(100, 32, &mut ui, &app);
        for needle in [
            "Target",
            "Details",
            "Settings",
            "Queue (3 items)",
            "Progress",
            "Log",
            "Les Belles images",
            "Periodical, 1905–1936, 1186 issues",
            "Plan: 3 items, ~24 views",
            "bpt6k961261c",
            "failed",
            "done",
            "boom",
            "Running",
            "10/24 views",
            "warn  quota: waiting 12s",
            "debug gallica::client: GET attempt=1",
            "me@example.org",
            "1921",
            "highres",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
        }
    }

    #[test]
    fn renders_dialogs_and_small_terminal() {
        let app = sample_state();
        let mut ui = UiState {
            show_help: true,
            ..Default::default()
        };
        let text = render(80, 24, &mut ui, &app);
        assert!(text.contains("move between panels"), "{text}");
        ui.show_help = false;
        ui.confirm = Some(Confirm::Cancel);
        let text = render(80, 24, &mut ui, &app);
        assert!(text.contains("Cancel the run"), "{text}");
        // Does not panic on a tiny terminal.
        let _ = render(20, 8, &mut ui, &app);
    }

    #[test]
    fn renders_empty_state_with_edit() {
        let app = AppState::default();
        let mut ui = UiState {
            edit: Some(super::super::state::Edit::new(Field::Target, "cb3".into())),
            ..Default::default()
        };
        let text = render(80, 24, &mut ui, &app);
        assert!(text.contains("> cb3"), "{text}");
        assert!(text.contains("No target resolved yet"), "{text}");
        assert!(text.contains("required"), "{text}");
    }

    /// Nothing that depends on the time: no log, and no run in progress.
    #[test]
    fn looks_the_same() {
        let mut app = sample_state();
        app.run.phase = Phase::Ready;
        app.run.progress.started_at = None;
        app.settings.output_dir = "/data/Gallica".into();
        let mut ui = UiState {
            focus: Focus::Queue,
            ..Default::default()
        };
        ui.table.select(Some(1));
        insta::assert_snapshot!(render(100, 30, &mut ui, &app));
    }

    fn found() -> SearchPage {
        let hit = |ark: &str, title: &str, date: &str| SearchHit {
            ark: Some(Ark::new(ark).unwrap()),
            title: Some(title.into()),
            date: Some(date.into()),
            typedoc: Some("fascicule".into()),
            ..SearchHit::default()
        };
        SearchPage {
            cql: String::new(),
            total: 557,
            start: 21,
            next: Some(23),
            hits: vec![
                hit("cb34447474s", "Figaro (Paris. 1838)", "1838-1839"),
                hit("cb34355551z", "Le Figaro (Paris. 1854)", "1854"),
            ],
            diagnostics: vec![],
        }
    }

    #[test]
    fn renders_the_search_window() {
        let mut app = sample_state();
        let mut ui = UiState::default();
        ui.search.open = true;
        for c in "figaro".chars() {
            ui.search.title.insert(c);
        }
        ui.search.kind = Some(DocumentKind::Periodical);
        let text = render(80, 24, &mut ui, &app);
        for needle in [
            "Search Gallica",
            "> Words",
            "Title   figaro",
            "◀ periodical ▶",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
        }
        assert!(text.contains("Enter searches"), "{text}");

        app.search.catalogue = Lookup::Running;
        assert!(render(80, 24, &mut ui, &app).contains("searching..."));

        app.search.catalogue = Lookup::Done(found());
        ui.search.in_results = true;
        ui.search.table.select(Some(1));
        let text = render(80, 24, &mut ui, &app);
        for needle in [
            "557 results, 21–22",
            "   21 cb34447474s",
            "▶    22 cb34355551z   1854       fascicule    Le Figaro (Paris. 1854)",
            "Enter take as target",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
        }

        app.search.catalogue = Lookup::Failed(gallica_core::Failure {
            message: "HTTP 500".into(),
            blocked: false,
        });
        assert!(render(80, 24, &mut ui, &app).contains("✗ HTTP 500"));
        ui.search.error = Some("unknown years".into());
        assert!(render(80, 24, &mut ui, &app).contains("unknown years"));
        // Does not panic where it does not fit.
        let _ = render(20, 8, &mut ui, &app);
        let _ = render(30, 12, &mut ui, &app);
    }

    #[test]
    fn scrolls_to_the_selected_row() {
        assert_eq!(first_row(0, Some(3), 10, 100), 0);
        assert_eq!(first_row(0, Some(10), 10, 100), 1);
        assert_eq!(first_row(50, Some(20), 10, 100), 20);
        assert_eq!(first_row(50, Some(55), 10, 100), 50);
        assert_eq!(first_row(95, None, 10, 100), 90);
        assert_eq!(first_row(5, Some(2), 10, 3), 0);

        let mut app = sample_state();
        let mut plan = Plan::clone(app.plan.as_ref().unwrap());
        plan.items = (0..1000)
            .map(|i| PlanItem {
                ark: Ark::new(format!("bpt6k{i:06}")).unwrap(),
                ..plan.items[0].clone()
            })
            .collect();
        app.plan = Some(std::sync::Arc::new(plan));
        let mut ui = UiState::default();
        ui.table.select(Some(999));
        let text = render(100, 32, &mut ui, &app);
        assert!(text.contains("▶ "), "{text}");
        assert!(text.contains("bpt6k000999"), "{text}");
        assert!(!text.contains("bpt6k000900"), "{text}");
    }
}
