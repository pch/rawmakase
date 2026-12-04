//! The brush stroke being painted, drawn over the photo as it is painted.
//!
//! The stroke goes into the edit at every step of the drag, but its coverage
//! shows only once a render with it arrives, which, while the mask overlay
//! shows, is a CPU render. This draws the stroke's own coverage in the
//! overlay's color in the meantime, at screen resolution, by the committed
//! stroke's rule ([`LiveStroke`]). Each new segment updates only the pixels it
//! reaches, and only that rectangle is uploaded again by the UI texture
//! adapter. It is a preview over the render and nothing else: the edit, History
//! and XMP never see it.
use crate::app::image_buffer::{Rect2, RgbaBuffer};
use crate::develop::masks::LiveStroke;
use crate::model::image_frame::LongEdge;
use crate::model::masks::BrushStroke;
use std::sync::atomic::{AtomicU64, Ordering};

/// The longest side of the buffer, in pixels.
const MAX_SIDE: f32 = 2048.;
/// The most buffer pixels across the brush's radius: a large brush is drawn
/// coarser, which its smooth edge hides, so a step costs about the same
/// whatever the brush's size.
const MAX_RADIUS: f32 = 64.;

static NEXT_BRUSH_ID: AtomicU64 = AtomicU64::new(1);

/// Where the stroke is in the edit: mask, component and stroke.
pub(in crate::app) type StrokeAt = (usize, usize, usize);

/// How the view maps the photo, as the buffer was laid out for it.
#[derive(Clone, Copy, PartialEq)]
struct Layout {
    /// The buffer's place on the screen, in points: the part of the photo in
    /// view.
    rect: Rect2,
    size: [usize; 2],
    /// Image-space positions of three of its corners, which change with the
    /// crop, the zoom and the pan.
    corners: [[f32; 2]; 3],
}

pub(in crate::app) struct LiveBrush {
    id: u64,
    at: StrokeAt,
    /// The stroke's path as painted, in image space.
    points: Vec<[f32; 2]>,
    line: LiveStroke,
    space: LongEdge,
    /// Points of `line` whose segments are in the buffer.
    applied: usize,
    layout: Option<Layout>,
    /// Incremented whenever the layout is recreated so the UI texture adapter
    /// replaces its GPU texture cleanly instead of applying a partial update to
    /// an earlier buffer.
    layout_generation: u64,
    /// Each pixel's squared distance to the path (long-edge units).
    nearest: Vec<f32>,
    /// Each pixel's long-edge position, worked out the first time a segment
    /// reaches it; NaN until then.
    positions: Vec<[f32; 2]>,
    image: RgbaBuffer,
    /// The pixels changed since the last upload: left, top, right, bottom.
    dirty: Option<[usize; 4]>,
    /// The drag has ended: dropped once a render shows the whole stroke.
    ended: bool,
    /// The render shown has the stroke as it is now.
    rendered: bool,
}

