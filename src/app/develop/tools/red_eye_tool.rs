//! Red Eye Correction (Lightroom's tool between Remove and Masking): click the centre
//! of an eye, with the circle sized by the mouse wheel or `[` `]`; the red (or, for Pet Eye,
//! glowing) pupil found inside that circle gets a correction. Drag a correction to move
//! it, and a pet eye's catchlight to place it; Pupil Size, Darken and Add Catchlight
//! change the selected one; Delete removes it.
use crate::app::Editor;
use crate::app::develop::tools::retouch_tool::{hint, indented};
use crate::app::ui::design::space;
use crate::app::ui::theme;
use crate::app::ui::widgets::{segmented, slider_with};
use crate::develop::red_eye::PupilGlow;
use crate::develop::{ViewMapping, red_eye};
use crate::edit_session::red_eye::{self as edit_red_eye, Click, CorrectionDrag, Search, Target};
use crate::edit_session::steps::Steps;
use crate::model::image_frame::LongEdge;
use crate::model::red_eye::{self as red_eye_model, EyeKind, EyeType, RedEyeOp};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

pub(in crate::app) struct RedEyeTool {
    /// The Type menu: what a new correction corrects.
    pub(in crate::app) pet: EyeType,
    /// Index into the recipe's red eye corrections.
    pub(in crate::app) selected: Option<usize>,
    /// The last circle's radius, as a fraction of the long edge, for clicks.
    pub(in crate::app) size: f32,
    drag: Option<CorrectionDrag>,
}
impl Default for RedEyeTool {
    fn default() -> Self {
        Self {
            pet: EyeType::Red,
            selected: None,
            size: edit_red_eye::DEFAULT_CIRCLE,
            drag: None,
        }
    }
}
impl RedEyeTool {
    /// The click circle stepped by `[`, `]` or the wheel, within the sizes a
    /// pupil can have.
    pub(in crate::app) fn step(&mut self, steps: Steps) {
        self.size = edit_red_eye::step_circle(self.size, steps);
    }
    pub(in crate::app) fn clear_document(&mut self) {
        self.selected = None;
        self.drag = None;
    }
}
impl Editor {
    /// Handles the pointer on the photo and draws the corrections. The tool owns the
    /// pointer.
    pub(in crate::app) fn red_eye_overlay(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        rect: Rect,
    ) {
        let Some(im) = self.document.full().cloned() else {
            return;
        };
        let recipe = self.effective_recipe();
        let map = ViewMapping::new(&im, &recipe);
        let units = map.frame().long_edges();
        let to_screen = |p: [f32; 2]| {
            let [u, v] = map.to_view(p);
            Pos2::new(
                rect.left() + u * rect.width(),
                rect.top() + v * rect.height(),
            )
        };
        let to_image = |p: Pos2| {
            map.to_image(
                (p.x - rect.left()) / rect.width(),
                (p.y - rect.top()) / rect.height(),
            )
        };
        let ops = self.document.edit.recipe().red_eye.clone();
        let hit_correction = |pos: Pos2| {
            let at = to_image(pos);
            (0..ops.len()).rev().find(|i| ops[*i].contains(at, units))
        };
        let pointer = response.hover_pos();
        let hovered = pointer.and_then(hit_correction);

        // The selected pet eye's catchlight handle, which can lie outside its ellipse.
        let selected = self.view.red_eye.selected;
        let on_catchlight = |pos: Pos2| {
            selected
                .and_then(|i| ops.get(i))
                .and_then(|op| op.catchlight_at(units))
                .is_some_and(|c| to_screen(c).distance(pos) < 7.)
        };
        let hit = |pos: Pos2| {
            if on_catchlight(pos) {
                Some(Target::Catchlight)
            } else {
                hit_correction(pos).map(Target::Correction)
            }
        };
        if response.drag_started()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let target = hit(origin);
            if let Some(Target::Correction(i)) = target {
                self.select_red_eye(Some(i));
            }
            self.view.red_eye.drag = Some(CorrectionDrag::pressed(&ops, target, to_image(origin)));
        }
        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some(drag) = self.view.red_eye.drag.clone()
            && drag.placing().is_none()
            && let Some(i) = self.view.red_eye.selected
            && i < self.document.edit.recipe().red_eye.len()
        {
            let at = to_image(pos);
            self.edit_gesture(
                crate::edit_session::GestureId::RED_EYE_DRAG,
                crate::app::develop::gestures::HoldKind::Pointer,
                None,
                |r| {
                    if let Some(op) = r.red_eye.get_mut(i) {
                        drag.update(at, units, op);
                        r.panels.set(
                            crate::model::panels::Panel::RedEye,
                            crate::model::panels::PanelState::On,
                        );
                    }
                },
            );
        }
        // The circle's size comes from the wheel or `[` `]`, not the drag.
        if response.drag_stopped() {
            if let Some(center) = self.view.red_eye.drag.take().and_then(|d| d.placing()) {
                let size = self.view.red_eye.size;
                self.add_red_eye(center, size);
            }
            self.view.red_eye.drag = None;
            self.release_gesture(crate::edit_session::GestureId::RED_EYE_DRAG);
        }
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            match edit_red_eye::click(hit(pos)) {
                Click::Nothing => {}
                Click::Select(i) => self.select_red_eye(Some(i)),
                Click::Add => {
                    let size = self.view.red_eye.size;
                    self.add_red_eye(to_image(pos), size);
                }
            }
        }

        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let tool = &self.view.red_eye;
        for (i, op) in self.document.edit.recipe().red_eye.iter().enumerate() {
            let selected = tool.selected == Some(i);
            let points: Vec<Pos2> = op.outline(units, 72).into_iter().map(to_screen).collect();
            let width = if selected || hovered == Some(i) {
                1.5
            } else {
                1.
            };
            outline(&painter, points, width);
            if selected {
                crosshair(&painter, to_screen(op.center));
                if let Some(c) = op.catchlight_at(units) {
                    let c = to_screen(c);
                    painter.circle_stroke(c, 4., Stroke::new(2.5, Color32::from_black_alpha(110)));
                    painter.circle_stroke(c, 4., Stroke::new(1., Color32::WHITE));
                }
            }
        }
        if let Some(center) = tool.drag.as_ref().and_then(CorrectionDrag::placing)
            && pointer.is_some()
        {
            let circle = circle_points(center, tool.size, units);
            outline(&painter, circle.into_iter().map(to_screen).collect(), 1.);
            crosshair(&painter, to_screen(center));
        } else if let Some(pos) = pointer
            && hovered.is_none()
            && rect.contains(pos)
        {
            let circle = circle_points(to_image(pos), tool.size, units);
            outline(&painter, circle.into_iter().map(to_screen).collect(), 1.);
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        } else if hovered.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Move);
        }
    }
    /// Corrects the pupil (red, or glowing for Pet Eye) found within `size` (long-edge
    /// fraction) of image position `center`, or says none was found.
    pub(in crate::app) fn add_red_eye(&mut self, center: [f32; 2], size: f32) {
        let tool = &self.view.red_eye;
        let ops = &self.document.edit.recipe().red_eye;
        let search = match Search::new(ops, tool.selected, tool.pet, center, size) {
            Ok(search) => search,
            Err(full) => {
                self.core.messages.warn(full.message());
                return;
            }
        };
        let Some(im) = self.document.full() else {
            return;
        };
        match red_eye::find_pupil(im, search.center(), search.radius(), search.kind().glow()) {
            Ok(pupil) => {
                let op = match search.correction(pupil.center, pupil.radius, pupil.correlation) {
                    Ok(op) => op,
                    Err(why) => {
                        self.core.messages.fail(why.message());
                        return;
                    }
                };
                self.change_edit(None, |r| {
                    r.red_eye.push(op);
                    r.panels.set(
                        crate::model::panels::Panel::RedEye,
                        crate::model::panels::PanelState::On,
                    );
                });
                self.select_red_eye(Some(self.document.edit.recipe().red_eye.len() - 1));
            }
            Err(_) => self.core.messages.warn(search.not_found()),
        }
    }
    /// Selects correction `i`; its type becomes the one new corrections get, as the
    /// Type menu shows it.
    pub(in crate::app) fn select_red_eye(&mut self, i: Option<usize>) {
        self.view.red_eye.selected = i;
        if let Some(op) = i.and_then(|i| self.document.edit.recipe().red_eye.get(i)) {
            self.view.red_eye.pet = EyeType::of(op.kind);
        }
    }
    /// The Red Eye tool's keys: Delete removes the selected correction; `[` and `]`
    /// resize the circle a click corrects within, as they size the Remove brush.
    pub(in crate::app) fn red_eye_keys(&mut self, ctx: &egui::Context) {
        use crate::app::shell::commands::registry::bindings as b;
        let keys = crate::app::shell::frame_keys::FrameKeys::of(ctx);
        // Each key with the modifiers held for it.
        if keys.take(&b::RED_EYE_DELETE).is_some() {
            self.delete_red_eye();
        }
        if keys.take(&b::RED_EYE_SMALLER).is_some() {
            self.view.red_eye.step(Steps::Smaller);
        }
        if keys.take(&b::RED_EYE_LARGER).is_some() {
            self.view.red_eye.step(Steps::Larger);
        }
    }
    pub(in crate::app) fn delete_red_eye(&mut self) {
        if let Some(i) = self.view.red_eye.selected.take()
            && i < self.document.edit.recipe().red_eye.len()
        {
            self.change_edit(None, |r| {
                if i < r.red_eye.len() {
                    r.red_eye.remove(i);
                }
            });
        }
    }
    /// The Red Eye drawer below the tool strip.
    pub(in crate::app) fn red_eye_panel(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        crate::app::ui::widgets::set_edit_context(ui, "Red Eye");
        let selected = self
            .view
            .red_eye
            .selected
            .filter(|i| *i < self.document.edit.recipe().red_eye.len());
        crate::app::develop::tools::retouch_tool::control_label(ui, "Type", |ui| {
            let mut pet = edit_red_eye::shown_type(
                self.view.red_eye.pet,
                selected.map(|i| &self.document.edit.recipe().red_eye[i]),
            );
            let w = ui.available_width();
            if segmented(
                ui,
                &mut pet,
                &[(EyeType::Red, "Red Eye"), (EyeType::Pet, "Pet Eye")],
                w,
            ) {
                self.view.red_eye.pet = pet;
                if let Some(i) = selected {
                    self.change_edit(None, |r| {
                        if let Some(op) = r.red_eye.get_mut(i) {
                            edit_red_eye::set_type(op, pet);
                            r.panels.set(
                                crate::model::panels::Panel::RedEye,
                                crate::model::panels::PanelState::On,
                            );
                        }
                    });
                }
            }
        });
        match selected {
            Some(i) => {
                let mut draft = self.document.edit.recipe().clone();
                let before = draft.red_eye[i].clone();
                let mut step = crate::app::develop::step_name::StepName::default();
                crate::app::ui::widgets::take_peeked(ui);
                let op = &mut draft.red_eye[i];
                slider_with(
                    ui,
                    &mut step,
                    "Pupil Size",
                    &mut op.pupil_size,
                    0. ..=1.,
                    red_eye_model::DEFAULT_PUPIL_SIZE,
                    Some((100., 0)),
                    None,
                );
                let mut switched = None;
                match &mut op.kind {
                    // Camera Raw's Pet Eye is black whatever Darken says.
                    EyeKind::Red => {
                        slider_with(
                            ui,
                            &mut step,
                            "Darken",
                            &mut op.darken,
                            0. ..=1.,
                            red_eye_model::DEFAULT_DARKEN,
                            Some((100., 0)),
                            None,
                        );
                    }
                    EyeKind::Pet { catchlight } => indented(ui, |ui| {
                        let mut on = catchlight.is_some();
                        if ui
                            .checkbox(&mut on, "Add Catchlight")
                            .on_hover_text("Drag the catchlight to place it")
                            .changed()
                        {
                            switched = Some(on);
                        }
                    }),
                }
                if let Some(on) = switched {
                    edit_red_eye::switch_catchlight(op, on);
                }
                let peeked = crate::app::ui::widgets::take_peeked(ui);
                if peeked {
                    self.report_peek((draft != *self.document.edit.recipe()).then_some(draft));
                } else {
                    if let Some(named) = edit_red_eye::finish_edit(op, &before) {
                        draft.panels.set(
                            crate::model::panels::Panel::RedEye,
                            crate::model::panels::PanelState::On,
                        );
                        step.name(named.name, named.value);
                    }
                    let primary_down = ui.input(|i| i.pointer.primary_down());
                    let drag_cancelled = crate::app::ui::widgets::slider_drag_cancelled(ui.ctx());
                    self.commit_pointer_draft(
                        crate::edit_session::GestureId::RED_EYE_DRAG,
                        primary_down,
                        drag_cancelled,
                        step.take(),
                        draft,
                    );
                }
            }
            None => hint(ui, "Select a correction to change it"),
        }
        ui.add_space(space::XS);
        hint(
            ui,
            "Click the center of the eye; scroll or [ ] to size the circle",
        );
        hint(ui, "Delete removes the selected correction");
        ui.add_space(space::XS);
        indented(ui, |ui| {
            let w = (ui.available_width() - 4.) / 2.;
            let any = !self.document.edit.recipe().red_eye.is_empty();
            if ui
                .add_enabled(any, egui::Button::new("Reset").min_size(Vec2::new(w, 22.)))
                .on_hover_text("Remove every red eye correction")
                .clicked()
            {
                self.change_edit(None, |r| r.red_eye.clear());
                self.view.red_eye.selected = None;
            }
            if ui
                .add_sized(
                    [w, 22.],
                    egui::Button::new(egui::RichText::new("Close").color(palette.on_accent()))
                        .fill(palette.accent()),
                )
                .on_hover_text("Close the tool")
                .clicked()
            {
                self.view.set_tool(crate::app::develop::state::Tool::None);
            }
        });
    }
}
/// A circle of `radius` (long-edge fraction) around image position `center`.
fn circle_points(center: [f32; 2], radius: f32, units: LongEdge) -> Vec<[f32; 2]> {
    RedEyeOp {
        kind: EyeKind::Red,
        center,
        radius: [radius; 2],
        correlation: 0.,
        pupil_size: 0.,
        darken: 0.,
    }
    .outline(units, 72)
}
fn outline(painter: &egui::Painter, points: Vec<Pos2>, width: f32) {
    painter.add(egui::Shape::closed_line(
        points.clone(),
        Stroke::new(width + 1.5, Color32::from_black_alpha(110)),
    ));
    painter.add(egui::Shape::closed_line(
        points,
        Stroke::new(width, Color32::from_white_alpha(230)),
    ));
}
fn crosshair(painter: &egui::Painter, at: Pos2) {
    for (a, b) in [
        (Vec2::new(-5., 0.), Vec2::new(5., 0.)),
        (Vec2::new(0., -5.), Vec2::new(0., 5.)),
    ] {
        painter.line_segment(
            [at + a, at + b],
            Stroke::new(2.5, Color32::from_black_alpha(110)),
        );
        painter.line_segment([at + a, at + b], Stroke::new(1., Color32::WHITE));
    }
}

#[cfg(test)]
#[path = "red_eye_tool_editor_tests.rs"]
mod editor_tests;
