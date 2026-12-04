//! What the active tool draws over the photo (pins, spot circles, the brush cursor,
//! gradient handles), and which tool gets the pointer.
use crate::app::Editor;
use crate::app::develop::state::Tool;
use crate::app::develop::tools::overlay_scene::{
    OverlayItem, OverlayScene, Rect2, Rgba, StrokeAlign, StrokeStyle,
};
use crate::app::ui::design::radius;
use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke, Vec2};

impl Editor {
    /// Draws the active tool's overlay and handles its pointer input. Returns whether
    /// the tool owns clicks and drags on the photo, so the viewport does not pan or
    /// zoom with them. `rect` is where the whole photo is drawn, inside `area`.
    pub(in crate::app) fn tool_overlay(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        rect: Rect,
        area: Rect,
    ) -> bool {
        // Aiming of an earlier stay in Masking takes no click here.
        self.end_aiming_off_mask();
        // A shape that no longer waits goes first, spending the press made
        // to draw it; then the spent press is followed once a frame, whatever
        // tool is open, so its release zooms nothing once Masking is closed.
        if self.view.is(Tool::Mask) && self.selection.prompting.is_none() {
            self.drop_stale_shape();
        }
        let spent = self.view.masking.spent.frame(ui.ctx());
        // Holding Space pans instead, as in Lightroom.
        let taken = ui.input(|i| i.key_down(egui::Key::Space)) || self.view.compare.shows_before();
        // A mask drag the hand, Before or another tool takes over ends where it is,
        // so a later drag does not go on painting or moving it.
        if taken || !self.view.is(Tool::Mask) {
            self.view.masking.end_drag();
        }
        if taken {
            // A targeted drag the hand or Before takes over ends where it is.
            if self.view.targeted.is_some() && !ui.input(|i| i.pointer.primary_down()) {
                self.end_targeted_drag();
            }
            return spent;
        }
        if self.command_input_overlay(ui, response, rect, area) {
            return true;
        }
        let owns = match self.view.tool() {
            Tool::None
            | Tool::Crop
            | Tool::WhiteBalance
            | Tool::Defringe
            | Tool::PointColor
            | Tool::FilmBase => false,
            Tool::Remove | Tool::AiRetouch => {
                self.retouch_overlay(ui, response, rect);
                true
            }
            Tool::RedEye => {
                self.red_eye_overlay(ui, response, rect);
                true
            }
            Tool::Mask => self.mask_overlay(ui, response, rect, area, spent),
            Tool::Guided => {
                self.guided_overlay(ui, response, rect, area);
                true
            }
            Tool::Targeted(target) => {
                self.targeted_overlay(ui, response, rect, target);
                true
            }
        };
        owns || spent
    }
}

fn to_color32(c: Rgba) -> Color32 {
    Color32::from_rgba_unmultiplied(c.0[0], c.0[1], c.0[2], c.0[3])
}

fn to_stroke(s: StrokeStyle) -> Stroke {
    Stroke::new(s.width, to_color32(s.color))
}

fn to_pos2(p: [f32; 2]) -> Pos2 {
    Pos2::new(p[0], p[1])
}

fn to_rect(r: Rect2) -> Rect {
    Rect::from_min_max(to_pos2(r.min), to_pos2(r.max))
}

/// Paints every vector primitive in `scene` onto `painter` in order.
pub(in crate::app) fn paint_scene(painter: &Painter, scene: &OverlayScene) {
    for item in &scene.items {
        match item {
            OverlayItem::Line { a, b, stroke } => {
                painter.line_segment([to_pos2(*a), to_pos2(*b)], to_stroke(*stroke));
            }
            OverlayItem::Polyline {
                points,
                closed,
                stroke,
            } => {
                let pts: Vec<Pos2> = points.iter().copied().map(to_pos2).collect();
                let shape = if *closed {
                    egui::Shape::closed_line(pts, to_stroke(*stroke))
                } else {
                    egui::Shape::line(pts, to_stroke(*stroke))
                };
                painter.add(shape);
            }
            OverlayItem::Polygon {
                points,
                fill,
                stroke,
            } => {
                let pts: Vec<Pos2> = points.iter().copied().map(to_pos2).collect();
                painter.add(egui::Shape::convex_polygon(
                    pts,
                    to_color32(*fill),
                    stroke.map_or(Stroke::NONE, to_stroke),
                ));
            }
            OverlayItem::Circle {
                center,
                radius,
                fill,
                stroke,
            } => {
                let c = to_pos2(*center);
                if let Some(fill) = *fill {
                    painter.circle_filled(c, *radius, to_color32(fill));
                }
                if let Some(stroke) = *stroke {
                    painter.circle_stroke(c, *radius, to_stroke(stroke));
                }
            }
            OverlayItem::Rect {
                rect,
                corner_radius,
                fill,
                stroke,
            } => {
                let r = to_rect(*rect);
                if let Some(fill) = *fill {
                    painter.rect_filled(r, *corner_radius, to_color32(fill));
                }
                if let Some((stroke, align)) = *stroke {
                    let kind = match align {
                        StrokeAlign::Inside => egui::StrokeKind::Inside,
                        StrokeAlign::Middle => egui::StrokeKind::Middle,
                        StrokeAlign::Outside => egui::StrokeKind::Outside,
                    };
                    painter.rect_stroke(r, *corner_radius, to_stroke(stroke), kind);
                }
            }
        }
    }
}

