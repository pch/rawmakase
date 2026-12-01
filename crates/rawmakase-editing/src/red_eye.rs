//! The Red Eye tool, apart from whatever draws it: the type the Type menu shows
//! and a new correction gets, the circle a click looks for a pupil within, with
//! its sizes, which `[`, `]` and the mouse wheel step ([`crate::steps`]), and
//! what a click ([`click`]) and a drag ([`CorrectionDrag`]) on the photo do.
//! The circle is the tool's, never stored. What a new correction takes from the
//! selected one, the largest pupil and the correction limit are the model's
//! ([`model::red_eye`](rawmakase_model::model::red_eye)); finding the pupil in
//! the photo's pixels is the engine's.
//!
//! The circle's radius is a fraction of the photo's long edge.
use crate::steps::Steps;
use rawmakase_model::model::image_frame::LongEdge;
use rawmakase_model::model::red_eye::{EyeType, MAX_RADIUS, RedEyeOp};

/// The click circle's radius until the user sizes it, and the smallest it is
/// sized to. The largest is the model's [`MAX_RADIUS`], the largest a pupil
/// can be.
pub const DEFAULT_CIRCLE: f32 = 0.02;
pub const MIN_CIRCLE: f32 = 0.002;

/// `radius` kept within the circle's sizes, [`MIN_CIRCLE`] to [`MAX_RADIUS`].
pub fn clamp_circle(radius: f32) -> f32 {
    radius.clamp(MIN_CIRCLE, MAX_RADIUS)
}

/// The type the Type menu shows, which a new correction gets: the selected
/// correction's, or with none selected `chosen`, the type last chosen.
pub fn shown_type(chosen: EyeType, selected: Option<&RedEyeOp>) -> EyeType {
    selected.map_or(chosen, |op| EyeType::of(op.kind))
}

/// The click circle's `radius` stepped by `[`, `]` or the wheel, within the
/// circle's sizes.
pub fn step_circle(radius: f32, steps: Steps) -> f32 {
    clamp_circle(steps.scale(radius))
}

/// How far from a click to look for a pupil, for a circle of `radius`: no
/// farther than the largest pupil a correction can have.
pub fn search_radius(radius: f32) -> f32 {
    radius.min(MAX_RADIUS)
}

/// What a press or a click on the photo is on, as the front end's hit test
/// finds it: the selected pet eye's catchlight handle, which can lie outside
/// its ellipse and comes first, or a correction (an index into the photo's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Catchlight,
    Correction(usize),
}

/// What a click does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    /// On the catchlight: nothing.
    Nothing,
    /// On a correction: it is selected.
    Select(usize),
    /// Off every correction: one is added for the pupil around the click.
    Add,
}

/// What a click on `target` does.
pub fn click(target: Option<Target>) -> Click {
    match target {
        Some(Target::Catchlight) => Click::Nothing,
        Some(Target::Correction(i)) => Click::Select(i),
        None => Click::Add,
    }
}

