//! How `[` and `]` and the mouse wheel step a tool's size and feather, as in
//! Lightroom: the Remove brush with the selected spot ([`crate::retouch`]) and
//! the Red Eye circle ([`crate::red_eye`]), by key and by wheel, and the mask
//! brush by wheel alone (its keys step it in the app). One wheel notch steps
//! as far as one key press.
//!
//! These are steps of a gesture, the same for every tool that has one, so
//! they live here rather than beside a setting, as a slider's key steps do
//! ([`ParameterId::key_steps`](rawmakase_model::model::params::ParameterId::key_steps)).
//! The sizes a step is kept within are each tool's own: the Remove brush's
//! and a spot's are the model's, the Red Eye circle's [`crate::red_eye`]'s,
//! and the mask brush's (0.002 to 0.5) still the app's.

/// How much one step scales a size.
pub const SIZE_STEP: f32 = 1.15;
/// How much one step changes a feather, which runs from 0 to 1.
pub const FEATHER_STEP: f32 = 0.1;

/// What a step changes: the size, or with Shift held the feather.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adjust {
    Size,
    Feather,
}
impl Adjust {
    /// The feather while Shift is held, else the size.
    pub fn with_shift(shift: bool) -> Self {
        if shift { Adjust::Feather } else { Adjust::Size }
    }
}

/// How far a size or a feather moves: one press of `]` or `[`, or notches of
/// the mouse wheel, positive for larger.
///
/// A key press scales by [`SIZE_STEP`] or its reciprocal, and a wheel scroll
/// by [`SIZE_STEP`] raised to its notches. A notch down can differ from `[`
/// in the last bit; each keeps the arithmetic it always had.
///
/// NaN notches step nothing, since NaN would otherwise reach a recipe, which
/// can't hold it; infinite notches step to the setting's limit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Steps {
    Larger,
    Smaller,
    Notches(f32),
}
impl Steps {
    /// `size` scaled by these steps, before the setting's limits.
    pub fn scale(self, size: f32) -> f32 {
        let factor = match self {
            Steps::Larger => SIZE_STEP,
            Steps::Smaller => 1. / SIZE_STEP,
            Steps::Notches(notches) if notches.is_nan() => return size,
            Steps::Notches(notches) => SIZE_STEP.powf(notches),
        };
        size * factor
    }
    /// `feather` moved by these steps, kept within 0 to 1.
    pub fn feather(self, feather: f32) -> f32 {
        let steps = match self {
            Steps::Larger => 1.,
            Steps::Smaller => -1.,
            Steps::Notches(notches) if notches.is_nan() => return feather,
            Steps::Notches(notches) => notches,
        };
        (feather + FEATHER_STEP * steps).clamp(0., 1.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key press and a wheel scroll step as `[`, `]` and the wheel always
    /// have, bit for bit.
    #[test]
    fn steps_keep_their_arithmetic() {
        for size in [0.001f32, 0.012, 0.0137, 0.2, 0.25] {
            assert_eq!(Steps::Larger.scale(size).to_bits(), (size * 1.15).to_bits());
            assert_eq!(
                Steps::Smaller.scale(size).to_bits(),
                (size * (1. / 1.15)).to_bits()
            );
            for lines in [-2.5f32, -1., 0.3, 1., 3.] {
                assert_eq!(
                    Steps::Notches(lines).scale(size).to_bits(),
                    (size * 1.15f32.powf(lines)).to_bits()
                );
            }
        }
        for feather in [0.0f32, 0.05, 0.5, 0.93, 1.] {
            assert_eq!(
                Steps::Larger.feather(feather).to_bits(),
                (feather + 0.1).clamp(0., 1.).to_bits()
            );
            assert_eq!(
                Steps::Smaller.feather(feather).to_bits(),
                (feather + -0.1).clamp(0., 1.).to_bits()
            );
            for lines in [-2.5f32, -1., 0.3, 1., 3.] {
                assert_eq!(
                    Steps::Notches(lines).feather(feather).to_bits(),
                    (feather + 0.1 * lines).clamp(0., 1.).to_bits()
                );
            }
        }
        assert_eq!(Adjust::with_shift(true), Adjust::Feather);
        assert_eq!(Adjust::with_shift(false), Adjust::Size);
    }

    /// NaN notches step nothing, since NaN would reach the recipe, which
    /// can't hold it; infinite ones go as far as they can, as before.
    #[test]
    fn nan_notches_step_nothing_and_infinite_ones_all_the_way() {
        let nan = Steps::Notches(f32::NAN);
        assert_eq!(nan.scale(0.012), 0.012);
        assert_eq!(nan.feather(0.5), 0.5);
        let up = Steps::Notches(f32::INFINITY);
        assert_eq!((up.scale(0.012), up.feather(0.5)), (f32::INFINITY, 1.));
        let down = Steps::Notches(f32::NEG_INFINITY);
        assert_eq!((down.scale(0.012), down.feather(0.5)), (0., 0.));
    }
}
