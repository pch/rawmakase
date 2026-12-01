//! The Red Eye tool, apart from whatever draws it: the type the Type menu
//! shows and a new correction gets, and the circle a click looks for a pupil
//! within, with its sizes, which `[`, `]` and the mouse wheel step
//! ([`crate::steps`]). The circle is the tool's, never stored. What a new
//! correction takes from the selected one, the largest pupil and the
//! correction limit are the model's
//! ([`model::red_eye`](rawmakase_model::model::red_eye)); finding the pupil
//! in the photo's pixels is the engine's.
//!
//! The circle's radius is a fraction of the photo's long edge.
use crate::steps::Steps;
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
}