/// A Lightroom pin: a small grey disc, filled darker when selected.
pub(in crate::app) fn pin(painter: &Painter, at: Pos2, selected: bool) {
    let mut scene = OverlayScene::new();
    scene.push_pin([at.x, at.y], selected);
    paint_scene(painter, &scene);
}
/// An ellipse with screen radii `radii`, rotated by `angle` radians, as a white line
/// with a dark outline so it shows on any photo.
pub(in crate::app) fn ellipse(
    painter: &Painter,
    center: Pos2,
    radii: Vec2,
    angle: f32,
    width: f32,
) {
    let mut scene = OverlayScene::new();
    scene.push_ellipse([center.x, center.y], [radii.x, radii.y], angle, width);
    paint_scene(painter, &scene);
}
/// The box a Color or Luminance Range is sampled from, as a white line with a
/// dark outline so it shows on any photo.
pub(in crate::app) fn sample_box(painter: &Painter, at: Rect) {
    let mut scene = OverlayScene::new();
    scene.push_sample_box(Rect2::from_min_max(
        [at.min.x, at.min.y],
        [at.max.x, at.max.y],
    ));
    paint_scene(painter, &scene);
}
/// The brush cursor: the outer circle is the brush size, the inner one where the
/// feather starts.
pub(in crate::app) fn brush_cursor(painter: &Painter, at: Pos2, radius: f32, feather: f32) {
    let mut scene = OverlayScene::new();
    scene.push_brush_cursor([at.x, at.y], radius, feather);
    paint_scene(painter, &scene);
}
/// A brush stroke along `points` (screen space) as Lightroom draws one: the outline of
/// everything within `radius` of the path, round at its ends and corners.
pub(in crate::app) fn stroke_outline(painter: &Painter, points: &[Pos2], radius: f32, width: f32) {
    let plain: Vec<[f32; 2]> = points.iter().map(|p| [p.x, p.y]).collect();
    let mut scene = OverlayScene::new();
    scene.push_stroke_outline(&plain, radius, width);
    paint_scene(painter, &scene);
}
/// A path drawn as a thin outlined line.
pub(in crate::app) fn path(painter: &Painter, points: Vec<Pos2>, color: Color32) {
    let plain: Vec<[f32; 2]> = points.into_iter().map(|p| [p.x, p.y]).collect();
    let mut scene = OverlayScene::new();
    scene.push_path(plain, Rgba(color.to_srgba_unmultiplied()));
    paint_scene(painter, &scene);
}
/// A square handle, as on Lightroom's gradients.
pub(in crate::app) fn handle(painter: &Painter, at: Pos2, active: bool) {
    let mut scene = OverlayScene::new();
    scene.push_handle([at.x, at.y], active);
    paint_scene(painter, &scene);
}
/// A round handle, smaller than [`handle`], for a radial gradient's feather.
pub(in crate::app) fn feather_handle(painter: &Painter, at: Pos2, active: bool) {
    let mut scene = OverlayScene::new();
    scene.push_feather_handle([at.x, at.y], active);
    paint_scene(painter, &scene);
}
/// The pointer where a drag turns the photo or a shape about `pivot`: a curved two-headed
/// arrow at `at`, bending around the pivot, as Lightroom shows. The system has
/// no such cursor, so it is drawn.
pub(in crate::app) fn turn_cursor(painter: &Painter, at: Pos2, pivot: Pos2) {
    let mut scene = OverlayScene::new();
    scene.push_turn_cursor([at.x, at.y], [pivot.x, pivot.y]);
    paint_scene(painter, &scene);
}
/// A short value shown beside the pointer while a drag changes it, such as the angle
/// a turn sets: white on a dark rounded box, below and to the right of `at`, kept
/// inside `within`.
pub(in crate::app) fn readout(painter: &Painter, at: Pos2, within: Rect, text: &str) {
    use crate::app::ui::design::{space, text as size};
    let galley = painter.layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(size::SMALL),
        Color32::WHITE,
    );
    let pad = Vec2::new(space::S, space::XS);
    let box_size = galley.size() + 2. * pad;
    let mut min = at + Vec2::splat(space::XL);
    min.x = min.x.min(within.right() - box_size.x).max(within.left());
    min.y = min.y.min(within.bottom() - box_size.y).max(within.top());
    let r = Rect::from_min_size(min, box_size);
    painter.rect_filled(r, radius::CONTROL, Color32::from_black_alpha(180));
    painter.galley(r.min + pad, galley, Color32::WHITE);
}
