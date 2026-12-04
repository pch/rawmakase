//! Window-free 2D vector tool overlay descriptors for Develop's viewport tools
//! (Crop, Guided Upright, Masks/Gradients, Retouch, Red Eye, Sample Points, and
//! Turn Cursor).
//!
//! Each tool builds plain geometry items in screen-space coordinates (`[f32; 2]`)
//! and unmultiplied RGBA colors (`[u8; 4]`) without depending on `egui`,
//! `eframe`, or any platform renderer. A frontend (such as `egui::Painter`,
//! CoreGraphics, or Canvas2D) translates [`OverlayScene::items`] into native
//! draw calls.
use crate::app::develop::tools::stroke_outline;

/// Unmultiplied sRGBA color `[r, g, b, a]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct Rgba(pub(in crate::app) [u8; 4]);

impl Rgba {
    pub(in crate::app) const WHITE: Self = Self([255, 255, 255, 255]);

    pub(in crate::app) const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b, 255])
    }

    pub(in crate::app) const fn gray(v: u8) -> Self {
        Self([v, v, v, 255])
    }

    pub(in crate::app) const fn black_alpha(a: u8) -> Self {
        Self([0, 0, 0, a])
    }

    pub(in crate::app) const fn white_alpha(a: u8) -> Self {
        Self([255, 255, 255, a])
    }

    /// Scales opacity by `factor` in `0.0..=1.0`, matching `Color32::gamma_multiply`
    /// on pure black/white alpha colors.
    pub(in crate::app) fn scale_alpha(self, factor: f32) -> Self {
        let a = ((self.0[3] as f32) * factor.clamp(0., 1.)).round() as u8;
        Self([self.0[0], self.0[1], self.0[2], a])
    }
}

/// Axis-aligned rectangle in screen points (`[left, top, right, bottom]`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct Rect2 {
    pub(in crate::app) min: [f32; 2],
    pub(in crate::app) max: [f32; 2],
}

impl Rect2 {
    pub(in crate::app) const fn from_min_max(min: [f32; 2], max: [f32; 2]) -> Self {
        Self { min, max }
    }

    pub(in crate::app) fn from_center_size(center: [f32; 2], size: [f32; 2]) -> Self {
        let half = [size[0] * 0.5, size[1] * 0.5];
        Self {
            min: [center[0] - half[0], center[1] - half[1]],
            max: [center[0] + half[0], center[1] + half[1]],
        }
    }

    pub(in crate::app) fn expand(self, by: f32) -> Self {
        Self {
            min: [self.min[0] - by, self.min[1] - by],
            max: [self.max[0] + by, self.max[1] + by],
        }
    }
}

/// Stroke placement relative to a rectangle's boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum StrokeAlign {
    Inside,
    Middle,
    Outside,
}

/// Stroke width (points) and color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct StrokeStyle {
    pub(in crate::app) width: f32,
    pub(in crate::app) color: Rgba,
}

impl StrokeStyle {
    pub(in crate::app) const fn new(width: f32, color: Rgba) -> Self {
        Self { width, color }
    }
}

/// One vector primitive in an [`OverlayScene`], emitted in back-to-front paint order.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum OverlayItem {
    Line {
        a: [f32; 2],
        b: [f32; 2],
        stroke: StrokeStyle,
    },
    Polyline {
        points: Vec<[f32; 2]>,
        closed: bool,
        stroke: StrokeStyle,
    },
    Polygon {
        points: Vec<[f32; 2]>,
        fill: Rgba,
        stroke: Option<StrokeStyle>,
    },
    Circle {
        center: [f32; 2],
        radius: f32,
        fill: Option<Rgba>,
        stroke: Option<StrokeStyle>,
    },
    Rect {
        rect: Rect2,
        corner_radius: f32,
        fill: Option<Rgba>,
        stroke: Option<(StrokeStyle, StrokeAlign)>,
    },
}

/// Corner radius for small tool handles (matches `design::radius::SMALL`).
const HANDLE_RADIUS: f32 = 2.;

