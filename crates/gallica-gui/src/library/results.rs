//! The search, and pages as small images: those found or of a collection.

use std::path::Path;

use super::*;

pub(super) fn search_tab(app: &mut GuiApp, ui: &mut Ui, todo: &mut Vec<Todo>) {
    let GuiApp {
        core, gui, handle, ..
    } = app;
    let state = &core.state.library;
    let view = &mut gui.library;
    let gallery = Gallery {
        thumbnails: &mut gui.thumbnails,
        handle,
    };
    let collections = all_collections(state);
    egui::Panel::top("library search").show(ui, |ui| {
        ui.add_space(4.0);
        let mut submitted = false;
        // Returns whether Enter was pressed in it.
        let field = |ui: &mut Ui, text: &mut String, hint: &str, width: f32| {
            let field = ui.add(
                egui::TextEdit::singleline(text)
                    .hint_text(hint)
                    .desired_width(width),
            );
            field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
        };
        let form = &mut view.form;
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 120.0).max(200.0);
            submitted |= field(
                ui,
                &mut form.words,
                &t!("Words of the text of the pages"),
                width,
            );
            submitted |= ui.button(t!("Search")).clicked();
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("Title"));
            submitted |= field(ui, &mut form.within, &t!("words or ARK"), 180.0);
            ui.label(t!("Years"));
            submitted |= field(ui, &mut form.years, &t!("1921 or 1921-1925"), 150.0);
            ui.label(t!("Tag"));
            submitted |= field(ui, &mut form.tag, &t!("one tag"), 120.0);
            ui.label(t!("Collection"));
            egui::ComboBox::from_id_salt("collection filter")
                .selected_text(form.collection.clone().unwrap_or_else(|| t!("any").into()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut form.collection, None, t!("any"));
                    for collection in collections {
                        let name = Some(collection.name.clone());
                        ui.selectable_value(&mut form.collection, name, &collection.name);
                    }
                });
        });
        if submitted {
            match form.query() {
                Ok(query) => {
                    form.error = None;
                    todo.push(Todo::Search(query));
                }
                Err(e) => form.error = Some(e),
            }
        }
        if let Some(error) = &form.error {
            ui.colored_label(RED, error);
        }
        ui.add_space(4.0);
    });
    egui::CentralPanel::default().show(ui, |ui| {
        let Some(query) = view.query.clone() else {
            ui.label(
                RichText::new(t!(
                    "Accents and plurals do not matter. Words in quotes are looked for together, and chev* finds what starts with it. The text of a page is there if it was downloaded with \"Save text\"."
                ))
                .weak(),
            );
            return;
        };
        results(ui, view, state, gallery, collections, None, todo, |start| {
            Todo::Search(PageQuery {
                start,
                ..query.clone()
            })
        });
    });
}

pub(super) fn all_collections(state: &gallica_core::LibraryState) -> &[CollectionEntry] {
    match state
        .get(Topic::Collections)
        .and_then(|a| a.answer.as_ref())
    {
        Some(LibraryAnswer::Collections(collections)) => collections,
        _ => &[],
    }
}

/// Pages of results, with what can be done to those ticked. `within` is the
/// collection they are of, if any.
#[allow(clippy::too_many_arguments)]
pub(super) fn results(
    ui: &mut Ui,
    view: &mut LibraryView,
    state: &gallica_core::LibraryState,
    gallery: Gallery,
    collections: &[CollectionEntry],
    within: Option<&str>,
    todo: &mut Vec<Todo>,
    turn: impl Fn(u32) -> Todo,
) {
    let Some(asked) = state.get(Topic::Search) else {
        return;
    };
    if let Some(failure) = &asked.failure {
        ui.colored_label(RED, &failure.message);
        return;
    }
    let found: &PageResults = match &asked.answer {
        Some(LibraryAnswer::Pages(found)) => found,
        _ => {
            ui.spinner();
            return;
        }
    };
    if found.hits.is_empty() {
        ui.colored_label(YELLOW, t!("No result"));
        // Pages may have been taken out of the last page of results.
        if found.start > 1 {
            todo.push(turn(1));
        }
        return;
    }
    ui.horizontal(|ui| {
        ui.label(t!(
            "%{count} results, %{first}–%{last}",
            count = format::count(found.total),
            first = found.start,
            last = u64::from(found.start) + found.hits.len() as u64 - 1
        ));
        let previous = ui.add_enabled(found.start > 1, egui::Button::new(t!("◀ Previous")));
        if previous.clicked() {
            todo.push(turn(found.start.saturating_sub(PAGE_LIMIT).max(1)));
        }
        let next = ui.add_enabled(found.next().is_some(), egui::Button::new(t!("Next ▶")));
        if let Some(next) = found.next().filter(|_| next.clicked()) {
            todo.push(turn(next));
        }
        ui.separator();
        let pages: Vec<(String, u32)> = found
            .hits
            .iter()
            .filter_map(|h| Some((h.ark.clone(), h.view?)))
            .collect();
        let mut all = !pages.is_empty() && pages.iter().all(|p| view.ticked.contains(p));
        if ui.checkbox(&mut all, t!("Select all")).changed() {
            for page in pages {
                if all {
                    view.ticked.insert(page);
                } else {
                    view.ticked.remove(&page);
                }
            }
        }
        if view.ticked.is_empty() {
            return;
        }
        let count = view.ticked.len();
        if let Some(name) = within {
            if ui
                .button(t!("Take %{count} out of the collection", count = count))
                .clicked()
            {
                todo.push(Todo::Ask(LibraryRequest::Collect {
                    collection: name.to_string(),
                    pages: selections(&view.ticked),
                    remove: true,
                }));
                view.ticked.clear();
            }
            return;
        }
        ui.label(t!("Add %{count} to", count = count));
        if let Some(name) = collection_field(ui, &mut view.add_to, collections) {
            todo.push(Todo::Ask(LibraryRequest::Collect {
                collection: name,
                pages: selections(&view.ticked),
                remove: false,
            }));
            view.ticked.clear();
        }
    });
    ui.separator();
    cards(ui, view, gallery, &found.hits, todo);
}

