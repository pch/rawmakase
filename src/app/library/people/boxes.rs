//! The faces found in the photo the Loupe shows, as boxes over it while the pointer
//! is on the photo, each with its person's name, a suggestion's name with a question
//! mark (grouping's, or a face region's another application named), or "Who is
//! this?", which names it where it is. A right-click on a named face says it is not
//! them, or names it someone else.
use super::super::{LibraryCore, LibraryHost, LibraryUi};
use crate::app::ui::design::{Tone, text};
use crate::app::ui::theme;
use crate::catalog::{FaceState, PhotoId};
use crate::catalog_session::PeopleEdit;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use std::ops::DerefMut;

/// A face being named in the Loupe, and the name typed.
#[derive(Default)]
pub(in crate::app::library) struct Naming {
    face: Option<crate::catalog::FaceId>,
    /// The photo it is named on.
    photo: Option<PhotoId>,
    /// The pass the field was last drawn in (or opened in): a field not drawn in the
    /// pass before (the Loupe closed or zoomed in, the People view opened, finding
    /// people turned off, its face cropped away) is let go of, and holds no keys.
    drawn: u64,
    name: String,
    /// The field was just opened: it takes the focus once, so Enter, Escape and a
    /// click elsewhere can take it away.
    fresh: bool,
}

#[cfg(test)]
impl Naming {
    /// The face whose name field is open.
    pub(super) fn naming_face(&self) -> Option<crate::catalog::FaceId> {
        self.face
    }
    /// What is typed in the field, while one is open.
    pub(super) fn naming_text(&self) -> Option<&str> {
        self.face.map(|_| self.name.as_str())
    }
}

/// Whether faces found in an image of `found` pixels can be placed on a photo shown in
/// a frame of `aspect` (width over height): only in the frame they were found in, which
/// a photo's edit may not show (a camera's default crop narrower than its preview).
/// Faces whose image size wasn't kept are placed.
pub(super) fn fits(found: Option<(u32, u32)>, aspect: f32) -> bool {
    found.is_none_or(|(w, h)| h > 0 && ((w as f32 / h as f32) / aspect - 1.).abs() < 0.02)
}

/// Where the face at `bbox` (fractions of the upright photo) is on the screen, as
/// `to_screen` places the photo: around all four of its corners, which an edit's
/// Straighten or Transform may turn. `None` when none of it is in `shown`, the photo
/// as its edit shows it, or when a corner is behind the camera Upright's perspective
/// puts the photo in front of (`to_screen` gives it no place), as an export leaves
/// such a face's region out.
fn placed(
    bbox: [f32; 4],
    to_screen: impl Fn([f32; 2]) -> Option<Pos2>,
    shown: Rect,
) -> Option<Rect> {
    let [x, y, w, h] = bbox;
    let corners = [[x, y], [x + w, y], [x, y + h], [x + w, y + h]].map(to_screen);
    let corners = [corners[0]?, corners[1]?, corners[2]?, corners[3]?];
    let rect = Rect::from_points(&corners);
    rect.intersects(shown).then_some(rect)
}

/// `rect` moved as little as it takes to be inside `area`.
fn within(rect: Rect, area: Rect) -> Rect {
    let shift =
        |low: f32, high: f32, min: f32, max: f32| (min - low).max(0.) + (max - high).min(0.);
    rect.translate(Vec2::new(
        shift(rect.left(), rect.right(), area.left(), area.right()),
        shift(rect.top(), rect.bottom(), area.top(), area.bottom()),
    ))
}

/// The id of the name field of `face` over the Loupe.
fn name_field_id(face: crate::catalog::FaceId) -> egui::Id {
    egui::Id::new(("loupe-face-name", face.0))
}

/// What a face's box says under it.
pub(super) fn label(state: FaceState, name: Option<&str>) -> String {
    match (state, name) {
        (FaceState::Confirmed, Some(name)) => name.to_string(),
        (FaceState::Suggested, Some(name)) => format!("{name}?"),
        _ => "Who is this?".to_string(),
    }
}

impl<C: DerefMut<Target = LibraryCore>, U: DerefMut<Target = LibraryUi>> LibraryHost<C, U> {
    /// Whether a face's name field is open over the Loupe: drawn (or opened) in the
    /// pass before `ctx`'s.
    fn names_face_in_loupe(&self, ctx: &egui::Context) -> bool {
        let boxes = &self.ui.people.boxes;
        boxes.face.is_some() && boxes.drawn + 1 >= ctx.cumulative_pass_nr()
    }