impl LiveBrush {
    /// Starts showing `stroke`, at `at` in the edit.
    pub(in crate::app) fn new(at: StrokeAt, stroke: &BrushStroke, space: LongEdge) -> Self {
        Self {
            id: NEXT_BRUSH_ID.fetch_add(1, Ordering::Relaxed),
            at,
            points: stroke.points.to_vec(),
            line: LiveStroke::new(stroke, space),
            space,
            applied: 0,
            layout: None,
            layout_generation: 0,
            nearest: Vec::new(),
            positions: Vec::new(),
            image: RgbaBuffer::empty(),
            dirty: None,
            ended: false,
            rendered: false,
        }
    }
    pub(in crate::app) fn id(&self) -> u64 {
        self.id
    }
    pub(in crate::app) fn layout_generation(&self) -> u64 {
        self.layout_generation
    }
    pub(in crate::app) fn at(&self) -> StrokeAt {
        self.at
    }
    pub(in crate::app) fn points(&self) -> &[[f32; 2]] {
        &self.points
    }
    /// Takes the path's new points, `points` being all of it so far.
    pub(in crate::app) fn follow(&mut self, points: &[[f32; 2]]) {
        if points.len() > self.points.len() && points.starts_with(&self.points) {
            for p in &points[self.points.len()..] {
                self.line.push(*p);
            }
            self.points.extend_from_slice(&points[self.points.len()..]);
            self.rendered = false;
        }
    }
    /// A render is shown: whether it has the whole stroke as painted, given
    /// the stroke in its recipe.
    pub(in crate::app) fn render_shown(&mut self, stroke: Option<&BrushStroke>) {
        self.rendered = stroke.is_some_and(|s| *s.points == *self.points);
    }
    /// Whether to let it go: the drag has ended and a render shows the stroke.
    pub(in crate::app) fn done(&self) -> bool {
        self.ended && self.rendered
    }
    /// The drag has ended: only the UI adapter's GPU texture is kept, until a
    /// render shows the stroke.
    pub(in crate::app) fn finish(&mut self) {
        self.ended = true;
        self.nearest = Vec::new();
        self.positions = Vec::new();
        self.image = RgbaBuffer::empty();
        self.dirty = None;
    }
    /// Whether the view is still the one a finished stroke was laid out for;
    /// once the view changes it can't be laid out again.
    pub(in crate::app) fn matches_view(
        &self,
        visible: Rect2,
        to_image: &impl Fn([f32; 2]) -> [f32; 2],
    ) -> bool {
        let Some(layout) = self.layout else {
            return false;
        };
        let corners = [
            visible.left_top(),
            visible.right_top(),
            visible.left_bottom(),
        ]
        .map(to_image);
        layout.rect == visible && layout.corners == corners
    }
    /// Brings the CPU buffer up to date for the view (`visible`, the part of
    /// the photo on screen, in points; `to_image` and `to_screen` map between
    /// the screen and image space; `radius_on_screen` is a long-edge radius at
    /// an image position, in points). Returns `false` when `visible` is empty.
    pub(in crate::app) fn update(
        &mut self,
        pixels_per_point: f32,
        visible: Rect2,
        to_image: &impl Fn([f32; 2]) -> [f32; 2],
        to_screen: &impl Fn([f32; 2]) -> [f32; 2],
        radius_on_screen: &impl Fn([f32; 2], f32) -> f32,
        rgb: [u8; 3],
    ) -> bool {
        if visible.width() < 1. || visible.height() < 1. {
            return false;
        }
        let scale = (pixels_per_point * visible.width())
            .max(pixels_per_point * visible.height())
            .max(1.);
        let brush = radius_on_screen(self.points[0], self.line.radius()).max(1.);
        let k = (pixels_per_point * (MAX_SIDE / scale).min(1.)).min(MAX_RADIUS / brush);
        let size = [
            ((visible.width() * k).ceil() as usize).max(1),
            ((visible.height() * k).ceil() as usize).max(1),
        ];
        let layout = Layout {
            rect: visible,
            size,
            corners: [
                visible.left_top(),
                visible.right_top(),
                visible.left_bottom(),
            ]
            .map(to_image),
        };
        if self.layout != Some(layout) {
            // Laid out again for the new view: every segment again.
            self.layout = Some(layout);
            self.layout_generation += 1;
            let n = size[0] * size[1];
            self.nearest = vec![f32::INFINITY; n];
            self.positions = vec![[f32::NAN; 2]; n];
            self.image = RgbaBuffer::transparent(size);
            self.applied = 0;
            self.dirty = None;
        }
        let cell = [
            visible.width() / size[0] as f32,
            visible.height() / size[1] as f32,
        ];
        let from = self.applied.saturating_sub(1);
        for i in from..self.line.segments() {
            let a = self.points[i];
            let b = *self.points.get(i + 1).unwrap_or(&a);
            // A little past the brush's edge on screen, as the mapping may bend.
            let reach = radius_on_screen(a, self.line.radius())
                .max(radius_on_screen(b, self.line.radius()))
                * 1.1
                + 2.;
            let box_ = Rect2::from_two_pos(to_screen(a), to_screen(b)).expand(reach);
            self.paint_segment(i, box_, visible, cell, to_image, rgb);
        }
        self.applied = self.line.points();
        true
    }
    /// Lowers the distances of the pixels in `box_` (points) to segment `i`.
    fn paint_segment(
        &mut self,
        i: usize,
        box_: Rect2,
        visible: Rect2,
        cell: [f32; 2],
        to_image: &impl Fn([f32; 2]) -> [f32; 2],
        [r, g, b]: [u8; 3],
    ) {
        let [w, h] = self.image.size();
        let column = |x: f32| ((x - visible.left()) / cell[0]).floor().clamp(0., w as f32) as usize;
        let row = |y: f32| ((y - visible.top()) / cell[1]).floor().clamp(0., h as f32) as usize;
        let (x0, x1) = (column(box_.left()), (column(box_.right()) + 1).min(w));
        let (y0, y1) = (row(box_.top()), (row(box_.bottom()) + 1).min(h));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for y in y0..y1 {
            for x in x0..x1 {
                let at = y * w + x;
                if self.positions[at][0].is_nan() {
                    let centre = [
                        visible.left() + (x as f32 + 0.5) * cell[0],
                        visible.top() + (y as f32 + 0.5) * cell[1],
                    ];
                    self.positions[at] = self.space.to(to_image(centre));
                }
                let d2 = self.line.to_segment(i, self.positions[at]);
                if d2 < self.nearest[at] {
                    self.nearest[at] = d2;
                    let alpha = self.alpha(d2);
                    self.image.set_pixel(at, [r, g, b, alpha]);
                }
            }
        }
        self.dirty = Some(match self.dirty {
            Some([l, t, rr, bb]) => [l.min(x0), t.min(y0), rr.max(x1), bb.max(y1)],
            None => [x0, y0, x1, y1],
        });
    }
    /// The stroke's coverage at squared distance `d2`, or what an erasing
    /// stroke takes away there, as 8-bit alpha.
    pub(in crate::app) fn alpha(&self, d2: f32) -> u8 {
        let v = if self.line.erases() {
            self.line.erased(d2)
        } else {
            self.line.coverage(d2)
        };
        (v * 255.).round() as u8
    }
    /// Takes the pixel rectangle modified since the last GPU upload.
    pub(in crate::app) fn take_dirty(&mut self) -> Option<[usize; 4]> {
        self.dirty.take()
    }
    /// The CPU RGBA buffer backing the live stroke until [`Self::finish`].
    pub(in crate::app) fn image(&self) -> &RgbaBuffer {
        &self.image
    }
    /// The buffer's coverage (0–1) at pixel `x`, `y`, for tests.
    #[cfg(test)]
    pub(in crate::app) fn coverage_at(&self, x: usize, y: usize) -> f32 {
        let d2 = self.nearest[y * self.image.size()[0] + x];
        if self.line.erases() {
            self.line.erased(d2)
        } else {
            self.line.coverage(d2)
        }
    }
    #[cfg(test)]
    pub(in crate::app) fn size(&self) -> [usize; 2] {
        self.image.size()
    }
}
