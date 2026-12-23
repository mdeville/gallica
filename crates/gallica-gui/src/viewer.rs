//! An image that can be zoomed and moved.

use egui::{Pos2, Rect, Sense, TextureHandle, Ui, Vec2};
use rust_i18n::t;

/// Most screen points for one pixel of the image.
const MAX_ZOOM: f32 = 8.0;

/// How the image is looked at.
#[derive(Debug, Default)]
pub struct Viewer {
    /// Points on screen for one pixel of the image, and the pixel at the
    /// centre. `None` shows the whole image.
    look: Option<(f32, Pos2)>,
    /// The scale that shows the whole image, as last drawn.
    whole: f32,
    /// The pixel at the centre, as last drawn.
    centre: Pos2,
    /// The latest scroll was by points: a trackpad, and not a wheel, which
    /// goes by lines.
    trackpad: bool,
}

impl Viewer {
    /// Shows the whole image.
    pub fn fit(&mut self) {
        self.look = None;
    }

    /// Zooms around the centre.
    fn zoom(&mut self, factor: f32) {
        let (scale, centre) = self.look.unwrap_or((self.whole, self.centre));
        self.look = Some((scale * factor, centre));
    }

    /// The buttons that go with the image.
    pub fn buttons(&mut self, ui: &mut Ui) {
        if ui.button("➖").on_hover_text(t!("Zoom out")).clicked() {
            self.zoom(1.0 / 1.4);
        }
        if ui.button("➕").on_hover_text(t!("Zoom in")).clicked() {
            self.zoom(1.4);
        }
        if ui
            .button(t!("Whole page"))
            .on_hover_text(t!(
                "The wheel zooms, dragging moves the page, a double click shows it whole. On a trackpad, two fingers move it, and zoom with Ctrl or by pinching where the system allows it."
            ))
            .clicked()
        {
            self.fit();
        }
    }

    /// Draws the image in the space there is.
    pub fn show(&mut self, ui: &mut Ui, texture: &TextureHandle) {
        let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let size = texture.resolution_vec2();
        if response.double_clicked() {
            self.fit();
        }
        let mut moved = response.drag_delta();
        let pointer = response.hover_pos();
        let mut zoom = 1.0;
        if pointer.is_some() {
            let scrolled = ui.input(|i| {
                for event in &i.events {
                    if let egui::Event::MouseWheel { unit, .. } = event {
                        self.trackpad = *unit == egui::MouseWheelUnit::Point;
                    }
                }
                // Pinching, and scrolling with Ctrl.
                zoom = i.zoom_delta();
                i.smooth_scroll_delta()
            });
            if self.trackpad {
                moved += scrolled;
            } else {
                zoom *= (scrolled.y / 300.0).exp();
            }
        }
        let image = self.place(area, size, moved, zoom, pointer);
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        ui.painter()
            .with_clip_rect(area)
            .image(texture.id(), image, uv, egui::Color32::WHITE);
        if self.look.is_some() {
            response.on_hover_cursor(egui::CursorIcon::Grab);
        }
    }

