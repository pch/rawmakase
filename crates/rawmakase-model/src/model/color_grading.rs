//! Color Grading's wheels as settings: the tonal range each wheel grades, its
//! name, and which of a recipe's values it holds.
use crate::model::recipe::Recipe;

/// The tonal range a Color Grading wheel grades. Its [hue, saturation,
/// luminance] are a row of [`Recipe::grading`] for Shadows, Midtones and
/// Highlights, and [`Effects::global_grade`](crate::model::effects::Effects::global_grade)
/// for Global.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Region {
    Shadows,
    Midtones,
    Highlights,
    Global,
}

impl Region {
    /// The wheel's name: "Shadows".
    pub fn title(self) -> &'static str {
        match self {
            Region::Shadows => "Shadows",
            Region::Midtones => "Midtones",
            Region::Highlights => "Highlights",
            Region::Global => "Global",
        }
    }
    /// The wheel's [hue, saturation, luminance], to change.
    pub fn grade_mut(self, r: &mut Recipe) -> &mut [f32; 3] {
        match self {
            Region::Shadows => &mut r.grading[0],
            Region::Midtones => &mut r.grading[1],
            Region::Highlights => &mut r.grading[2],
            Region::Global => &mut r.effects.global_grade,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_edit_their_own_grade() {
        let mut r = Recipe::default();
        *Region::Shadows.grade_mut(&mut r) = [0.1, 0.2, 0.3];
        *Region::Global.grade_mut(&mut r) = [0.4, 0.5, 0.6];
        assert_eq!(r.grading[0], [0.1, 0.2, 0.3]);
        assert_eq!(r.effects.global_grade, [0.4, 0.5, 0.6]);
        assert_eq!(
            Region::Midtones.grade_mut(&mut r),
            &mut Recipe::default().grading[1]
        );
    }
}