    /// Gives a face's name field just opened over the Loupe the frame's keys, before
    /// any shortcut reads them: in the first frames after the click on the face's
    /// label it doesn't hold the focus yet when they are read (egui gives it in the
    /// middle of a frame, and lets go of it on Escape before the field can say it
    /// takes Escape), and P would flag the photo or Escape close the Loupe. Escape
    /// closes the field; the focus is given to it now, so any other key is typed.
    pub(in crate::app) fn take_face_name_keys(&mut self, ctx: &egui::Context) {
        if !self.names_face_in_loupe(ctx) || ctx.text_edit_focused() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.ui.people.boxes = Naming::default();
            return;
        }
        let Some(face) = self.ui.people.boxes.face else {
            return;
        };
        let id = name_field_id(face);
        ctx.memory_mut(|m| m.request_focus(id));
        // What makes egui count the field as typed in before it is drawn.
        egui::text_edit::TextEditState::load(ctx, id)
            .unwrap_or_default()
            .store(ctx, id);
    }

    /// Whether the Loupe's own view (not Develop's pipeline) may place faces over
    /// `photo`: only when it is unedited, as an edited photo there is its stored
    /// preview, which its crop may have cut to a frame of the same shape as the one
    /// the faces were found in, and [`fits`] can't tell. A catalog turn or
    /// reflection can also keep the same aspect ratio.
    pub(in crate::app) fn loupe_places_faces(&self, photo: PhotoId) -> bool {
        self.photo(photo)
            .is_some_and(|p| self.cache.thumbnail_turn(p) == Some(Default::default()))
            && !self.session.catalog().has_edit(photo).unwrap_or(true)
    }

    /// Whether face boxes would actually draw over `photo` inside `area` right
    /// now: Find People is on, the pointer is over `area` (or a face is being
    /// named / boxes are pinned on), and the photo's master has detected faces.
    /// Used by the preview-backed Loupe to avoid launching `Placing` disk reads
    /// while culling photos that won't draw face boxes.
    pub(in crate::app::library) fn wants_loupe_face_boxes(
        &mut self,
        ui: &egui::Ui,
        photo: PhotoId,
        area: Rect,
    ) -> bool {
        if !self.finds_people() {
            return false;
        }
        let hovered = ui.rect_contains_pointer(area);
        let naming = self.ui.people.boxes.face.is_some();
        if !hovered && !naming && !self.ui.people.show_boxes {
            return false;
        }
        let master = self
            .photo(photo)
            .map_or(photo, |p| p.master.unwrap_or(p.id));
        self.people_data()
            .by_photo
            .get(&master)
            .is_some_and(|faces| !faces.is_empty())
    }

    /// Draws the faces of photo `photo` over it, `to_screen` placing a point of the
    /// upright photo (fractions of its width and height) on the screen (`None` behind
    /// the camera), while the
    /// pointer is over `area` or a face is being named there. The photo is drawn in
    /// `shown`, within `area`: a face its edit crops away is not boxed. `aspect` is
    /// the width over the height of the frame `to_screen` places points in: faces
    /// found in another frame are not shown ([`fits`]).
    pub(in crate::app) fn face_boxes(
        &mut self,
        ui: &mut egui::Ui,
        photo: PhotoId,
        area: Rect,
        shown: Rect,
        aspect: f32,
        to_screen: impl Fn([f32; 2]) -> Option<Pos2>,
    ) {
        // A field left open on another photo, or not drawn in the pass before,
        // can't take the focus back: it is let go of.
        let pass = ui.ctx().cumulative_pass_nr();
        let boxes = &mut self.ui.people.boxes;
        if boxes.face.is_some() && (boxes.photo != Some(photo) || boxes.drawn + 1 < pass) {
            *boxes = Naming::default();
        }
        if !self.finds_people() {
            return;
        }
        let master = self
            .photo(photo)
            .map_or(photo, |p| p.master.unwrap_or(p.id));
        // A field whose face is gone from the photo (scanned again, say) has nothing
        // to be drawn on.
        if let Some(face) = self.ui.people.boxes.face {
            let data = self.people_data();
            let there = data
                .by_photo
                .get(&master)
                .is_some_and(|faces| faces.iter().any(|i| data.faces[*i].id == face));
            if !there {
                self.ui.people.boxes = Naming::default();
            }
        }
        let naming = self.ui.people.boxes.face;
        let hovered = ui.rect_contains_pointer(area);
        if !hovered && naming.is_none() && !self.ui.people.show_boxes {
            return;
        }
        let data = self.people_data();
        let Some(indices) = data.by_photo.get(&master) else {
            return;
        };
        if !fits(data.sizes.get(&master).copied(), aspect) {
            return;
        }
        let faces: Vec<_> = indices.iter().map(|i| data.faces[*i].clone()).collect();
        let names: std::collections::HashMap<_, _> =
            data.people.iter().map(|p| (p.id, p.name.clone())).collect();
        let elsewhere = data.named_elsewhere.clone();
        let palette = theme::palette(ui.ctx());
        // The boxes over the photo alone; their labels anywhere in `area`, so a face at
        // the photo's bottom edge keeps its name.
        let outlines = ui.painter().with_clip_rect(shown.intersect(area));
        let painter = ui.painter().with_clip_rect(area);
        let mut edit = None;
        for face in faces {
            let Some(rect) = placed(face.bbox, &to_screen, shown) else {
                continue;
            };
            let confirmed = face.state == FaceState::Confirmed;
            outlines.rect_stroke(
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
            // A name a region another application named suggests comes before
            // grouping's: someone gave it to this very face.
            let hinted = elsewhere.get(&face.id).map(String::as_str);
            let (state, name) = match hinted {
                Some(hint) if !confirmed => (FaceState::Suggested, Some(hint)),
                _ => (
                    face.state,
                    face.person.and_then(|p| names.get(&p)).map(String::as_str),
                ),
            };
            let said = label(state, name);
            let at = within(
                Rect::from_min_size(
                    rect.left_bottom() + Vec2::new(0., 4.),
                    Vec2::new(rect.width().max(110.), 22.),
                ),
                area,
            );
            if self.ui.people.boxes.face == Some(face.id) {
                let mut done = false;
                ui.scope_builder(egui::UiBuilder::new().max_rect(at), |ui| {
                    // The field takes Escape itself, so that it doesn't close the
                    // Loupe too: egui would otherwise let go of the focus before the
                    // frame's keys are read. It can say so from the frame after the
                    // one it takes the focus in, which is drawn at once.
                    self.ui.people.boxes.drawn = pass;
                    let id = name_field_id(face.id);
                    if std::mem::take(&mut self.ui.people.boxes.fresh) {
                        ui.memory_mut(|m| m.request_focus(id));
                        ui.ctx().request_repaint();
                    }
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.ui.people.boxes.name)
                            .id(id)
                            .hint_text("Who is this?")
                            .desired_width(at.width())
                            .event_filter(egui::EventFilter {
                                horizontal_arrows: true,
                                vertical_arrows: true,
                                escape: true,
                                ..Default::default()
                            }),
                    );
                    if field.has_focus()
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                    {
                        field.surrender_focus();
                        done = true;
                    } else if field.lost_focus() {
                        let name = self.ui.people.boxes.name.trim().to_string();
                        let entered = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if entered {
                            edit = if !name.is_empty() {
                                Some((
                                    PeopleEdit::Name(vec![face.id], name.clone()),
                                    format!("Name {name}"),
                                ))
                            } else if confirmed || hinted.is_some() {
                                // A name cleared: the face is nobody's, and a name a
                                // region suggested is no longer suggested.
                                Some((PeopleEdit::Unname(vec![face.id]), "Remove Name".to_string()))
                            } else {
                                None
                            };
                        }
                        done = true;
                    }
                });
                if done {
                    self.ui.people.boxes = Naming::default();
                }
                continue;
            }
            // Measured first, so it is moved in whole where it fits, and shortened
            // only when it is wider than the area.
            let mut job = egui::text::LayoutJob::simple_singleline(
                said.clone(),
                egui::FontId::proportional(text::SMALL),
                if confirmed {
                    Color32::WHITE
                } else {
                    palette.tone(Tone::SOFT)
                },
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width((area.width() - 10.).max(0.));
            let galley = painter.layout_job(job);
            let chip = within(
                Rect::from_min_size(
                    rect.left_bottom() + Vec2::new(0., 4.),
                    galley.size() + Vec2::new(10., 6.),
                ),
                area,
            );
            painter.rect_filled(chip, 4., Color32::from_black_alpha(160));
            painter.galley(chip.min + Vec2::new(5., 3.), galley, Color32::WHITE);
            let response = ui
                .interact(
                    chip,
                    ui.id().with(("face-label", face.id.0)),
                    egui::Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, said.clone())
            });
            let mut rename = response.clicked();
            // A right-click: the face is not who it is named, or someone else.
            response.context_menu(|ui| {
                if let (true, Some(person), Some(name)) = (confirmed, face.person, name) {
                    let not = format!("Not {name}");
                    if ui.button(&not).clicked() {
                        edit = Some((PeopleEdit::Reject(vec![face.id], person), not));
                        ui.close();
                    }
                }
                if ui.button("Name…").clicked() {
                    rename = true;
                    ui.close();
                }
            });
            if rename {
                self.ui.people.boxes = Naming {
                    face: Some(face.id),
                    photo: Some(photo),
                    drawn: ui.ctx().cumulative_pass_nr(),
                    name: name.unwrap_or_default().to_string(),
                    fresh: true,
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

    /// Faces are placed only on a photo shown in the frame they were found in: one
    /// whose edit's frame (a camera's default crop, say) differs from its preview's
    /// shows none rather than boxes in the wrong places.
    #[test]
    fn faces_show_only_in_the_frame_they_were_found_in() {
        assert!(fits(Some((1600, 1067)), 1.5));
        assert!(fits(Some((1067, 1600)), 2. / 3.));
        assert!(!fits(Some((1600, 1200)), 1.5));
        // Found before the size was kept: shown, as before.
        assert!(fits(None, 1.5));
    }

    #[test]
    fn a_box_says_who_or_asks() {
        assert_eq!(label(FaceState::Confirmed, Some("Ann")), "Ann");
        assert_eq!(label(FaceState::Suggested, Some("Ann")), "Ann?");
        assert_eq!(label(FaceState::Unnamed, None), "Who is this?");
    }
}
