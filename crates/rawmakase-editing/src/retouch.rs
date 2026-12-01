//! The Remove tool's brush (Heal and Clone), apart from whatever draws it: the
//! settings new spots are made with, what `[`, `]` and the mouse wheel do to
//! them and to the selected spot ([`crate::steps`]), and the dabs a drag
//! paints. The spots' limits and defaults, and where a spot copies from when
//! no source is found, are the model's
//! ([`model::retouch`](rawmakase_model::model::retouch)); finding a source
//! in the photo's pixels is the engine's.
//!
//! Positions are image-space `[f32; 2]` points, `[x, y]` with y down, 0–1
//! across the oriented photo; sizes are fractions of its long edge.
use crate::steps::{Adjust, Steps};
use rawmakase_model::model::image_frame::LongEdge;
use rawmakase_model::model::retouch::{
    self, DEFAULT_FEATHER, DEFAULT_OPACITY, DEFAULT_SIZE, MAX_POINTS, RetouchMode, RetouchOp,
    RetouchShape,
};

/// The brush new spots are made with: Lightroom's Mode, Size, Feather and
/// Opacity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    pub mode: RetouchMode,
    /// A fraction of the long edge, normally within [`retouch::MIN_SIZE`]
    /// and [`retouch::MAX_SIZE`], where [`Brush::step`] keeps it. A front
    /// end that copies a selected spot's size in can give it any a spot may
    /// have.
    pub size: f32,
    /// 0–1 of the size.
    pub feather: f32,
    /// 0–1.
    pub opacity: f32,
}
impl Default for Brush {
    fn default() -> Self {
        Self {
            mode: RetouchMode::Heal,
            size: DEFAULT_SIZE,
            feather: DEFAULT_FEATHER,
            opacity: DEFAULT_OPACITY,
        }
    }
}
impl Brush {
    /// A spot of this brush centred at `center`, copying from `offset` away
    /// (source minus destination, image space).
    pub fn spot(&self, center: [f32; 2], offset: [f32; 2]) -> RetouchOp {
        RetouchOp {
            mode: self.mode,
            shape: RetouchShape::Spot {
                center,
                radius: self.size,
            },
            feather: self.feather,
            opacity: self.opacity,
            offset,
            patch: None,
        }
    }
    /// A brushed area of this brush along `stroke`'s dabs, copying from
    /// `offset` away.
    pub fn brushed(&self, stroke: Stroke, offset: [f32; 2]) -> RetouchOp {
        RetouchOp {
            mode: self.mode,
            shape: RetouchShape::Brush {
                points: stroke.dabs.into(),
                radius: self.size,
            },
            feather: self.feather,
            opacity: self.opacity,
            offset,
            patch: None,
        }
    }
    /// What `[`, `]` or the wheel does: steps this brush's Size or Feather,
    /// and `selected`'s, the selected spot's, when there is one. A Generate
    /// spot keeps the size its patch was made for; its Feather steps.
    pub fn step(&mut self, adjust: Adjust, steps: Steps, selected: Option<&mut RetouchOp>) {
        match adjust {
            Adjust::Size => {
                self.size = retouch::clamp_size(steps.scale(self.size));
                if let Some(op) = selected.filter(|op| !op.is_generated()) {
                    op.set_radius(retouch::clamp_size(steps.scale(op.radius())));
                }
            }
            Adjust::Feather => {
                self.feather = steps.feather(self.feather);
                if let Some(op) = selected {
                    op.feather = steps.feather(op.feather);
                }
            }
        }
    }
}

/// How far apart a stroke's dabs are, as a fraction of the brush's size.
const SPACING: f32 = 0.25;

