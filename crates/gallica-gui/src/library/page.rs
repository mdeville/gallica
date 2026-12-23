//! One page: its image, and beside it its text and what the user wrote.

use super::results::{all_collections, collection_field};
use super::*;

pub(super) fn page_view(app: &mut GuiApp, ui: &mut Ui, todo: &mut Vec<Todo>) {
    let GuiApp {
        core, gui, handle, ..
    } = app;
    let state = &core.state.library;
    let view = &mut gui.library;
    let Some(page) = view.page.clone() else {
        return;
    };
    let (ark, number) = &page;
    let asked = state.get(Topic::Page);
    let card = match asked.and_then(|a| a.answer.as_ref()) {
        Some(LibraryAnswer::Page(card)) if card.ark == ark.name() && card.view == *number => {
            Some(&**card)
        }
        _ => None,
    };
    let pages: &[PageHit] = match state
        .get(Topic::DocumentPages)
        .and_then(|a| a.answer.as_ref())
    {
        Some(LibraryAnswer::DocumentPages(pages))
            if pages.first().is_some_and(|p| p.ark == ark.name()) =>
        {
            pages
        }
        _ => &[],
    };
    let at = pages.iter().position(|p| p.view == Some(*number));
    let beside = |step: isize| at.and_then(|at| pages.get(at.checked_add_signed(step)?));
    let (previous, next) = (beside(-1), beside(1));
    let read = |hit: Option<&PageHit>| Some(Todo::Read(ark.clone(), hit?.view?));

    // The arrows move the cursor in a field that is edited, and a question
    // takes the keys.
    if gui.confirm.is_none() && ui.ctx().memory(|m| m.focused().is_none()) {
        let pressed = |key| ui.input(|i| i.key_pressed(key));
        if pressed(Key::ArrowLeft) || pressed(Key::PageUp) {
            todo.extend(read(previous));
        } else if pressed(Key::ArrowRight) || pressed(Key::PageDown) {
            todo.extend(read(next));
        } else if pressed(Key::Escape) {
            todo.push(Todo::Close);
        }
    }

    egui::Panel::top("page bar").show(ui, |ui| {
        ui.horizontal(|ui| {
            if ui.button(t!("⬅ Back")).clicked() {
                todo.push(Todo::Close);
            }
            ui.separator();
            let button = egui::Button::new(t!("◀ Previous"));
            if ui.add_enabled(previous.is_some(), button).clicked() {
                todo.extend(read(previous));
            }
            let button = egui::Button::new(t!("Next ▶"));
            if ui.add_enabled(next.is_some(), button).clicked() {
                todo.extend(read(next));
            }
            ui.label(match at {
                Some(at) => format!("{}/{}", at + 1, pages.len()),
                None => format!("f{number}"),
            });
            ui.separator();
            view.viewer.buttons(ui);
        });
    });
    egui::Panel::right("page card")
        .resizable(true)
        .default_size(330.0)
        .min_size(240.0)
        .show(ui, |ui| {
            match (card, asked.and_then(|a| a.failure.as_ref())) {
                (Some(card), _) => page_card(ui, view, &page, card, all_collections(state), todo),
                (None, Some(failure)) => {
                    ui.colored_label(RED, &failure.message);
                }
                (None, None) => {
                    ui.spinner();
                }
            }
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Color32::from_gray(40)))
        .show(ui, |ui| {
            let ctx = ui.ctx().clone();
            let path = |hit: Option<&PageHit>| Some(view.root.join(&hit?.path));
            let current =
                path(at.map(|at| &pages[at])).or_else(|| Some(view.root.join(&card?.path)));
            // So that turning the page does not wait.
            let beside = [path(next), path(previous)];
            match current.map(|path| view.images.get(&ctx, handle, &path)) {
                Some(Thumbnail::Ready(texture)) => {
                    view.viewer.show(ui, &texture);
                    for path in beside.into_iter().flatten() {
                        view.images.get(&ctx, handle, &path);
                    }
                }
                Some(Thumbnail::Missing) => {
                    ui.centered_and_justified(|ui| {
                        ui.colored_label(YELLOW, t!("This image cannot be read."));
                    });
                }
                _ => {
                    ui.centered_and_justified(|ui| ui.spinner());
                }
            }
        });
}