/// Ordered list of vector primitives describing a Develop tool overlay.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct OverlayScene {
    pub(in crate::app) items: Vec<OverlayItem>,
}

impl OverlayScene {
    pub(in crate::app) fn new() -> Self {
        Self::default()
    }

    pub(in crate::app) fn line(&mut self, a: [f32; 2], b: [f32; 2], stroke: StrokeStyle) {
        self.items.push(OverlayItem::Line { a, b, stroke });
    }

    pub(in crate::app) fn polyline(
        &mut self,
        points: Vec<[f32; 2]>,
        closed: bool,
        stroke: StrokeStyle,
    ) {
        self.items.push(OverlayItem::Polyline {
            points,
            closed,
            stroke,
        });
    }

    pub(in crate::app) fn polygon(
        &mut self,
        points: Vec<[f32; 2]>,
        fill: Rgba,
        stroke: Option<StrokeStyle>,
    ) {
        self.items.push(OverlayItem::Polygon {
            points,
            fill,
            stroke,
        });
    }

    pub(in crate::app) fn circle_filled(&mut self, center: [f32; 2], radius: f32, fill: Rgba) {
        self.items.push(OverlayItem::Circle {
            center,
            radius,
            fill: Some(fill),
            stroke: None,
        });
    }

    pub(in crate::app) fn circle_stroke(
        &mut self,
        center: [f32; 2],
        radius: f32,
        stroke: StrokeStyle,
    ) {
        self.items.push(OverlayItem::Circle {
            center,
            radius,
            fill: None,
            stroke: Some(stroke),
        });
    }

    pub(in crate::app) fn rect_filled(&mut self, rect: Rect2, corner_radius: f32, fill: Rgba) {
        self.items.push(OverlayItem::Rect {
            rect,
            corner_radius,
            fill: Some(fill),
            stroke: None,
        });
    }

    pub(in crate::app) fn rect_stroke(
        &mut self,
        rect: Rect2,
        corner_radius: f32,
        stroke: StrokeStyle,
        align: StrokeAlign,
    ) {
        self.items.push(OverlayItem::Rect {
            rect,
            corner_radius,
            fill: None,
            stroke: Some((stroke, align)),
        });
    }

    /// A Lightroom pin: a small grey disc, filled darker when selected.
    pub(in crate::app) fn push_pin(&mut self, at: [f32; 2], selected: bool) {
        self.circle_filled(at, 6., Rgba::black_alpha(140));
        self.circle_filled(
            at,
            4.5,
            if selected {
                Rgba::gray(30)
            } else {
                Rgba::gray(225)
            },
        );
        self.circle_stroke(at, 4.5, StrokeStyle::new(1.2, Rgba::WHITE));
    }

    /// An ellipse with screen radii `radii`, rotated by `angle` radians, as a
    /// white line with a dark outline so it shows on any photo.
    pub(in crate::app) fn push_ellipse(
        &mut self,
        center: [f32; 2],
        radii: [f32; 2],
        angle: f32,
        width: f32,
    ) {
        let (s, c) = angle.sin_cos();
        let points: Vec<[f32; 2]> = (0..72)
            .map(|i| {
                let t = i as f32 / 72. * std::f32::consts::TAU;
                let (x, y) = (t.cos() * radii[0], t.sin() * radii[1]);
                [center[0] + c * x - s * y, center[1] + s * x + c * y]
            })
            .collect();
        self.push_closed_outline(points, width);
    }

    /// A closed polygon outline in white over a dark shadow stroke.
    pub(in crate::app) fn push_closed_outline(&mut self, points: Vec<[f32; 2]>, width: f32) {
        self.polyline(
            points.clone(),
            true,
            StrokeStyle::new(width + 1.5, Rgba::black_alpha(110)),
        );
        self.polyline(
            points,
            true,
            StrokeStyle::new(width, Rgba::white_alpha(230)),
        );
    }

