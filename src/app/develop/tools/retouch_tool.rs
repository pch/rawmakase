//! Spot removal (Lightroom's Remove panel, Heal and Clone modes): tool settings, the
//! selected spot, pointer handling on the photo and the panel drawer.
//!
//! Click adds a spot with an automatically chosen source; a drag paints a brushed
//! area, whose source is chosen when the stroke ends; Cmd/Ctrl-drag places a spot and
//! drags its source by hand. Dragging a spot's pin or circle moves it, dragging its
//! source circle moves the source.
//!
//! The experimental AI Retouch tool ([`super::ai_remove`]) shares this one:
//! there a click or a painted area is sent to an extension's retouch
//! generator instead, and the spot is added once its patch comes back. Each
//! tool shows, selects and resets only its own spots. A Generate spot is fixed
//! where its patch was made: it can be selected, its Feather and Opacity
//! changed, hidden and deleted, but not moved, resized or given a source, and
//! it never becomes a Heal or Clone spot, nor one of those a Generate spot.
use crate::app::Editor;
use crate::app::develop::tools::overlay;
use crate::app::ui::design::{Tone, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{segmented, slider_with};
use crate::develop::{ViewMapping, retouch};
use crate::edit_session::retouch::{
    self as edit_retouch, Brush, Press, SpotDrag, Stroke, Target, TriedSources,
};
use crate::edit_session::steps::{Adjust, Steps};
use crate::model::retouch::{self as retouch_model, RetouchMode, RetouchOp, RetouchShape};
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};