/// A brushed area being painted: its dabs in image space, in the order the
/// drag laid them, each at least a quarter of the brush's size from the one
/// before, and at most [`MAX_POINTS`].
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    dabs: Vec<[f32; 2]>,
}
impl Stroke {
    /// A stroke whose first dab is where the drag started.
    pub fn new(at: [f32; 2]) -> Self {
        Self { dabs: vec![at] }
    }
    /// The drag moved to `at`: a dab goes there when it lies at least a
    /// quarter of `size` (a fraction of the long edge) from the last,
    /// measured in the photo's long-edge units `units`
    /// ([`ImageFrame::long_edges`](rawmakase_model::model::image_frame::ImageFrame::long_edges)),
    /// and the stroke has room for it.
    pub fn drag_to(&mut self, at: [f32; 2], size: f32, units: LongEdge) {
        let spacing = size * SPACING;
        let last = self.dabs[self.dabs.len() - 1];
        let [dx, dy] = units.to([at[0] - last[0], at[1] - last[1]]);
        if dx.hypot(dy) >= spacing && self.dabs.len() < MAX_POINTS {
            self.dabs.push(at);
        }
    }
    /// The dabs so far: never empty.
    pub fn dabs(&self) -> &[[f32; 2]] {
        &self.dabs
    }
    pub fn into_dabs(self) -> Vec<[f32; 2]> {
        self.dabs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawmakase_model::model::retouch::{MAX_SIZE, MIN_SIZE};

    fn spot(mode: RetouchMode, radius: f32) -> RetouchOp {
        RetouchOp {
            mode,
            shape: RetouchShape::Spot {
                center: [0.5, 0.5],
                radius,
            },
            feather: 0.5,
            opacity: 1.,
            offset: [0.1, 0.],
            patch: None,
        }
    }

    #[test]
    fn a_new_spot_takes_the_brush() {
        let brush = Brush {
            mode: RetouchMode::Clone,
            size: 0.03,
            feather: 0.2,
            opacity: 0.7,
        };
        let op = brush.spot([0.25, 0.5], [0.1, 0.]);
        assert_eq!(
            op,
            RetouchOp {
                mode: RetouchMode::Clone,
                shape: RetouchShape::Spot {
                    center: [0.25, 0.5],
                    radius: 0.03,
                },
                feather: 0.2,
                opacity: 0.7,
                offset: [0.1, 0.],
                patch: None,
            }
        );
        let area = brush.brushed(Stroke::new([0.2, 0.1]), [0., 0.2]);
        assert_eq!(area.radius(), 0.03);
        assert_eq!(area.pin(), [0.2, 0.1]);
        assert_eq!((area.feather, area.opacity), (0.2, 0.7));
        assert_eq!(
            Brush::default(),
            Brush {
                mode: RetouchMode::Heal,
                size: 0.012,
                feather: 0.5,
                opacity: 1.,
            }
        );
    }

    #[test]
    fn steps_size_the_brush_and_the_selected_spot_within_the_sizes() {
        let mut brush = Brush::default();
        let mut op = spot(RetouchMode::Heal, 0.02);
        brush.step(Adjust::Size, Steps::Larger, Some(&mut op));
        assert_eq!(brush.size, 0.012 * 1.15);
        assert_eq!(op.radius(), 0.02 * 1.15);
        brush.step(Adjust::Size, Steps::Notches(-40.), Some(&mut op));
        assert_eq!((brush.size, op.radius()), (0.001, 0.001));
        brush.step(Adjust::Size, Steps::Notches(40.), None);
        assert_eq!(brush.size, 0.25);
        brush.step(Adjust::Feather, Steps::Smaller, Some(&mut op));
        assert_eq!((brush.feather, op.feather), (0.5 - 0.1, 0.5 - 0.1));
        brush.step(Adjust::Feather, Steps::Notches(20.), Some(&mut op));
        assert_eq!((brush.feather, op.feather), (1., 1.));
        // A Generate spot keeps its size, and its Feather steps.
        let mut generated = spot(RetouchMode::Generate, 0.02);
        brush.step(Adjust::Size, Steps::Smaller, Some(&mut generated));
        assert_eq!(generated.radius(), 0.02);
        brush.step(Adjust::Feather, Steps::Smaller, Some(&mut generated));
        assert_eq!(generated.feather, 0.5 - 0.1);
    }

    #[test]
    fn notches_that_are_not_a_number_leave_the_brush_and_spot_valid() {
        let mut brush = Brush::default();
        let mut op = spot(RetouchMode::Heal, 0.02);
        for adjust in [Adjust::Size, Adjust::Feather] {
            brush.step(adjust, Steps::Notches(f32::NAN), Some(&mut op));
        }
        assert_eq!(brush, Brush::default());
        assert_eq!((op.radius(), op.feather), (0.02, 0.5));
        op.validate().unwrap();
        // Infinite notches step to the limits, as they always have.
        brush.step(Adjust::Size, Steps::Notches(f32::INFINITY), Some(&mut op));
        assert_eq!((brush.size, op.radius()), (MAX_SIZE, MAX_SIZE));
        brush.step(
            Adjust::Size,
            Steps::Notches(f32::NEG_INFINITY),
            Some(&mut op),
        );
        assert_eq!((brush.size, op.radius()), (MIN_SIZE, MIN_SIZE));
    }

    #[test]
    fn a_stroke_lays_dabs_a_quarter_of_the_size_apart_in_long_edge_units() {
        // A 3:2 photo: a long edge is 1 across and 1.5 down.
        let mut stroke = Stroke::new([0.5, 0.5]);
        stroke.drag_to([0.5 + 0.024, 0.5], 0.1, LongEdge::new(1.5));
        assert_eq!(stroke.dabs().len(), 1, "short of a quarter of 0.1");
        stroke.drag_to([0.5 + 0.026, 0.5], 0.1, LongEdge::new(1.5));
        assert_eq!(stroke.dabs().len(), 2);
        // 0.036 down is 0.024 long edges, short of 0.025; 0.038 is past it.
        stroke.drag_to([0.526, 0.5 + 0.036], 0.1, LongEdge::new(1.5));
        assert_eq!(stroke.dabs().len(), 2);
        stroke.drag_to([0.526, 0.5 + 0.038], 0.1, LongEdge::new(1.5));
        assert_eq!(stroke.dabs().len(), 3);
        // Upright, a long edge is 1 down and 1.5 across.
        let mut upright = Stroke::new([0.5, 0.5]);
        upright.drag_to([0.5 + 0.026, 0.5], 0.1, LongEdge::new(2. / 3.));
        assert_eq!(upright.dabs().len(), 1);
        upright.drag_to([0.5 + 0.0376, 0.5], 0.1, LongEdge::new(2. / 3.));
        assert_eq!(upright.into_dabs(), [[0.5, 0.5], [0.5 + 0.0376, 0.5]]);
    }

    /// The step from the last dab is measured with [`LongEdge::to`], the
    /// frame's own conversion, not a copy of it: on a 3:2 photo, `0.0100004`
    /// down is `0.006666939` long edges, which dividing by the aspect, as the
    /// copy did, made one bit shorter.
    #[test]
    fn a_stroke_measures_its_spacing_in_long_edge_units() {
        let units = LongEdge::new(1.5);
        let at = [0.5, 0.5100004];
        let size = 0.026667755f32;
        let [dx, dy] = units.to([0., at[1] - 0.5]);
        assert_eq!(dx.hypot(dy), size * 0.25);
        let mut stroke = Stroke::new([0.5, 0.5]);
        stroke.drag_to(at, size, units);
        assert_eq!(stroke.dabs(), [[0.5, 0.5], at]);
    }

    #[test]
    fn a_stroke_stops_at_the_longest_path_kept() {
        let mut stroke = Stroke::new([0., 0.]);
        for i in 1..MAX_POINTS + 10 {
            stroke.drag_to([i as f32 * 0.001, 0.], 0.001, LongEdge::new(1.));
        }
        assert_eq!(stroke.dabs().len(), MAX_POINTS);
    }
}