    /// The box a Color or Luminance Range is sampled from.
    pub(in crate::app) fn push_sample_box(&mut self, rect: Rect2) {
        self.rect_stroke(
            rect,
            0.,
            StrokeStyle::new(2.5, Rgba::black_alpha(110)),
            StrokeAlign::Middle,
        );
        self.rect_stroke(
            rect,
            0.,
            StrokeStyle::new(1., Rgba::white_alpha(230)),
            StrokeAlign::Middle,
        );
    }

    /// The brush cursor: outer circle for brush size, inner circle for feather,
    /// and a centre dot.
    pub(in crate::app) fn push_brush_cursor(&mut self, at: [f32; 2], radius: f32, feather: f32) {
        self.push_ellipse(at, [radius, radius], 0., 1.);
        if feather > 0.01 {
            let inner = radius * (1. - feather);
            self.push_ellipse(at, [inner, inner], 0., 0.7);
        }
        self.circle_filled(at, 1.5, Rgba::WHITE);
    }

    /// A brush stroke outline along screen-space `points`.
    pub(in crate::app) fn push_stroke_outline(
        &mut self,
        points: &[[f32; 2]],
        radius: f32,
        width: f32,
    ) {
        let edges = stroke_outline::outline(points, radius, 2.);
        if edges.is_empty() {
            match points {
                [] => {}
                [dot] => {
                    let r = radius.max(1.5);
                    self.push_ellipse(*dot, [r, r], 0., width);
                }
                _ => self.push_path(points.to_vec(), Rgba::white_alpha(230)),
            }
            return;
        }
        for [a, b] in &edges {
            self.line(
                *a,
                *b,
                StrokeStyle::new(width + 1.5, Rgba::black_alpha(110)),
            );
        }
        for [a, b] in edges {
            self.line(a, b, StrokeStyle::new(width, Rgba::white_alpha(230)));
        }
    }

    /// A path drawn as a thin outlined line.
    pub(in crate::app) fn push_path(&mut self, points: Vec<[f32; 2]>, color: Rgba) {
        self.polyline(
            points.clone(),
            false,
            StrokeStyle::new(2.5, Rgba::black_alpha(110)),
        );
        self.polyline(points, false, StrokeStyle::new(1., color));
    }

    /// A square handle, as on Lightroom's crop frame and gradients.
    pub(in crate::app) fn push_handle(&mut self, at: [f32; 2], active: bool) {
        let side = if active { 9. } else { 7. };
        let r = Rect2::from_center_size(at, [side, side]);
        self.rect_filled(r.expand(1.), HANDLE_RADIUS, Rgba::black_alpha(140));
        self.rect_filled(r, HANDLE_RADIUS, Rgba::WHITE);
    }

    /// A round handle, smaller than [`Self::push_handle`], for a radial gradient's feather.
    pub(in crate::app) fn push_feather_handle(&mut self, at: [f32; 2], active: bool) {
        let r = if active { 4.5 } else { 3.5 };
        self.circle_filled(at, r + 1., Rgba::black_alpha(140));
        self.circle_filled(at, r, Rgba::WHITE);
    }

    /// The curved two-headed turn cursor at `at`, bending around `pivot`.
    pub(in crate::app) fn push_turn_cursor(&mut self, at: [f32; 2], pivot: [f32; 2]) {
        const RADIUS: f32 = 13.;
        const SPAN: f32 = 0.75;
        let dx = at[0] - pivot[0];
        let dy = at[1] - pivot[1];
        let len = dx.hypot(dy);
        let out = if len.is_finite() && len > 0. {
            [dx / len, dy / len]
        } else {
            [1., 0.]
        };
        let centre = [at[0] - out[0] * RADIUS, at[1] - out[1] * RADIUS];
        let base = out[1].atan2(out[0]);
        let point = |a: f32| {
            let (s, c) = a.sin_cos();
            [centre[0] + c * RADIUS, centre[1] + s * RADIUS]
        };
        let arc: Vec<[f32; 2]> = (0..=16)
            .map(|i| point(base - SPAN + 2. * SPAN * i as f32 / 16.))
            .collect();
        let head = |a: f32, way: f32| {
            let tip = point(a);
            let (as_, ac) = (a + way * std::f32::consts::FRAC_PI_2).sin_cos();
            let (ss, sc) = a.sin_cos();
            vec![
                [tip[0] + ac * 6., tip[1] + as_ * 6.],
                [tip[0] + sc * 4.5, tip[1] + ss * 4.5],
                [tip[0] - sc * 4.5, tip[1] - ss * 4.5],
            ]
        };
        let heads = [head(base + SPAN, 1.), head(base - SPAN, -1.)];
        let dark = Rgba::black_alpha(160);
        self.polyline(arc.clone(), false, StrokeStyle::new(4., dark));
        for h in &heads {
            self.polygon(h.clone(), dark, Some(StrokeStyle::new(1.5, dark)));
        }
        self.polyline(arc, false, StrokeStyle::new(2., Rgba::WHITE));
        for h in heads {
            self.polygon(h, Rgba::WHITE, None);
        }
    }