pub(in crate::app) struct RetouchTool {
    /// The brush new spots are made with.
    pub(in crate::app) brush: Brush,
    /// Index into the recipe's retouch operations.
    pub(in crate::app) selected: Option<usize>,
    /// Hide the pins (H).
    pub(in crate::app) hide_pins: bool,
    /// Visualize Spots (A) and its threshold.
    pub(in crate::app) visualize: bool,
    pub(in crate::app) threshold: f32,
    /// Infrared Dust Removal's Show Detected Dust: the view's, not the photo's.
    pub(in crate::app) show_dust: bool,
    /// AI Film Dust Removal's Show Detected Dust: the view's, not the photo's.
    pub(in crate::app) show_film_dust: bool,
    drag: Drag,
    /// Sources already offered for the selected spot, so `/` moves on to new ones.
    tried: TriedSources,
    /// The retouch generator new AI spots go to, by provenance
    /// (`<extension>/<generator>`); the first one offered when none or gone.
    pub(in crate::app) generator: Option<String>,
}
impl Default for RetouchTool {
    fn default() -> Self {
        Self {
            brush: Brush::default(),
            selected: None,
            hide_pins: false,
            visualize: false,
            threshold: 0.5,
            show_dust: false,
            show_film_dust: false,
            drag: Drag::None,
            tried: TriedSources::default(),
            generator: None,
        }
    }
}
#[derive(Default)]
enum Drag {
    #[default]
    None,
    /// Moving the selected spot or its source.
    Spot(SpotDrag),
    /// Painting a brushed area.
    Stroke(Stroke),
}
impl RetouchTool {
    /// Whether a spot, its source or a brush stroke is being dragged.
    pub(in crate::app) fn is_dragging(&self) -> bool {
        !matches!(self.drag, Drag::None)
    }
    /// Starts moving `op` from `at`, as a drag on its pin does, for tests.
    #[cfg(test)]
    pub(in crate::app) fn drag_spot_for_tests(&mut self, at: [f32; 2], op: RetouchOp) {
        let Press::Select(_, Some(drag)) =
            edit_retouch::press(&[op], Some(Target::Spot(0)), at, false)
        else {
            panic!("a Heal or Clone spot moves");
        };
        self.drag = Drag::Spot(drag);
    }
    /// Forgets a drag of a spot or its source under way, which writes into
    /// the selected spot: its next frames change nothing. A stroke being
    /// painted, which edits no spot until it ends, goes on.
    pub(in crate::app) fn end_spot_drag(&mut self) {
        if !matches!(self.drag, Drag::Stroke(_)) {
            self.drag = Drag::None;
        }
    }
    pub(in crate::app) fn clear_document(&mut self) {
        self.selected = None;
        self.drag = Drag::None;
        self.tried.clear();
    }
    fn select(&mut self, i: Option<usize>) {
        if self.selected != i {
            self.tried.clear();
        }
        self.selected = i;
    }
}
impl Editor {
    /// Handles the pointer on the photo and draws the spots. The tool owns the pointer.
    pub(in crate::app) fn retouch_overlay(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        rect: Rect,
    ) {
        let Some(im) = self.core.document.full().cloned() else {
            return;
        };
        self.fit_retouch_selection();
        // Spot Removal's spots are Heal and Clone ones, AI Retouch's the
        // generated ones; each tool shows and takes only its own.
        let generating = self.ai_retouching();
        let recipe = self.effective_recipe();
        let map = ViewMapping::new(&im, &recipe);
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
        let radius_on_screen = |p: [f32; 2], r: f32| {
            let [rx, ry] = map.view_radius(p, r);
            Vec2::new(rx * rect.width(), ry * rect.height())
        };
        let source_of = |op: &RetouchOp, p: [f32; 2]| [p[0] + op.offset[0], p[1] + op.offset[1]];
        let ops = self.core.document.edit.recipe().retouch.clone();
        let selected = self.view.retouch.selected.filter(|i| *i < ops.len());
        let hit = |pos: Pos2| -> Option<Target> {
            // The selected spot's source first, then pins and shapes, newest on top.
            // A Generate spot has no source to drag.
            if let Some(i) = selected.filter(|i| !ops[*i].is_generated()) {
                let op = &ops[i];
                if covers(op, pos, |p| to_screen(source_of(op, p)), &radius_on_screen) {
                    return Some(Target::Source(i));
                }
            }
            (0..ops.len()).rev().find_map(|i| {
                let op = &ops[i];
                if op.is_generated() != generating {
                    return None;
                }
                let pin = to_screen(op.pin());
                (pin.distance(pos) < 9. || covers(op, pos, to_screen, &radius_on_screen))
                    .then_some(Target::Spot(i))
            })
        };
        let pointer = response.hover_pos();
        let hovered = pointer.and_then(hit);
        let command = ui.input(|i| i.modifiers.command);
        let visible = rect.intersect(ui.clip_rect());
        let recipe = self.effective_recipe();
        let dust_im = self
            .effective_image_for(&recipe)
            .unwrap_or_else(|| im.clone());
        let film_dust_found = (!generating && self.view.retouch.show_film_dust)
            .then(|| self.found_film_dust(&dust_im, &recipe.infrared_dust, &recipe.film_dust))
            .flatten();
        let hit_film_dust = |pos: Pos2| -> Option<usize> {
            film_dust_found.as_deref().and_then(|found| {
                crate::app::develop::tools::film_dust::hit_region(
                    found,
                    pos,
                    visible,
                    to_screen,
                    radius_on_screen,
                )
            })
        };
        let hovered_film_dust = hovered
            .is_none()
            .then(|| pointer.and_then(hit_film_dust))
            .flatten();

        // A stroke or a click on the photo takes the keyboard from a text
        // field (AI Retouch's), as a click elsewhere does: egui keeps it
        // through a drag, and Cmd/Ctrl+Z after painting would undo the text,
        // not the spot.
        if response.drag_started() || response.clicked() {
            ui.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        if response.drag_started()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            // A drag that starts on a detected dust ring is a stroke or a spot as
            // anywhere else: only a click on a ring excludes it.
            let at = to_image(origin);
            self.view.retouch.drag =
                match edit_retouch::press(&ops, hit(origin), at, command && !generating) {
                    Press::Place(drag) => {
                        if self.add_spot(at, [0., 0.], true) {
                            Drag::Spot(drag)
                        } else {
                            Drag::None
                        }
                    }
                    Press::Select(i, drag) => {
                        self.view.retouch.select(Some(i));
                        drag.map_or(Drag::None, Drag::Spot)
                    }
                    Press::Source(drag) => Drag::Spot(drag),
                    Press::Paint(stroke) => Drag::Stroke(stroke),
                };
        }
        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let at = to_image(pos);
            let selected = self.view.retouch.selected;
            let size = self.view.retouch.brush.size;
            let units = map.frame().long_edges();
            let moved = match &mut self.view.retouch.drag {
                Drag::Spot(drag) => selected
                    .and_then(|i| self.core.document.edit.recipe().retouch.get(i))
                    .map(|op| drag.update(at, op)),
                Drag::Stroke(stroke) => {
                    stroke.drag_to(at, size, units);
                    None
                }
                Drag::None => None,
            };
            if let (Some(op), Some(i)) = (moved, selected)
                && i < self.core.document.edit.recipe().retouch.len()
            {
                self.edit_gesture(
                    crate::app::develop::gestures::id::RETOUCH_DRAG,
                    crate::app::develop::gestures::HoldKind::Pointer,
                    None,
                    |r| {
                        if let Some(slot) = r.retouch.get_mut(i) {
                            *slot = op;
                        }
                    },
                );
            }
        }
        if response.drag_stopped() {
            if let Drag::Stroke(stroke) = std::mem::take(&mut self.view.retouch.drag) {
                // AI Retouch gathers strokes; sending is the user's.
                if generating {
                    self.add_ai_stroke(stroke.into_dabs());
                } else {
                    self.add_brush(stroke);
                }
            }
            self.view.retouch.drag = Drag::None;
            self.release_gesture(crate::app::develop::gestures::id::RETOUCH_DRAG);
        }
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            match hit(pos) {
                Some(Target::Spot(i) | Target::Source(i)) => self.view.retouch.select(Some(i)),
                // A click in AI Retouch is a stroke of one dab.
                None if generating => self.add_ai_stroke(vec![to_image(pos)]),
                None => {
                    if let Some(idx) = hit_film_dust(pos)
                        && let Some(found) = film_dust_found.as_deref()
                    {
                        self.toggle_film_dust_exclusion(found.regions[idx].clone());
                    } else {
                        self.add_spot(to_image(pos), [f32::NAN; 2], false);
                    }
                }
            }
        }

        let dust = (!generating && self.view.retouch.show_dust)
            .then(|| self.found_dust(&dust_im, &recipe.infrared_dust))
            .flatten();
        let painter = ui.painter().with_clip_rect(visible);
        let tool = &self.view.retouch;
        for (i, op) in self.core.document.edit.recipe().retouch.iter().enumerate() {
            if op.is_generated() != generating {
                continue;
            }
            let selected = tool.selected == Some(i);
            if selected || hovered == Some(Target::Spot(i)) {
                draw_shape(&painter, op, to_screen, &radius_on_screen, true);
            }
            if selected && !op.is_generated() {
                draw_shape(
                    &painter,
                    op,
                    |p| to_screen(source_of(op, p)),
                    &radius_on_screen,
                    false,
                );
                let (from, to) = (to_screen(source_of(op, op.pin())), to_screen(op.pin()));
                overlay::path(&painter, vec![from, to], Color32::from_white_alpha(200));
            }
            if !tool.hide_pins {
                overlay::pin(&painter, to_screen(op.pin()), selected);
            }
        }
        // Infrared Dust Removal's regions, where the photo's last render found them.
        if let Some(found) = &dust {
            crate::app::develop::tools::infrared_dust::draw_regions(
                &painter,
                found,
                to_screen,
                radius_on_screen,
            );
        }
        // AI Film Dust Removal's regions, clickable to exclude or re-include.
        if let Some(found) = &film_dust_found {
            crate::app::develop::tools::film_dust::draw_regions(
                &painter,
                found,
                hovered_film_dust,
                to_screen,
                radius_on_screen,
            );
        }
        if let Drag::Stroke(stroke) = &tool.drag {
            let dabs = stroke.dabs();
            let screen: Vec<Pos2> = dabs.iter().map(|p| to_screen(*p)).collect();
            let r = radius_on_screen(dabs[0], tool.brush.size);
            overlay::stroke_outline(&painter, &screen, r.x.max(r.y), 1.5);
        }
        if hovered_film_dust.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        } else if let Some(pos) = pointer
            && hovered.is_none()
            && rect.contains(pos)
        {
            let r = radius_on_screen(to_image(pos), tool.brush.size);
            overlay::brush_cursor(&painter, pos, r.x.max(r.y), tool.brush.feather);
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        } else if hovered.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Move);
        }
        // The area waiting for the upload question, with the question beside
        // it, where the user just painted: the drawer alone is easy to miss.
        if let Some(consent) = self.ai_remove.consent.clone() {
            draw_shape(&painter, &consent.op, to_screen, &radius_on_screen, true);
            let question = format!(
                "Send this area and its surroundings to the service set up in {}? Asked once.",
                consent.offer.extension_name
            );
            let (answer, _) = consent_card(ui, to_screen(consent.op.pin()), visible, &question);
            if let Some(allow) = answer {
                self.answer_ai_remove_consent(allow);
            }
        }
        // The area painted and not sent yet, at the brush's size now. Enter
        // sends it, through the key map (`retouch_keys`).
        if generating && !self.ai_remove.draft.is_empty() {
            // Its coverage as the request will send it, the feather fading it.
            if let Some(tint) = self.draft_tint(ui.ctx(), &im, &to_screen) {
                painter.add(tint);
            }
            let size = self.view.retouch.brush.size;
            for stroke in &self.ai_remove.draft {
                let screen: Vec<Pos2> = stroke.iter().map(|p| to_screen(*p)).collect();
                let r = radius_on_screen(stroke[0], size);
                overlay::stroke_outline(&painter, &screen, r.x.max(r.y), 1.5);
            }
        }
        // The area a request failed for, with why and what to do: the photo
        // says so where the user painted, not only the drawer.
        if generating
            && self.ai_remove.running().is_none()
            && self.ai_remove.consent.is_none()
            && let (Some(failure), Some((failed, op))) = (
                self.ai_remove.failure.clone(),
                self.ai_remove.failed.clone(),
            )
        {
            draw_shape(&painter, &op, to_screen, &radius_on_screen, true);
            let setup = matches!(failure, super::ai_remove::Failure::NeedsSetup(_));
            let buttons: &[&str] = if setup {
                &["Set up…", "Dismiss"]
            } else {
                &["Dismiss"]
            };
            let (clicked, _) = card(
                ui,
                to_screen(op.pin()),
                visible,
                &failure.message(&failed.name),
                buttons,
            );
            match clicked {
                // The failed request's extension, whatever is chosen now.
                Some(0) if setup => self.open_extension_page(&failed.extension),
                Some(_) => self.dismiss_ai_failure(),
                None => {}
            }
        }
        // The area being removed, with its card: what it waits for, and Cancel.
        if let Some(op) = self.ai_remove.running().cloned() {
            draw_shape(&painter, &op, to_screen, &radius_on_screen, true);
            let at = to_screen(op.pin()) + Vec2::new(14., -10.);
            let card = Rect::from_min_size(at, Vec2::new(150., 26.)).intersect(rect);
            painter.rect_filled(card, 4., ui.visuals().window_fill);
            let mut cancel = false;
            ui.scope_builder(egui::UiBuilder::new().max_rect(card.shrink(3.)), |ui| {
                ui.horizontal_centered(|ui| {
                    crate::app::ui::widgets::spinner(ui, 12.);
                    let working = self.ai_remove.working().unwrap_or_default();
                    ui.label(egui::RichText::new(working).size(text::SMALL));
                    cancel = ui.small_button("Cancel").clicked();
                });
            });
            if cancel {
                self.cancel_ai_remove();
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
    /// A tinted quad of the draft's coverage, feather and all, as
    /// [`rendition::coverage`] makes it for the request, over the draft's
    /// bounds at about the screen's resolution. The texture is made again
    /// only when the draft, the brush or that resolution changes.
    ///
    /// [`rendition::coverage`]: crate::develop::retouch::rendition::coverage
    fn draft_tint(
        &mut self,
        ctx: &egui::Context,
        im: &crate::camera_data::CameraImage,
        to_screen: &impl Fn([f32; 2]) -> Pos2,
    ) -> Option<egui::Shape> {
        use std::hash::{Hash, Hasher};
        let t = &self.view.retouch.brush;
        let op = RetouchOp {
            mode: RetouchMode::Generate,
            shape: RetouchShape::Strokes {
                strokes: self
                    .ai_remove
                    .draft
                    .iter()
                    .map(|s| std::sync::Arc::from(s.as_slice()))
                    .collect(),
                radius: t.size,
            },
            feather: t.feather,
            opacity: 1.,
            offset: [0.; 2],
            patch: None,
        };
        let frame = crate::model::image_frame::ImageFrame::new(im);
        let (rx, ry) = frame.long_edges().radii(t.size);
        let (dabs, _) = op.shape.dabs();
        let mut b = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        for p in &dabs {
            b = [
                b[0].min(p[0] - rx),
                b[1].min(p[1] - ry),
                b[2].max(p[0] + rx),
                b[3].max(p[1] + ry),
            ];
        }
        let rect = [b[0].max(0.), b[1].max(0.), b[2].min(1.), b[3].min(1.)];
        if rect[0] >= rect[2] || rect[1] >= rect[3] {
            return None;
        }
        let corners = [
            to_screen([rect[0], rect[1]]),
            to_screen([rect[2], rect[1]]),
            to_screen([rect[2], rect[3]]),
            to_screen([rect[0], rect[3]]),
        ];
        let (width, height) = tint_size(
            corners[0].distance(corners[1]),
            corners[0].distance(corners[3]),
        );
        let [fw, _] = frame.size();
        let region = crate::develop::retouch::rendition::Region {
            rect,
            width,
            height,
            scale: width as f32 / ((rect[2] - rect[0]) * fw),
        };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for p in &dabs {
            (p[0].to_bits(), p[1].to_bits()).hash(&mut h);
        }
        self.ai_remove.draft.len().hash(&mut h);
        (t.size.to_bits(), t.feather.to_bits(), width, height).hash(&mut h);
        let key = h.finish();
        if self
            .ai_remove
            .draft_tint
            .as_ref()
            .is_none_or(|(k, _)| *k != key)
        {
            let coverage = crate::develop::retouch::rendition::coverage(&op, &frame, &region);
            let pixels = coverage
                .iter()
                .map(|c| Color32::from_rgba_unmultiplied(255, 70, 70, (*c as f32 * 0.45) as u8))
                .collect();
            let image = egui::ColorImage::new([width as usize, height as usize], pixels);
            let texture =
                ctx.load_texture("ai-draft-coverage", image, egui::TextureOptions::LINEAR);
            self.ai_remove.draft_tint = Some((key, texture));
        }
        let texture = self.ai_remove.draft_tint.as_ref()?.1.id();
        let mut mesh = egui::Mesh::with_texture(texture);
        for (corner, uv) in corners.iter().zip([[0., 0.], [1., 0.], [1., 1.], [0., 1.]]) {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: *corner,
                uv: Pos2::new(uv[0], uv[1]),
                color: Color32::WHITE,
            });
        }
        mesh.indices.extend([0, 1, 2, 0, 2, 3]);
        Some(egui::Shape::mesh(mesh))
    }
    /// A new spot at image position `at` with the tool's brush. A NaN offset asks
    /// for an automatic source. When `as_gesture` is true (Cmd-drag placement),
    /// the new spot opens `RETOUCH_DRAG` so placing and dragging its source
    /// coalesce into one History step. Returns `false` if the spot limit was hit.
    fn add_spot(&mut self, at: [f32; 2], offset: [f32; 2], as_gesture: bool) -> bool {
        self.push_op(self.view.retouch.brush.spot(at, offset), as_gesture)
    }
    /// A brushed area along `stroke` with the tool's brush, its source found
    /// automatically.
    fn add_brush(&mut self, stroke: Stroke) {
        self.push_op(
            self.view.retouch.brush.brushed(stroke, [f32::NAN; 2]),
            false,
        );
    }
    fn push_op(&mut self, op: RetouchOp, as_gesture: bool) -> bool {
        let ops = &self.core.document.edit.recipe().retouch;
        let op = match edit_retouch::spot_to_add(ops, op, |op| self.automatic_source(op, &[])) {
            Ok(op) => op,
            Err(full) => {
                self.core.messages.warn(full.message());
                return false;
            }
        };
        if as_gesture {
            self.edit_gesture(
                crate::app::develop::gestures::id::RETOUCH_DRAG,
                crate::app::develop::gestures::HoldKind::Pointer,
                None,
                |r| r.add_retouch(op),
            );
        } else {
            self.change_edit(None, |r| r.add_retouch(op));
        }
        let i = self.core.document.edit.recipe().retouch.len() - 1;
        self.view.retouch.select(Some(i));
        true
    }
    fn automatic_source(&self, op: &RetouchOp, avoid: &[[f32; 2]]) -> Option<[f32; 2]> {
        let im = self.core.document.full()?;
        retouch::find_source(im, op, &self.core.document.edit.recipe().retouch, avoid)
    }
    /// The Remove tool's keys: `[` `]` size, with Shift feather, `/` next source,
    /// Delete, H pins and A Visualize Spots.
    pub(in crate::app) fn retouch_keys(&mut self, ctx: &egui::Context) {
        use crate::app::shell::commands::registry::bindings as b;
        let keys = crate::app::shell::frame_keys::FrameKeys::of(ctx);
        // Each key with the modifiers held for it; Shift feathers.
        if let Some(m) = keys.take(&b::REMOVE_SMALLER) {
            self.step_retouch_size(false, m.contains(crate::app::shell::keymap::Mods::SHIFT));
        }
        if let Some(m) = keys.take(&b::REMOVE_LARGER) {
            self.step_retouch_size(true, m.contains(crate::app::shell::keymap::Mods::SHIFT));
        }
        if keys.take(&b::REMOVE_NEW_SOURCE).is_some() {
            self.next_source();
        }
        if keys.take(&b::REMOVE_DELETE).is_some() {
            self.delete_spot();
        }
        if keys.take(&b::REMOVE_HIDE_PINS).is_some() {
            self.view.retouch.hide_pins ^= true;
        }
        if keys.take(&b::REMOVE_VISUALIZE).is_some() {
            self.view.retouch.visualize ^= true;
        }
        if keys.take(&b::GENERATE_SEND).is_some() && self.ai_retouching() {
            self.send_ai_draft();
        }
    }
    /// Mode chosen in Spot Removal's drawer: new spots' mode, and the selected
    /// spot's, which Heal and Clone trade places on. A Generate spot, AI
    /// Retouch's, never becomes Heal or Clone.
    pub(in crate::app) fn choose_retouch_mode(&mut self, mode: RetouchMode) {
        let selected = self
            .view
            .retouch
            .selected
            .filter(|i| *i < self.core.document.edit.recipe().retouch.len());
        let mut brush = self.view.retouch.brush;
        if let Some(i) = selected {
            self.change_edit(None, |r| {
                brush.choose_mode(mode, r.retouch.get_mut(i));
            });
        } else {
            brush.choose_mode(mode, None);
        }
        self.view.retouch.brush = brush;
    }
    /// Whether AI Retouch is the open tool: new spots go to a generator, and
    /// only generated spots are shown and taken.
    pub(in crate::app) fn ai_retouching(&self) -> bool {
        self.view.is(crate::app::develop::state::Tool::AiRetouch)
    }
    /// Whether spot `i` belongs to the open spot tool: a generated one to AI
    /// Retouch, a Heal or Clone one to Spot Removal.
    pub(in crate::app) fn spot_in_tool(&self, i: usize) -> bool {
        self.core
            .document
            .edit
            .recipe()
            .retouch
            .get(i)
            .is_some_and(|op| op.is_generated() == self.ai_retouching())
    }
    /// Lets go of a selected spot the open tool doesn't show, so its keys and
    /// sliders never reach the other tool's spots. Every change to the
    /// selected spot checks it first, as a tool opened by a key in the same
    /// frame hasn't drawn yet.
    ///
    /// Only a spot that is there and the other tool's: an index past the end
    /// (the list shortened under it) is left for its users' bounds checks, as
    /// it was, so whether it is let go of never hangs on when the photo drew.
    pub(in crate::app) fn fit_retouch_selection(&mut self) {
        let ops = &self.core.document.edit.recipe().retouch;
        if let Some(i) = self.view.retouch.selected
            && i < ops.len()
            && !self.spot_in_tool(i)
        {
            self.view.retouch.select(None);
        }
    }
    /// Reset: removes the open tool's spots, keeping the other's.
    pub(in crate::app) fn reset_tool_spots(&mut self) {
        let generating = self.ai_retouching();
        let ops = &self.core.document.edit.recipe().retouch;
        if ops.iter().any(|op| op.is_generated() == generating) {
            self.change_edit(None, |r| {
                r.retouch.retain(|op| op.is_generated() != generating);
            });
        }
        self.view.retouch.select(None);
    }
    /// The app's own drawer tools on the rail; the generators' follow them
    /// ([`Editor::rail_generators`]).
    pub(in crate::app) fn rail_tools(&self) -> Vec<crate::app::develop::state::Tool> {
        crate::app::develop::panels::inspector::DRAWER_TOOLS
            .iter()
            .map(|(t, ..)| *t)
            .collect()
    }
    /// Closes AI Retouch once no generator is offered (its extension disabled
    /// or removed): its drawer would have nothing to run.
    pub(in crate::app) fn close_tools_gone(&mut self) {
        use crate::app::develop::state::Tool;
        if self.view.is(Tool::AiRetouch) && self.ai_remove_offers().is_empty() {
            self.view.set_tool(Tool::None);
        }
    }
    /// `/`: the next best source for the selected spot.
    pub(in crate::app) fn next_source(&mut self) {
        self.fit_retouch_selection();
        let Some(i) = self.view.retouch.selected else {
            return;
        };
        let Some(op) = self.core.document.edit.recipe().retouch.get(i).cloned() else {
            return;
        };
        let Some(avoid) = self.view.retouch.tried.next(&op) else {
            return;
        };
        let avoid = avoid.to_vec();
        if let Some(offset) = self.automatic_source(&op, &avoid) {
            self.change_edit(None, |r| {
                if let Some(spot) = r.retouch.get_mut(i) {
                    spot.offset = offset;
                }
            });
        }
    }
    pub(in crate::app) fn delete_spot(&mut self) {
        self.fit_retouch_selection();
        if let Some(i) = self.view.retouch.selected.take()
            && i < self.core.document.edit.recipe().retouch.len()
        {
            self.change_edit(None, |r| {
                if i < r.retouch.len() {
                    r.retouch.remove(i);
                }
            });
        }
    }
    /// `[` and `]`: brush size, or the selected spot's; with Shift, feather.
    pub(in crate::app) fn step_retouch_size(&mut self, grow: bool, feather: bool) {
        self.fit_retouch_selection();
        let steps = if grow { Steps::Larger } else { Steps::Smaller };
        let selected = self
            .view
            .retouch
            .selected
            .filter(|&i| i < self.core.document.edit.recipe().retouch.len());
        let mut brush = self.view.retouch.brush;
        if let Some(i) = selected {
            self.change_edit(None, |r| {
                brush.step(Adjust::with_shift(feather), steps, r.retouch.get_mut(i));
            });
        } else {
            brush.step(Adjust::with_shift(feather), steps, None);
        }
        self.view.retouch.brush = brush;
    }
    /// Spot Removal's and AI Retouch's drawer below the tool strip: the same
    /// brush and pins, each with its own modes and spots.
    pub(in crate::app) fn retouch_panel(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        let long = self.core.document.full().map_or(1000., |im| {
            crate::model::image_frame::ImageFrame::new(im).long_edge()
        });
        let selected = self
            .view
            .retouch
            .selected
            .filter(|i| *i < self.core.document.edit.recipe().retouch.len());
        crate::app::ui::widgets::set_edit_context(ui, "Spot");
        let generating = self.ai_retouching();
        let selected = selected.filter(|i| self.spot_in_tool(*i));
        let size_fixed = selected.is_some_and(|i| {
            edit_retouch::size_fixed(&self.core.document.edit.recipe().retouch[i])
        });
        if generating {
            // An extension's generators share one rail tool, a tab each;
            // a generator's panel holds any modes it has.
            self.generator_tab_bar(ui);
            if let Some((offer, why)) = self.ai_remove_offer() {
                self.ai_controls(ui, &offer, why);
            }
        } else {
            self.infrared_dust_section(ui);
            self.film_dust_section(ui);
            control_label(ui, "Mode", |ui| {
                // What a stroke now makes, or the selected spot's mode, which
                // Mode changes.
                let mut mode = self
                    .view
                    .retouch
                    .brush
                    .shown_mode(selected.map(|i| &self.core.document.edit.recipe().retouch[i]));
                let w = ui.available_width();
                let modes = [(RetouchMode::Heal, "Heal"), (RetouchMode::Clone, "Clone")];
                if segmented(ui, &mut mode, &modes, w) {
                    self.choose_retouch_mode(mode);
                }
            });
            if self.ai_remove_offers().is_empty() {
                self.ai_remove_install_hint(ui);
            }
        }
        if generating {
            ui.add_space(space::S);
            self.ai_spot_info(ui, selected);
            // The brush is a section of its own under the generator's.
            ui.add_space(space::L);
        } else {
            ui.add_space(space::S);
        }
        let mut shown = self
            .view
            .retouch
            .brush
            .shown(selected.map(|i| &self.core.document.edit.recipe().retouch[i]));
        let mut step = crate::app::develop::step_name::StepName::default();
        crate::app::ui::widgets::take_peeked(ui);
        // Without a spot, these are the next one's: nothing to peek at.
        let no_peek = selected
            .is_none()
            .then(|| crate::app::ui::widgets::PeekScope::forbid(ui));
        ui.add_enabled_ui(!size_fixed, |ui| {
            slider_with(
                ui,
                &mut step,
                "Size",
                &mut shown.size,
                retouch_model::MIN_SIZE..=retouch_model::MAX_SIZE,
                retouch_model::DEFAULT_SIZE,
                Some((long, 0)),
                None,
            );
        });
        slider_with(
            ui,
            &mut step,
            "Feather",
            &mut shown.feather,
            0. ..=1.,
            retouch_model::DEFAULT_FEATHER,
            Some((100., 0)),
            None,
        );
        slider_with(
            ui,
            &mut step,
            "Opacity",
            &mut shown.opacity,
            0. ..=1.,
            retouch_model::DEFAULT_OPACITY,
            Some((100., 0)),
            None,
        );
        drop(no_peek);
        let peeked = crate::app::ui::widgets::take_peeked(ui);
        let primary_down = ui.input(|i| i.pointer.primary_down());
        let drag_cancelled = crate::app::ui::widgets::slider_drag_cancelled(ui.ctx());
        if let Some(i) = selected {
            let mut draft = self.begin_draft();
            let mut brush = self.view.retouch.brush;
            brush.set(shown, draft.retouch.get_mut(i), !peeked);
            if peeked {
                self.report_peek(
                    (*draft != *self.core.document.edit.recipe()).then(|| draft.into_recipe()),
                );
            } else {
                self.view.retouch.brush = brush;
                self.commit_pointer_draft(
                    crate::app::develop::gestures::id::RETOUCH_DRAG,
                    primary_down,
                    drag_cancelled,
                    step.take(),
                    draft,
                );
            }
        } else {
            self.view.retouch.brush.set(shown, None, !peeked);
        }
        // Painting and sending: below the brush that paints.
        if generating && let Some((offer, _)) = self.ai_remove_offer() {
            ui.add_space(space::L);
            self.ai_send(ui, &offer);
        }
        ui.add_space(space::L);
        indented(ui, |ui| {
            ui.checkbox(&mut self.view.retouch.visualize, "Visualize Spots")
                .on_hover_text("A: show fine detail in black and white, so dust stands out");
        });
        if self.view.retouch.visualize {
            // The view's, not the photo's: nothing to peek at.
            let _no_peek = crate::app::ui::widgets::PeekScope::forbid(ui);
            let mut threshold_step = crate::app::develop::step_name::StepName::default();
            slider_with(
                ui,
                &mut threshold_step,
                "Threshold",
                &mut self.view.retouch.threshold,
                0. ..=1.,
                0.5,
                Some((100., 0)),
                None,
            );
        }
        indented(ui, |ui| {
            ui.checkbox(&mut self.view.retouch.hide_pins, "Hide pins")
                .on_hover_text("H");
        });
        ui.add_space(space::XS);
        if generating {
            hint(
                ui,
                "[ ] size · ⇧[ ] feather · Enter sends · Esc clears · Delete removes a spot",
            );
        } else {
            hint(
                ui,
                "Click a spot to remove it · drag to paint · ⌘/Ctrl-drag to pick the source",
            );
            hint(
                ui,
                "[ ] size · ⇧[ ] feather · / new source · Delete removes",
            );
        }
        ui.add_space(space::XS);
        indented(ui, |ui| {
            let w = (ui.available_width() - 4.) / 2.;
            let any = self
                .core
                .document
                .edit
                .recipe()
                .retouch
                .iter()
                .any(|op| op.is_generated() == generating);
            if ui
                .add_enabled(any, egui::Button::new("Reset").min_size(Vec2::new(w, 22.)))
                .on_hover_text("Remove every spot of this tool")
                .clicked()
            {
                self.reset_tool_spots();
            }
            if ui
                .add_sized(
                    [w, 22.],
                    egui::Button::new(egui::RichText::new("Close").color(palette.on_accent()))
                        .fill(palette.accent()),
                )
                .on_hover_text(if generating {
                    "Close the tool"
                } else {
                    "Close the tool · Q"
                })
                .clicked()
            {
                self.view.set_tool(crate::app::develop::state::Tool::None);
            }
        });
    }
}
/// Whether `pos` lies inside the shape of `op` drawn through `place`.
fn covers(
    op: &RetouchOp,
    pos: Pos2,
    place: impl Fn([f32; 2]) -> Pos2,
    radius: &impl Fn([f32; 2], f32) -> Vec2,
) -> bool {
    let near = |p: [f32; 2]| {
        let r = radius(p, op.radius());
        let d = pos - place(p);
        (d.x / r.x.max(1.)).powi(2) + (d.y / r.y.max(1.)).powi(2) <= 1.
    };
    match &op.shape {
        RetouchShape::Spot { center, .. } => near(*center),
        RetouchShape::Brush { points, .. } => points.iter().any(|p| near(*p)),
        RetouchShape::Strokes { strokes, .. } => {
            strokes.iter().flat_map(|s| s.iter()).any(|p| near(*p))
        }
    }
}
fn draw_shape(
    painter: &egui::Painter,
    op: &RetouchOp,
    place: impl Fn([f32; 2]) -> Pos2,
    radius: &impl Fn([f32; 2], f32) -> Vec2,
    dest: bool,
) {
    let width = if dest { 1.5 } else { 1. };
    match &op.shape {
        RetouchShape::Spot { center, .. } => {
            overlay::ellipse(
                painter,
                place(*center),
                radius(*center, op.radius()),
                0.,
                width,
            );
        }
        RetouchShape::Brush { points, .. } => {
            let screen: Vec<Pos2> = points.iter().map(|p| place(*p)).collect();
            let r = radius(points[0], op.radius());
            overlay::stroke_outline(painter, &screen, r.x.max(r.y), width);
        }
        RetouchShape::Strokes { strokes, .. } => {
            for stroke in strokes.iter() {
                let screen: Vec<Pos2> = stroke.iter().map(|p| place(*p)).collect();
                let r = radius(stroke[0], op.radius());
                overlay::stroke_outline(painter, &screen, r.x.max(r.y), width);
            }
        }
    }
}
/// A row with a right-aligned label in the sliders' label column.
pub(in crate::app) fn control_label(
    ui: &mut egui::Ui,
    label: &str,
    add: impl FnOnce(&mut egui::Ui),
) {
    crate::app::ui::widgets::drawer_row(ui, label, false, add);
}
pub(in crate::app) fn indented(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.add_space(crate::app::ui::widgets::label_column(ui));
        add(ui);
    });
}
/// Buttons under the label column, as [`indented`] lays them out: side by
/// side where they fit there, and in a narrow panel one to a line, a long
/// name wrapping, so they never widen it. Each is its label and whether it is
/// [small](egui::Button::small); returns the index of the one clicked.
pub(in crate::app) fn indented_buttons(
    ui: &mut egui::Ui,
    buttons: &[(&str, bool)],
) -> Option<usize> {
    let indent = crate::app::ui::widgets::label_column(ui);
    let gaps = ui.spacing().item_spacing.x * buttons.len().saturating_sub(1) as f32;
    let width = buttons
        .iter()
        .map(|(label, _)| crate::app::ui::widgets::button_width(ui, label))
        .sum::<f32>()
        + gaps;
    let side_by_side = indent + width <= ui.available_width();
    let mut clicked = None;
    let mut add = |ui: &mut egui::Ui| {
        for (i, (label, small)) in buttons.iter().enumerate() {
            let button = egui::Button::new(*label);
            let button = if *small { button.small() } else { button };
            if ui.add(button).clicked() {
                clicked = Some(i);
            }
        }
    };
    ui.horizontal(|ui| {
        ui.add_space(indent);
        if side_by_side {
            add(ui);
        } else {
            ui.vertical(add);
        }
    });
    clicked
}
pub(in crate::app) fn hint(ui: &mut egui::Ui, text: &str) {
    indented(ui, |ui| {
        ui.add(
            egui::Label::new(
                egui::RichText::new(text)
                    .size(text::MICRO)
                    .color(theme::palette(ui.ctx()).tone(Tone::FAINT)),
            )
            .wrap(),
        );
    });
}

