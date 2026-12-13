//! Finding people in the Library ([People](../../../../docs/people.md)): with the
//! catalog's setting on and the models installed, the photos' faces are found in
//! the background and grouped on a thread of their own
//! ([`rawmakase_app::app::library::people`]), and shown in the People view
//! ([`view`]) and over the Loupe ([`boxes`]), and the magnifier shows their eyes
//! ([`eyes`]). Naming, confirming, rejecting, merging
//! and removing people are each one step for Undo
//! ([`rawmakase_app::app::library::people::PeopleCommand`]).
mod boxes;
mod crops;
mod eyes;
mod view;

pub(in crate::app) use eyes::Shows;

use super::{LibraryCore, LibraryHost, LibraryUi};
use crate::catalog::StoredFace;
use std::ops::DerefMut;

pub(crate) use rawmakase_app::app::library::people::{FaceModels, models_dir};

/// What the People view and the Loupe show of finding people.
#[derive(Default)]
pub(in crate::app::library) struct PeopleUi {
    pub(in crate::app::library) view: view::State,
    /// A face being named over the Loupe.
    pub(in crate::app::library) boxes: boxes::Naming,
    /// Face boxes show over the Loupe all the time, not only under the pointer.
    pub(in crate::app::library) show_boxes: bool,
    /// The faces' cut-outs, made on a thread of their own.
    crops: Option<crops::Crops>,
    /// The geometry of the edits the Library's views show rendered, which
    /// Track Eyes places faces through, worked out on a thread of its own.
    placing: Option<rawmakase_app::app::library::people::placing::Placing>,
}

impl LibraryUi {
    /// Forgets what the People view and the Loupe showed of the faces, once all face
    /// data is deleted ([`rawmakase_app::app::core::AppCore::delete_face_data`]).
    pub(in crate::app) fn forget_face_data(&mut self) {
        let people = &mut self.people;
        people.view = Default::default();
        people.boxes = Default::default();
        // Its thread ends after the cut-out it is on.
        people.crops = None;
    }
}

impl PeopleUi {
    /// Applies what finding people said since: it let go of what it held, or more
    /// photos are online.
    pub(in crate::app::library) fn sync(&mut self, forgotten: bool, retry: bool) {
        if forgotten {
            self.boxes = Default::default();
            // Its thread ends after the cut-out it is on.
            self.crops = None;
        }
        if retry {
            self.crops.as_mut().map(crops::Crops::retry);
        }
    }

    /// The file at `path` was saved again: the geometry Track Eyes placed its
    /// renders' faces through is worked out again from it.
    pub(in crate::app::library) fn renew(&mut self, path: &std::path::Path) {
        if let Some(placing) = self.placing.as_mut() {
            placing.renew(path);
        }
    }
}

impl<C: DerefMut<Target = LibraryCore>, U: DerefMut<Target = LibraryUi>> LibraryHost<C, U> {
    /// The scan's progress in the top bar: "Finding people · 120 of 4,800" over a bar,
    /// with Stop.
    pub(in crate::app) fn people_progress_bar(&mut self, ui: &mut eframe::egui::Ui) {
        use crate::app::ui::design::{Tone, radius, text};
        use eframe::egui::{self, Color32, Sense, Vec2};
        let Some((done, total)) = self.people_progress() else {
            return;
        };
        let palette = crate::app::ui::theme::palette(ui.ctx());
        let (rect, _) = ui.allocate_exact_size(Vec2::new(210., 28.), Sense::hover());
        let painter = ui.painter();
        painter.text(
            egui::pos2(rect.left(), rect.top() + 7.),
            egui::Align2::LEFT_CENTER,
            format!(
                "Finding people · {} of {}",
                thousands(done.min(total)),
                thousands(total)
            ),
            egui::FontId::proportional(text::SMALL),
            palette.tone(Tone::SOFT),
        );
        let bar = egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.top() + 17.),
            Vec2::new(rect.width() - 26., 4.),
        );
        let fraction = done as f32 / total.max(1) as f32;
        painter.rect_filled(bar, radius::SMALL, palette.tone(Tone::OUTLINE));
        painter.rect_filled(
            egui::Rect::from_min_size(bar.min, Vec2::new(bar.width() * fraction.min(1.), 4.)),
            2.,
            Color32::from_rgb(110, 150, 190),
        );
        let close = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 9., rect.center().y),
            Vec2::splat(18.),
        );
        let stop = ui
            .interact(close, ui.id().with("stop-finding-people"), Sense::click())
            .on_hover_text("Stop finding people until the catalog opens again");
        let color = palette.tone(if stop.hovered() {
            Tone::STRONG
        } else {
            Tone::SECONDARY
        });
        crate::app::ui::icons::paint_at(
            ui.painter(),
            crate::app::ui::icons::Icon::Close,
            close.center(),
            13.,
            color,
        );
        if stop.clicked() {
            self.stop_finding_people();
        }
        ui.add_space(crate::app::ui::design::space::XL);
    }

    /// Stops the scan, grouping and face cut-outs at exit; their threads, to wait for.
    pub(in crate::app) fn close_people(&mut self) -> Vec<crate::app::task::Stopping> {
        let mut stopping = self.core.close_people();
        if let Some(crops) = self.ui.people.crops.take() {
            stopping.push(crate::app::task::Stopping::new(crops.stop()));
        }
        if let Some(mut placing) = self.ui.people.placing.take() {
            stopping.push(placing.stop());
        }
        stopping
    }

    /// The cut-out of a face, asked for when it isn't there yet.
    pub(super) fn face_crop(
        &mut self,
        ctx: &eframe::egui::Context,
        face: &StoredFace,
    ) -> Option<eframe::egui::TextureHandle> {
        let path = self.core.photo(face.photo)?.path.clone();
        if self.ui.people.crops.is_none() {
            self.ui.people.crops = Some(crops::Crops::start(self.core.wake()));
        }
        self.ui
            .people
            .crops
            .as_mut()?
            .get(ctx, face.id, &path, face.bbox)
            .cloned()
    }
}

/// `n` with commas between its thousands: "48,000".
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests;