    /// A Guided Upright guide line with end markers.
    pub(in crate::app) fn push_guide_line(&mut self, a: [f32; 2], b: [f32; 2], selected: bool) {
        let color = if selected {
            Rgba::rgb(255, 214, 80)
        } else {
            Rgba::WHITE
        };
        self.line(a, b, StrokeStyle::new(3., Rgba::black_alpha(140)));
        self.line(a, b, StrokeStyle::new(1.2, color));
        for end in [a, b] {
            self.circle_filled(end, 4.5, Rgba::black_alpha(140));
            self.circle_filled(end, 3., color);
        }
    }

    /// A crosshair reticle centred on `at` (Red Eye tool).
    pub(in crate::app) fn push_crosshair(&mut self, at: [f32; 2]) {
        for (a, b) in [([-5., 0.], [5., 0.]), ([0., -5.], [0., 5.])] {
            let p0 = [at[0] + a[0], at[1] + a[1]];
            let p1 = [at[0] + b[0], at[1] + b[1]];
            self.line(p0, p1, StrokeStyle::new(2.5, Rgba::black_alpha(110)));
            self.line(p0, p1, StrokeStyle::new(1., Rgba::WHITE));
        }
    }

    /// A Red Eye catchlight ring at `at`.
    pub(in crate::app) fn push_catchlight(&mut self, at: [f32; 2]) {
        self.circle_stroke(at, 4., StrokeStyle::new(2.5, Rgba::black_alpha(110)));
        self.circle_stroke(at, 4., StrokeStyle::new(1., Rgba::WHITE));
    }

    /// A sample-point ring with four outward ticks at opacity `strength`.
    pub(in crate::app) fn push_sample_point_ring(
        &mut self,
        at: [f32; 2],
        radius: f32,
        strength: f32,
    ) {
        let dark = Rgba::black_alpha(140).scale_alpha(strength);
        let light = Rgba::white_alpha(235).scale_alpha(strength);
        let tick = radius * 0.6 + 2.;
        let ticks = [[1., 0.], [-1., 0.], [0., 1.], [0., -1.]].map(|axis| {
            let start = [
                at[0] + axis[0] * (radius + 1.),
                at[1] + axis[1] * (radius + 1.),
            ];
            let end = [
                at[0] + axis[0] * (radius + 1. + tick),
                at[1] + axis[1] * (radius + 1. + tick),
            ];
            (start, end)
        });
        for (width, ink) in [(2.5, dark), (1., light)] {
            self.circle_stroke(at, radius, StrokeStyle::new(width, ink));
            for (a, b) in ticks {
                self.line(a, b, StrokeStyle::new(width, ink));
            }
        }
    }