pub(super) fn page_card(
    ui: &mut Ui,
    view: &mut LibraryView,
    page: &(Ark, u32),
    card: &PageCard,
    collections: &[CollectionEntry],
    todo: &mut Vec<Todo>,
) {
    let selection = || {
        vec![PageSelection {
            ark: page.0.clone(),
            views: vec![page.1],
        }]
    };
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            let untitled = t!("(no title)");
            ui.heading(card.title.as_deref().unwrap_or(&untitled));
            let mut line = card.date.clone().unwrap_or_default();
            if let Some(label) = &card.label {
                line.push_str(&format!("  ·  {}", t!("p. %{page}", page = label)));
            }
            line.push_str(&format!("  ·  f{}", card.view));
            ui.label(line);
            ui.hyperlink_to(t!("Open on Gallica"), &card.url)
                .on_hover_text(&card.url);

            ui.add_space(8.0);
            ui.strong(t!("Tags"));
            if !card.tags.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for tag in &card.tags {
                        if removable(ui, tag) {
                            todo.push(Todo::Ask(LibraryRequest::Tag {
                                pages: selection(),
                                tags: vec![tag.clone()],
                                remove: true,
                            }));
                        }
                    }
                });
            }
            ui.horizontal(|ui| {
                let field = ui.add(
                    egui::TextEdit::singleline(&mut view.new_tag)
                        .hint_text(t!("new tag"))
                        .desired_width(140.0),
                );
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let typed = !view.new_tag.trim().is_empty();
                let button = ui.add_enabled(typed, egui::Button::new(t!("Tag it")));
                if (entered || button.clicked()) && typed {
                    todo.push(Todo::Ask(LibraryRequest::Tag {
                        pages: selection(),
                        tags: vec![std::mem::take(&mut view.new_tag)],
                        remove: false,
                    }));
                    // For the next one.
                    field.request_focus();
                }
            });

            ui.add_space(8.0);
            ui.strong(t!("Collections"));
            if !card.collections.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for name in &card.collections {
                        if removable(ui, name) {
                            todo.push(Todo::Ask(LibraryRequest::Collect {
                                collection: name.clone(),
                                pages: selection(),
                                remove: true,
                            }));
                        }
                    }
                });
            }
            ui.horizontal(|ui| {
                if let Some(name) = collection_field(ui, &mut view.add_to, collections) {
                    todo.push(Todo::Ask(LibraryRequest::Collect {
                        collection: name,
                        pages: selection(),
                        remove: false,
                    }));
                }
            });

            ui.add_space(8.0);
            ui.strong(t!("Note"));
            view.note.load(page, card.note.as_deref().unwrap_or(""));
            let field = ui.add(
                egui::TextEdit::multiline(&mut view.note.text)
                    .hint_text(t!("Saved when you leave the field"))
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
            if field.lost_focus() {
                todo.extend(view.note.save().map(Todo::Ask));
            }

            ui.add_space(8.0);
            ui.strong(t!("Text"));
            match &card.text {
                Some(text) => {
                    ui.add(egui::Label::new(text).wrap());
                }
                None => {
                    ui.label(
                        RichText::new(t!(
                            "No text: it was not saved, or could not be cut in pages."
                        ))
                        .weak(),
                    );
                }
            }
        });
}

/// A word with a button that removes it. Returns `true` when it is pressed.
pub(super) fn removable(ui: &mut Ui, text: &str) -> bool {
    ui.add(egui::Button::new(format!("{text} ✖")).small())
        .on_hover_text(t!("Remove"))
        .clicked()
}
