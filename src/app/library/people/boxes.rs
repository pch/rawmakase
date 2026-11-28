//! The faces found in the photo the Loupe shows, as boxes over it while the pointer
//! is on the photo, each with its person's name, a suggestion's name with a question
//! mark, or "Who is this?", which names it where it is.
use super::super::Library;
use crate::app::ui::design::{Tone, text};
use crate::app::ui::theme;
use crate::catalog::{FaceState, PhotoId};
use crate::catalog_session::PeopleEdit;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

/// A face being named in the Loupe, and the name typed.
#[derive(Default)]
pub(in crate::app::library) struct Naming {
    face: Option<crate::catalog::FaceId>,
    name: String,
}

/// What a face's box says under it.
pub(super) fn label(state: FaceState, name: Option<&str>) -> String {
    match (state, name) {
        (FaceState::Confirmed, Some(name)) => name.to_string(),
        (FaceState::Suggested, Some(name)) => format!("{name}?"),
        _ => "Who is this?".to_string(),
    }
}

impl Library {
    /// Draws the faces of photo `photo` over it, `to_screen` placing a point of the
    /// upright photo (fractions of its width and height) on the screen, while the
    /// pointer is over `area` or a face is being named there.
    pub(in crate::app) fn face_boxes(
        &mut self,
        ui: &mut egui::Ui,
        photo: PhotoId,
        area: Rect,
        to_screen: impl Fn([f32; 2]) -> Pos2,
    ) {
        if !self.finds_people() {
            return;
        }
        let master = self
            .photo(photo)
            .map_or(photo, |p| p.master.unwrap_or(p.id));
        let naming = self.people.boxes.face;
        let hovered = ui.rect_contains_pointer(area);
        if !hovered && naming.is_none() && !self.people.show_boxes {
            return;
        }
        let data = self.people_data();
        let Some(indices) = data.by_photo.get(&master) else {
            return;
        };
        let faces: Vec<_> = indices.iter().map(|i| data.faces[*i].clone()).collect();
        let names: std::collections::HashMap<_, _> =
            data.people.iter().map(|p| (p.id, p.name.clone())).collect();
        let palette = theme::palette(ui.ctx());
        let painter = ui.painter().with_clip_rect(area);
        let mut edit = None;
        for face in faces {
            let [x, y, w, h] = face.bbox;
            let rect = Rect::from_two_pos(to_screen([x, y]), to_screen([x + w, y + h]));
            let confirmed = face.state == FaceState::Confirmed;
            painter.rect_stroke(
                rect,
                4.,
                Stroke::new(
                    1.5,
                    if confirmed {
                        Color32::WHITE
                    } else {
                        Color32::from_white_alpha(170)
                    },
                ),
                egui::StrokeKind::Outside,
            );
            let name = face.person.and_then(|p| names.get(&p)).map(String::as_str);
            let said = label(face.state, name);
            let at = Rect::from_min_size(
                rect.left_bottom() + Vec2::new(0., 4.),
                Vec2::new(rect.width().max(110.), 22.),
            );
            if self.people.boxes.face == Some(face.id) {
                let mut done = false;
                ui.scope_builder(egui::UiBuilder::new().max_rect(at), |ui| {
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.people.boxes.name)
                            .hint_text("Who is this?")
                            .desired_width(at.width()),
                    );
                    field.request_focus();
                    if field.lost_focus() {
                        let name = self.people.boxes.name.trim().to_string();
                        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            edit = if !name.is_empty() {
                                Some((
                                    PeopleEdit::Name(vec![face.id], name.clone()),
                                    format!("Name {name}"),
                                ))
                            } else if confirmed {
                                // A name cleared: the face is nobody's.
                                Some((PeopleEdit::Unname(vec![face.id]), "Remove Name".to_string()))
                            } else {
                                None
                            };
                        }
                        done = true;
                    }
                });
                if done {
                    self.people.boxes = Naming::default();
                }
                continue;
            }
            let galley = painter.layout_no_wrap(
                said.clone(),
                egui::FontId::proportional(text::SMALL),
                if confirmed {
                    Color32::WHITE
                } else {
                    palette.tone(Tone::SOFT)
                },
            );
            let chip = Rect::from_min_size(at.min, galley.size() + Vec2::new(10., 6.));
            painter.rect_filled(chip, 4., Color32::from_black_alpha(160));
            painter.galley(chip.min + Vec2::new(5., 3.), galley, Color32::WHITE);
            let response = ui
                .interact(
                    chip,
                    ui.id().with(("face-label", face.id.0)),
                    egui::Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.clicked() {
                self.people.boxes = Naming {
                    face: Some(face.id),
                    name: name.unwrap_or_default().to_string(),
                };
            }
        }
        if let Some((edit, summary)) = edit {
            self.change_people(edit, &summary);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_says_who_or_asks() {
        assert_eq!(label(FaceState::Confirmed, Some("Ann")), "Ann");
        assert_eq!(label(FaceState::Suggested, Some("Ann")), "Ann?");
        assert_eq!(label(FaceState::Unnamed, None), "Who is this?");
    }
}