/// The upload question's card beside the area pinned at `pin` ([`card`]),
/// with Send and Cancel: the answer, if one was given, and where the
/// buttons are.
fn consent_card(
    ui: &mut egui::Ui,
    pin: Pos2,
    visible: Rect,
    question: &str,
) -> (Option<bool>, Rect) {
    let (clicked, buttons) = card(ui, pin, visible, question, &["Send", "Cancel"]);
    (clicked.map(|i| i == 0), buttons)
}

/// A card beside the area pinned at `pin` with `text` and a row of
/// `buttons`, kept inside `visible` and as tall as its wrapped text needs, so
/// the buttons stay in view however narrow the view is: which button was
/// clicked, if one was, and where the buttons are.
fn card(
    ui: &mut egui::Ui,
    pin: Pos2,
    visible: Rect,
    text: &str,
    buttons: &[&str],
) -> (Option<usize>, Rect) {
    const PAD: f32 = 6.;
    let width = 250f32.min(visible.width());
    let text = egui::RichText::new(text).size(text::SMALL);
    let galley = egui::WidgetText::from(text.clone()).into_galley(
        ui,
        Some(egui::TextWrapMode::Wrap),
        (width - 2. * PAD).max(1.),
        egui::TextStyle::Body,
    );
    let spacing = ui.spacing();
    let height = galley.size().y + spacing.item_spacing.y + spacing.interact_size.y + 2. * PAD;
    let rect = card_rect(pin, Vec2::new(width, height), visible);
    ui.painter()
        .with_clip_rect(visible)
        .rect_filled(rect, 4., ui.visuals().window_fill);
    let mut clicked = None;
    let mut row = Rect::NOTHING;
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(PAD)), |ui| {
        ui.add(egui::Label::new(text).wrap());
        ui.horizontal(|ui| {
            for (i, label) in buttons.iter().enumerate() {
                let button = ui.small_button(*label);
                row = row.union(button.rect);
                if button.clicked() {
                    clicked = Some(i);
                }
            }
        });
    });
    (clicked, row)
}

/// Where a card `size` big about the area pinned at `pin` goes: beside it,
/// moved inside `visible` (the part of the photo in view, which a zoomed-in
/// area may be outside of) and shrunk to it if it is smaller.
fn card_rect(pin: Pos2, size: Vec2, visible: Rect) -> Rect {
    let size = size.min(visible.size());
    let at = pin + Vec2::new(14., -10.);
    let min = Pos2::new(
        at.x.min(visible.max.x - size.x).max(visible.min.x),
        at.y.min(visible.max.y - size.y).max(visible.min.y),
    );
    Rect::from_min_size(min, size)
}

/// The draft tint's texture size for `w` x `h` screen points: about a texel
/// per point, at most 512 a side, both sides scaled alike, as the coverage is
/// drawn at one scale.
fn tint_size(w: f32, h: f32) -> (u32, u32) {
    const MAX: f32 = 512.;
    let k = (MAX / w.max(h)).min(1.);
    (
        ((w * k).ceil() as u32).max(1),
        ((h * k).ceil() as u32).max(1),
    )
}

#[cfg(test)]
#[path = "retouch_tool_editor_tests.rs"]
mod editor_tests;