/// A drag on the photo in progress, which a front end keeps between pointer
/// events. It doesn't know which correction it moves: the front end applies
/// it to the selected one, and drops it when the selection changes some other
/// way.
#[derive(Clone, Debug)]
pub struct CorrectionDrag {
    kind: DragKind,
}
#[derive(Clone, Debug)]
enum DragKind {
    /// Begun off every correction: one is placed where it began, on release.
    Place([f32; 2]),
    /// Moving the selected correction, from the pointer's image-space position
    /// at the press and the correction then.
    Move { start: [f32; 2], original: RedEyeOp },
    /// Placing the selected pet eye's catchlight.
    Catchlight,
}
impl CorrectionDrag {
    /// The drag a press at image-space `at` on `target` starts, among the
    /// photo's corrections `ops`. A correction pressed is selected (the front
    /// end selects it) and moves with the drag; the catchlight follows the
    /// pointer; a press off every correction places one where it began, on
    /// release, at the circle's size and not the drag's, as in Lightroom.
    ///
    /// # Panics
    ///
    /// When `target` is not a correction of `ops`.
    pub fn pressed(ops: &[RedEyeOp], target: Option<Target>, at: [f32; 2]) -> Self {
        let kind = match target {
            Some(Target::Catchlight) => DragKind::Catchlight,
            Some(Target::Correction(i)) => DragKind::Move {
                start: at,
                original: ops[i].clone(),
            },
            None => DragKind::Place(at),
        };
        Self { kind }
    }
    /// Where a correction is to be placed on release, for a drag begun off
    /// every correction; the front end can draw the circle there meanwhile.
    pub fn placing(&self) -> Option<[f32; 2]> {
        match self.kind {
            DragKind::Place(at) => Some(at),
            _ => None,
        }
    }
    /// The pointer is now at image-space `at`, on a photo of long-edge units
    /// `units`: `selected`, the selected correction, is moved by the pointer's
    /// travel since the press, or its catchlight placed under the pointer,
    /// kept within the pupil. A drag that places a correction changes nothing
    /// until release ([`Self::placing`]), and leaves `selected` alone.
    pub fn update(&self, at: [f32; 2], units: LongEdge, selected: &mut RedEyeOp) {
        match &self.kind {
            DragKind::Place(_) => {}
            DragKind::Move { start, original } => {
                let mut op = original.clone();
                op.translate([at[0] - start[0], at[1] - start[1]]);
                *selected = op;
            }
            DragKind::Catchlight => selected.set_catchlight(at, units),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawmakase_model::model::red_eye::EyeKind;

    #[test]
    fn the_type_shown_is_the_selected_correction_s() {
        let pet = RedEyeOp::new(EyeType::Pet.new_kind(), [0.5, 0.5], [0.01, 0.01], 0., None);
        assert_eq!(shown_type(EyeType::Red, Some(&pet)), EyeType::Pet);
        assert_eq!(shown_type(EyeType::Red, None), EyeType::Red);
        let red = RedEyeOp {
            kind: EyeKind::Red,
            ..pet
        };
        assert_eq!(shown_type(EyeType::Pet, Some(&red)), EyeType::Red);
    }

    #[test]
    fn the_circle_steps_within_its_sizes() {
        let larger = step_circle(DEFAULT_CIRCLE, Steps::Larger);
        assert_eq!(larger.to_bits(), (DEFAULT_CIRCLE * 1.15).to_bits());
        let smaller = step_circle(DEFAULT_CIRCLE, Steps::Smaller);
        assert_eq!(smaller.to_bits(), (DEFAULT_CIRCLE * (1. / 1.15)).to_bits());
        assert_eq!(step_circle(0.2, Steps::Notches(10.)), MAX_RADIUS);
        assert_eq!(step_circle(0.003, Steps::Notches(-10.)), MIN_CIRCLE);
        assert_eq!(clamp_circle(0.001), MIN_CIRCLE);
        assert_eq!(clamp_circle(0.3), MAX_RADIUS);
        assert_eq!(clamp_circle(DEFAULT_CIRCLE), DEFAULT_CIRCLE);
        assert_eq!(
            step_circle(DEFAULT_CIRCLE, Steps::Notches(f32::NAN)),
            DEFAULT_CIRCLE
        );
        assert_eq!(search_radius(0.4), MAX_RADIUS);
        assert_eq!(search_radius(0.06), 0.06);
    }

    #[test]
    fn a_press_moves_a_correction_its_catchlight_or_places_one() {
        let units = LongEdge::new(1.5);
        let pet = RedEyeOp::new(EyeType::Pet.new_kind(), [0.5, 0.5], [0.02, 0.02], 0., None);
        let ops = [pet.clone()];
        let at = [0.5, 0.5];
        let drag = CorrectionDrag::pressed(&ops, Some(Target::Correction(0)), at);
        assert_eq!(drag.placing(), None);
        let mut op = pet.clone();
        drag.update([0.52, 0.49], units, &mut op);
        assert_eq!(op.center, [0.5 + (0.52 - 0.5), 0.5 + (0.49 - 0.5)]);
        let drag = CorrectionDrag::pressed(&ops, Some(Target::Catchlight), at);
        let mut op = pet.clone();
        drag.update([0.505, 0.5], units, &mut op);
        let mut placed = pet.clone();
        placed.set_catchlight([0.505, 0.5], units);
        assert_eq!(op, placed);
        let drag = CorrectionDrag::pressed(&ops, None, at);
        assert_eq!(drag.placing(), Some(at));
        let mut op = pet.clone();
        drag.update([0.6, 0.6], units, &mut op);
        assert_eq!(op, pet, "placing changes nothing until release");
        assert_eq!(click(Some(Target::Catchlight)), Click::Nothing);
        assert_eq!(click(Some(Target::Correction(0))), Click::Select(0));
        assert_eq!(click(None), Click::Add);
    }
}
