//! Pages as small images, in rows: those of an item of the queue, of a
//! document of the library, of a search or of a collection.

use std::path::PathBuf;

use egui::{RichText, Ui, Vec2};
use rust_i18n::t;

use crate::thumbs::{Thumbnail, Thumbnails};

/// Size of an image, in points.
const IMAGE: Vec2 = egui::vec2(130.0, 180.0);
/// Height of the name under it.
const CAPTION: f32 = 23.0;
/// Size of the text under an image and of other details.
pub const SMALL: f32 = 12.5;

/// One page to show.
pub struct Page {
    /// Its image, if it has one.
    pub image: Option<PathBuf>,
    /// Its name.
    pub label: String,
}

/// Where the images come from.
pub struct Gallery<'a> {
    /// The small copies.
    pub thumbnails: &'a mut Thumbnails,
    /// Where they are decoded.
    pub handle: &'a tokio::runtime::Handle,
}

impl Gallery<'_> {
    /// Shows `count` pages with their name. Returns the one clicked.
    pub fn show(self, ui: &mut Ui, count: usize, page: impl Fn(usize) -> Page) -> Option<usize> {
        let caption = |ui: &mut Ui, _: usize, label: &str| {
            ui.label(RichText::new(label).size(SMALL));
        };
        self.show_with(ui, count, egui::vec2(0.0, CAPTION), page, caption)
    }

    /// The same with what `under` draws below each image, which takes `more`
    /// room than the image: it gets the number of the page and its name.
    pub fn show_with(
        self,
        ui: &mut Ui,
        count: usize,
        more: Vec2,
        page: impl Fn(usize) -> Page,
        mut under: impl FnMut(&mut Ui, usize, &str),
    ) -> Option<usize> {
        let ctx = ui.ctx().clone();
        let size = IMAGE + more;
        let spacing = ui.spacing().item_spacing;
        let columns = ((ui.available_width() + spacing.x) / (size.x + spacing.x)).floor() as usize;
        let columns = columns.max(1);
        let mut clicked = None;
        let mut card = |ui: &mut Ui, i: usize| {
            ui.set_min_size(size);
            ui.set_max_size(size);
            // Else the image is larger than its place.
            ui.spacing_mut().button_padding = Vec2::ZERO;
            let Page { image, label } = page(i);
            let image = image.map_or(Thumbnail::Missing, |path| {
                self.thumbnails.get(&ctx, self.handle, &path)
            });
            let button = match &image {
                Thumbnail::Ready(texture) => {
                    let image = egui::Image::new(texture).fit_to_exact_size(IMAGE);
                    egui::Button::image(image).frame(false)
                }
                Thumbnail::Loading => egui::Button::new("…"),
                Thumbnail::Missing => egui::Button::new(t!("no image")),
            };
            let button = ui.add_sized(IMAGE, button);
            // For screen readers, and for the tests.
            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
            if button.clicked() {
                clicked = Some(i);
            }
            under(ui, i, &label);
        };
        // Only the rows in sight are drawn, hence decoded.
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            size.y,
            count.div_ceil(columns),
            |ui, rows| {
                for row in rows {
                    ui.horizontal_top(|ui| {
                        for i in (row * columns..count).take(columns) {
                            let layout = egui::Layout::top_down(egui::Align::Center);
                            ui.allocate_ui_with_layout(size, layout, |ui| card(ui, i));
                        }
                    });
                }
            },
        );
        clicked
    }
}