    /// Applies a move and a zoom around `pointer`, and returns where the
    /// image goes.
    fn place(
        &mut self,
        area: Rect,
        size: Vec2,
        moved: Vec2,
        zoom: f32,
        pointer: Option<Pos2>,
    ) -> Rect {
        let whole = (area.width() / size.x)
            .min(area.height() / size.y)
            .max(1e-3);
        let middle = (size / 2.0).to_pos2();
        let (before, mut centre) = self.look.unwrap_or((whole, middle));
        let scale = (before * zoom).clamp(whole, MAX_ZOOM.max(whole));
        if let Some(pointer) = pointer {
            // The pixel under the pointer stays there.
            let from_centre = pointer - area.center();
            centre += from_centre / before - from_centre / scale;
        }
        centre -= moved / scale;
        // No further than the edges; in the middle where there is room.
        let half = area.size() / scale / 2.0;
        let bound = |centre: f32, half: f32, size: f32| {
            if half * 2.0 >= size {
                size / 2.0
            } else {
                centre.clamp(half, size - half)
            }
        };
        centre.x = bound(centre.x, half.x, size.x);
        centre.y = bound(centre.y, half.y, size.y);
        self.look = (scale > whole * 1.001).then_some((scale, centre));
        self.whole = whole;
        self.centre = centre;
        Rect::from_center_size(area.center() + (middle - centre) * scale, size * scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        min: Pos2::new(0.0, 0.0),
        max: Pos2::new(400.0, 300.0),
    };
    const SIZE: Vec2 = Vec2::new(1000.0, 1500.0);

    #[test]
    fn shows_the_whole_image() {
        let mut viewer = Viewer::default();
        let image = viewer.place(AREA, SIZE, Vec2::new(50.0, 0.0), 1.0, None);
        assert_eq!(
            image,
            Rect::from_min_size(Pos2::new(100.0, 0.0), Vec2::new(200.0, 300.0))
        );
        // It does not get smaller than that.
        viewer.place(AREA, SIZE, Vec2::ZERO, 0.1, Some(Pos2::ZERO));
        assert!(viewer.look.is_none());
    }

    #[test]
    fn zooms_around_the_pointer() {
        let mut viewer = Viewer::default();
        let pointer = Pos2::new(220.0, 130.0);
        let pixel = |image: Rect| (pointer - image.min) / image.width() * SIZE.x;
        let before = viewer.place(AREA, SIZE, Vec2::ZERO, 1.0, None);
        let after = viewer.place(AREA, SIZE, Vec2::ZERO, 4.0, Some(pointer));
        assert_eq!(after.width(), 800.0);
        assert!((pixel(before) - pixel(after)).length() < 0.1);
        // Dragging far stops at the edge.
        let edge = viewer.place(AREA, SIZE, Vec2::new(5000.0, 5000.0), 1.0, None);
        assert!(
            edge.min.x.abs() < 0.01 && edge.min.y.abs() < 0.01,
            "{edge:?}"
        );
        viewer.fit();
        assert_eq!(viewer.place(AREA, SIZE, Vec2::ZERO, 1.0, None), before);
    }

    #[test]
    fn a_trackpad_moves_and_a_wheel_zooms() {
        use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, TouchPhase};
        let show = |ui: &mut Ui, (viewer, texture): &mut (Viewer, Option<TextureHandle>)| {
            let image = || egui::ColorImage::filled([1000, 1500], egui::Color32::WHITE);
            let ctx = ui.ctx().clone();
            let texture = texture
                .get_or_insert_with(|| ctx.load_texture("page", image(), Default::default()));
            viewer.show(ui, texture);
        };
        let mut gui = egui_kittest::Harness::new_ui_state(show, (Viewer::default(), None));
        gui.hover_at(Pos2::new(100.0, 100.0));
        gui.run();
        let scroll = |gui: &mut egui_kittest::Harness<'_, _>, unit, y, modifiers| {
            let event = Event::MouseWheel {
                unit,
                delta: Vec2::new(0.0, y),
                phase: TouchPhase::Move,
                source: MouseWheelSource::Unknown,
                modifiers,
            };
            gui.event_modifiers(event, modifiers);
            gui.run();
        };
        scroll(&mut gui, MouseWheelUnit::Line, 5.0, Modifiers::NONE);
        let (scale, centre) = gui.state().0.look.expect("zoomed in");
        scroll(&mut gui, MouseWheelUnit::Point, -40.0, Modifiers::NONE);
        let (after, moved) = gui.state().0.look.expect("still");
        assert_eq!(after, scale);
        assert!(moved.y > centre.y, "{centre} {moved}");
        scroll(&mut gui, MouseWheelUnit::Point, 40.0, Modifiers::COMMAND);
        assert!(gui.state().0.look.expect("closer").0 > scale);
        // Pinching.
        gui.event(Event::Zoom(0.01));
        gui.run();
        assert!(gui.state().0.look.is_none(), "whole again");
    }
}