/// The pages ticked, by document.
pub(super) fn selections(ticked: &BTreeSet<(String, u32)>) -> Vec<PageSelection> {
    let mut pages: Vec<PageSelection> = vec![];
    for (name, view) in ticked {
        match pages.last_mut().filter(|p| p.ark.name() == name) {
            Some(document) => document.views.push(*view),
            None => {
                if let Ok(ark) = Ark::new(name.clone()) {
                    pages.push(PageSelection {
                        ark,
                        views: vec![*view],
                    });
                }
            }
        }
    }
    pages
}

/// Where to type the name of a collection or choose one. Returns the one to
/// add to.
pub(super) fn collection_field(
    ui: &mut Ui,
    name: &mut String,
    collections: &[CollectionEntry],
) -> Option<String> {
    let field = ui.add(
        egui::TextEdit::singleline(name)
            .hint_text(t!("collection, new or not"))
            .desired_width(140.0),
    );
    let mut chosen = None;
    ui.add_enabled_ui(!collections.is_empty(), |ui| {
        ui.menu_button("⏷", |ui| {
            for collection in collections {
                if ui.button(&collection.name).clicked() {
                    ui.close();
                    chosen = Some(collection.name.clone());
                }
            }
        });
    });
    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let typed = !name.trim().is_empty();
    if (ui
        .add_enabled(typed, egui::Button::new(t!("Add")))
        .clicked()
        || entered)
        && typed
    {
        chosen = Some(name.trim().to_string());
    }
    if chosen.is_some() {
        name.clear();
    }
    chosen
}

/// The page of a result, for the gallery.
pub(super) fn page_of(root: &Path, hit: &PageHit) -> Page {
    let label = match (&hit.view, &hit.label) {
        (Some(v), Some(label)) => format!("f{v} · {}", t!("p. %{page}", page = label)),
        (Some(v), None) => format!("f{v}"),
        (None, _) => t!("somewhere in the issue").into_owned(),
    };
    Page {
        image: hit.view.map(|_| root.join(&hit.path)),
        label,
    }
}

/// To read the page of a result.
pub(super) fn read(hit: &PageHit) -> Option<Todo> {
    let ark = Ark::new(hit.ark.clone()).ok()?;
    Some(Todo::Read(ark, hit.view.unwrap_or(1)))
}

/// Pages found, to tick, with what was found in them.
fn cards(
    ui: &mut Ui,
    view: &mut LibraryView,
    gallery: Gallery,
    hits: &[PageHit],
    todo: &mut Vec<Todo>,
) {
    let LibraryView { root, ticked, .. } = view;
    let page = |i: usize| page_of(root, &hits[i]);
    let clicked = gallery.show_with(ui, hits.len(), CARD_MORE, page, |ui, i, label| {
        let hit = &hits[i];
        ui.horizontal(|ui| {
            if let Some(v) = hit.view {
                let key = (hit.ark.clone(), v);
                let mut on = ticked.contains(&key);
                if ui.checkbox(&mut on, "").changed() {
                    if on {
                        ticked.insert(key);
                    } else {
                        ticked.remove(&key);
                    }
                }
            }
            let date = hit.date.as_deref().unwrap_or("");
            let text = RichText::new(format!("{date} {label}")).size(SMALL);
            ui.add(egui::Label::new(text).truncate())
                .on_hover_text(hit.title.as_deref().unwrap_or(""));
        });
        if let Some(excerpt) = &hit.excerpt {
            let mut job = excerpt_job(ui, excerpt);
            job.wrap.max_width = ui.available_width();
            job.wrap.max_rows = 3;
            ui.label(job).on_hover_text(excerpt);
        }
    });
    todo.extend(clicked.and_then(|i| read(&hits[i])));
}

/// The excerpt with the words found, which are between brackets, standing
/// out.
pub(super) fn excerpt_job(ui: &Ui, excerpt: &str) -> egui::text::LayoutJob {
    let font = egui::FontId::proportional(SMALL);
    let plain = egui::TextFormat::simple(font.clone(), ui.visuals().weak_text_color());
    let found = egui::TextFormat::simple(font, ui.visuals().strong_text_color());
    let mut job = egui::text::LayoutJob::default();
    for (i, part) in excerpt.split(['[', ']']).enumerate() {
        job.append(
            part,
            0.0,
            if i % 2 == 1 {
                found.clone()
            } else {
                plain.clone()
            },
        );
    }
    job
}