    /// The Crop tool's shaded surround and white/dark frame around `crop`
    /// inside `photo`.
    pub(in crate::app) fn push_crop_frame(&mut self, photo: Rect2, crop: Rect2) {
        let shade = Rgba::black_alpha(140);
        for band in [
            Rect2::from_min_max(photo.min, [photo.max[0], crop.min[1]]),
            Rect2::from_min_max([photo.min[0], crop.max[1]], photo.max),
            Rect2::from_min_max([photo.min[0], crop.min[1]], [crop.min[0], crop.max[1]]),
            Rect2::from_min_max([crop.max[0], crop.min[1]], [photo.max[0], crop.max[1]]),
        ] {
            self.rect_filled(band, 0., shade);
        }
        self.rect_stroke(
            crop,
            0.,
            StrokeStyle::new(1., Rgba::black_alpha(110)),
            StrokeAlign::Outside,
        );
        self.rect_stroke(
            crop,
            0.,
            StrokeStyle::new(1., Rgba::WHITE),
            StrokeAlign::Inside,
        );
    }

    /// Crop or Guided Upright overlay guide lines relative to `origin`.
    pub(in crate::app) fn push_guide_grid(
        &mut self,
        origin: [f32; 2],
        lines: &[Vec<[f32; 2]>],
        alpha: u8,
    ) {
        let stroke = StrokeStyle::new(1., Rgba::white_alpha(alpha));
        for line in lines {
            let points = line
                .iter()
                .map(|p| [origin[0] + p[0], origin[1] + p[1]])
                .collect();
            self.polyline(points, false, stroke);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_cursor_emits_17_point_arc_centred_on_pivot_when_coincident() {
        let mut scene = OverlayScene::new();
        scene.push_turn_cursor([100., 50.], [100., 50.]);
        let arcs: Vec<&Vec<[f32; 2]>> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                OverlayItem::Polyline {
                    points,
                    closed: false,
                    ..
                } => Some(points),
                _ => None,
            })
            .collect();
        assert_eq!(arcs.len(), 2, "dark shadow and white arc");
        for arc in arcs {
            assert_eq!(arc.len(), 17);
            assert!((arc[8][0] - 100.).abs() < 1e-4);
            assert!((arc[8][1] - 50.).abs() < 1e-4);
        }
    }

    #[test]
    fn crop_frame_emits_four_shade_bands_and_dual_border() {
        let mut scene = OverlayScene::new();
        scene.push_crop_frame(
            Rect2::from_min_max([0., 0.], [200., 100.]),
            Rect2::from_min_max([20., 10.], [180., 90.]),
        );
        assert_eq!(scene.items.len(), 6);
        assert!(matches!(
            scene.items[4],
            OverlayItem::Rect {
                stroke: Some((_, StrokeAlign::Outside)),
                ..
            }
        ));
        assert!(matches!(
            scene.items[5],
            OverlayItem::Rect {
                stroke: Some((_, StrokeAlign::Inside)),
                ..
            }
        ));
    }

    #[test]
    fn sample_point_ring_emits_dark_and_light_passes_scaled_by_strength() {
        let mut scene = OverlayScene::new();
        scene.push_sample_point_ring([50., 60.], 6., 0.5);
        // 2 passes × (1 circle + 4 ticks) = 10 items.
        assert_eq!(scene.items.len(), 10);
        match &scene.items[0] {
            OverlayItem::Circle {
                stroke: Some(s), ..
            } => assert_eq!(s.color, Rgba::black_alpha(70)),
            other => panic!("expected dark circle, got {other:?}"),
        }
        match &scene.items[5] {
            OverlayItem::Circle {
                stroke: Some(s), ..
            } => assert_eq!(s.color, Rgba::white_alpha(118)),
            other => panic!("expected light circle, got {other:?}"),
        }
    }

    #[test]
    fn pin_guide_and_brush_cursor_emit_expected_primitives() {
        let mut pin = OverlayScene::new();
        pin.push_pin([10., 20.], true);
        assert_eq!(pin.items.len(), 3);

        let mut guide = OverlayScene::new();
        guide.push_guide_line([0., 0.], [100., 50.], true);
        assert_eq!(guide.items.len(), 6);

        let mut brush = OverlayScene::new();
        brush.push_brush_cursor([40., 40.], 20., 0.5);
        // Outer ellipse (2) + inner feather ellipse (2) + center dot (1).
        assert_eq!(brush.items.len(), 5);
    }
}
