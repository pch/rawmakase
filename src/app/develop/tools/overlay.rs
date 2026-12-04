//! What the active tool draws over the photo (pins, spot circles, the brush cursor,
//! gradient handles), and which tool gets the pointer.
use crate::app::Editor;
use crate::app::develop::state::Tool;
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

/// A Lightroom pin: a small grey disc, filled darker when selected.
pub(in crate::app) fn pin(painter: &Painter, at: Pos2, selected: bool) {
    painter.circle_filled(at, 6., Color32::from_black_alpha(140));
    painter.circle_filled(
        at,
        4.5,
        if selected {
            Color32::from_gray(30)
        } else {
            Color32::from_gray(225)
        },
    );
    painter.circle_stroke(at, 4.5, Stroke::new(1.2, Color32::WHITE));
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
    let (s, c) = angle.sin_cos();
    let points: Vec<Pos2> = (0..72)
        .map(|i| {
            let t = i as f32 / 72. * std::f32::consts::TAU;
            let (x, y) = (t.cos() * radii.x, t.sin() * radii.y);
            center + Vec2::new(c * x - s * y, s * x + c * y)
        })
        .collect();
    painter.add(egui::Shape::closed_line(
        points.clone(),
        Stroke::new(width + 1.5, Color32::from_black_alpha(110)),
    ));
    painter.add(egui::Shape::closed_line(
        points,
        Stroke::new(width, Color32::from_white_alpha(230)),
    ));
}
/// The box a Color or Luminance Range is sampled from, as a white line with a
/// dark outline so it shows on any photo.
pub(in crate::app) fn sample_box(painter: &Painter, at: Rect) {
    let kind = egui::StrokeKind::Middle;
    painter.rect_stroke(
        at,
        0.,
        Stroke::new(2.5, Color32::from_black_alpha(110)),
        kind,
    );
    painter.rect_stroke(
        at,
        0.,
        Stroke::new(1., Color32::from_white_alpha(230)),
        kind,
    );
}
/// The brush cursor: the outer circle is the brush size, the inner one where the
/// feather starts.
pub(in crate::app) fn brush_cursor(painter: &Painter, at: Pos2, radius: f32, feather: f32) {
    ellipse(painter, at, Vec2::splat(radius), 0., 1.);
    if feather > 0.01 {
        ellipse(painter, at, Vec2::splat(radius * (1. - feather)), 0., 0.7);
    }
    painter.circle_filled(at, 1.5, Color32::WHITE);
}
/// A brush stroke along `points` (screen space) as Lightroom draws one: the outline of
/// everything within `radius` of the path, round at its ends and corners.
pub(in crate::app) fn stroke_outline(painter: &Painter, points: &[Pos2], radius: f32, width: f32) {
    let plain: Vec<[f32; 2]> = points.iter().map(|p| [p.x, p.y]).collect();
    let edges = crate::app::develop::tools::stroke_outline::outline(&plain, radius, 2.);
    // A brush too thin to outline shows as its path.
    if edges.is_empty() {
        match points {
            [] => {}
            [dot] => ellipse(painter, *dot, Vec2::splat(radius.max(1.5)), 0., width),
            _ => path(painter, points.to_vec(), Color32::from_white_alpha(230)),
        }
        return;
    }
    for [a, b] in &edges {
        painter.line_segment(
            [Pos2::new(a[0], a[1]), Pos2::new(b[0], b[1])],
            Stroke::new(width + 1.5, Color32::from_black_alpha(110)),
        );
    }
    for [a, b] in edges {
        painter.line_segment(
            [Pos2::new(a[0], a[1]), Pos2::new(b[0], b[1])],
            Stroke::new(width, Color32::from_white_alpha(230)),
        );
    }
}
/// A path drawn as a thin outlined line.
pub(in crate::app) fn path(painter: &Painter, points: Vec<Pos2>, color: Color32) {
    painter.add(egui::Shape::line(
        points.clone(),
        Stroke::new(2.5, Color32::from_black_alpha(110)),
    ));
    painter.add(egui::Shape::line(points, Stroke::new(1., color)));
}
/// A square handle, as on Lightroom's gradients.
pub(in crate::app) fn handle(painter: &Painter, at: Pos2, active: bool) {
    let r = Rect::from_center_size(at, Vec2::splat(if active { 9. } else { 7. }));
    painter.rect_filled(r.expand(1.), radius::SMALL, Color32::from_black_alpha(140));
    painter.rect_filled(r, radius::SMALL, Color32::WHITE);
}
/// A round handle, smaller than [`handle`], for a radial gradient's feather.
pub(in crate::app) fn feather_handle(painter: &Painter, at: Pos2, active: bool) {
    let r = if active { 4.5 } else { 3.5 };
    painter.circle_filled(at, r + 1., Color32::from_black_alpha(140));
    painter.circle_filled(at, r, Color32::WHITE);
}
/// The pointer where a drag turns the photo or a shape about `pivot`: a curved two-headed
/// arrow at `at`, bending around the pivot, as Lightroom shows. The system has
/// no such cursor, so it is drawn.
pub(in crate::app) fn turn_cursor(painter: &Painter, at: Pos2, pivot: Pos2) {
    const RADIUS: f32 = 13.;
    const SPAN: f32 = 0.75;
    let out = (at - pivot).normalized();
    let out = if out.is_finite() && out != Vec2::ZERO {
        out
    } else {
        Vec2::X
    };
    let centre = at - out * RADIUS;
    let base = out.y.atan2(out.x);
    let point = |a: f32| centre + Vec2::angled(a) * RADIUS;
    let arc: Vec<Pos2> = (0..=16)
        .map(|i| point(base - SPAN + 2. * SPAN * i as f32 / 16.))
        .collect();
    // Each head points along the arc, away from its middle.
    let head = |a: f32, way: f32| {
        let tip = point(a);
        let along = Vec2::angled(a + way * std::f32::consts::FRAC_PI_2);
        let side = Vec2::angled(a);
        vec![tip + along * 6., tip + side * 4.5, tip - side * 4.5]
    };
    let heads = [head(base + SPAN, 1.), head(base - SPAN, -1.)];
    let dark = Color32::from_black_alpha(160);
    painter.add(egui::Shape::line(arc.clone(), Stroke::new(4., dark)));
    for h in &heads {
        painter.add(egui::Shape::convex_polygon(
            h.clone(),
            dark,
            Stroke::new(1.5, dark),
        ));
    }
    painter.add(egui::Shape::line(arc, Stroke::new(2., Color32::WHITE)));
    for h in heads {
        painter.add(egui::Shape::convex_polygon(h, Color32::WHITE, Stroke::NONE));
    }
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
