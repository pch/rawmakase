//! Color Grading's wheels as settings: the tonal range each wheel grades, its
//! name, which of a recipe's values it holds, and those values in Lightroom's
//! degrees and percent: their limits, and how a number shown or typed beside a
//! wheel stands for them.
use crate::model::recipe::Recipe;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

/// A wheel's hue in degrees, as Lightroom shows it. The recipe keeps it as a
/// fraction of a turn, 0 to 1. A whole turn, 360°, is red, as 0° is, so the
/// numbers stop at 359° and show a whole turn as 0°.
pub const HUE_DEGREES: RangeInclusive<f32> = 0. ..=359.;
/// A wheel's saturation in percent. The recipe keeps it 0 to 1.
pub const SATURATION_PERCENT: RangeInclusive<f32> = 0. ..=100.;
/// A wheel's luminance in percent. The recipe keeps it −1 to 1.
pub const LUMINANCE_PERCENT: RangeInclusive<f32> = -100. ..=100.;

/// A hue as the field beside a wheel shows it: whole degrees, with a hue that
/// rounds to a whole turn shown as 0°, where the wheel shows it, and never −0.
pub fn hue_degrees(hue: f32) -> f32 {
    // Adding zero turns −0 into 0.
    (hue * 360.).round().rem_euclid(360.) + 0.
}
/// The hue a number of degrees typed in the field beside a wheel sets, held to
/// [`HUE_DEGREES`]; none for NaN, which changes nothing.
pub fn hue_from_degrees(degrees: f32) -> Option<f32> {
    within(degrees, &HUE_DEGREES).map(|degrees| degrees / 360.)
}
/// A saturation or Luminance as the fields beside a wheel show it: whole percent,
/// with a value that rounds to zero from below shown as 0, not −0.
pub fn whole_percent(value: f32) -> f32 {
    // Adding zero turns −0 into 0.
    (value * 100.).round() + 0.
}
/// The saturation a percentage typed beside a wheel sets, held to
/// [`SATURATION_PERCENT`]; none for NaN, which changes nothing.
pub fn saturation_from_percent(percent: f32) -> Option<f32> {
    within(percent, &SATURATION_PERCENT).map(|percent| percent / 100.)
}
/// The Luminance a percentage typed beside a wheel sets, held to
/// [`LUMINANCE_PERCENT`]; none for NaN, which changes nothing.
pub fn luminance_from_percent(percent: f32) -> Option<f32> {
    within(percent, &LUMINANCE_PERCENT).map(|percent| percent / 100.)
}
/// `value` held to `range`: an infinity to its end, NaN to none, since
/// [`f32::clamp`] would pass NaN on to a recipe that can't hold it, and −0 to 0.
fn within(value: f32, range: &RangeInclusive<f32>) -> Option<f32> {
    // Adding zero turns −0 into 0.
    (!value.is_nan()).then(|| value.clamp(*range.start(), *range.end()) + 0.)
}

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
    /// Every wheel, in the order of Lightroom's view buttons after 3-Way. This
    /// is also the order the engine grades them in, and the order of its
    /// settings for a look's split toning: rendering relies on it.
    pub const ALL: [Region; 4] = [
        Region::Shadows,
        Region::Midtones,
        Region::Highlights,
        Region::Global,
    ];
    /// The wheel's name: "Shadows".
    pub fn title(self) -> &'static str {
        match self {
            Region::Shadows => "Shadows",
            Region::Midtones => "Midtones",
            Region::Highlights => "Highlights",
            Region::Global => "Global",
        }
    }
    /// The wheel's [hue, saturation, luminance].
    pub fn grade(self, r: &Recipe) -> &[f32; 3] {
        match self {
            Region::Shadows => &r.grading[0],
            Region::Midtones => &r.grading[1],
            Region::Highlights => &r.grading[2],
            Region::Global => &r.effects.global_grade,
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

/// Color Grading settings for a mask: Shadows, Midtones, Highlights and Global
/// wheels, plus Blending and Balance, in the same internal units as global
/// Color Grading (hue `0..=1`, saturation `0..=1`, luminance `-1..=1`, blending
/// `0..=1` defaulting to `0.5`, balance `-1..=1`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ColorGrading {
    pub shadows: [f32; 3],
    pub midtones: [f32; 3],
    pub highlights: [f32; 3],
    pub global: [f32; 3],
    pub blending: f32,
    pub balance: f32,
}

impl Default for ColorGrading {
    fn default() -> Self {
        Self {
            shadows: [0.; 3],
            midtones: [0.; 3],
            highlights: [0.; 3],
            global: [0.; 3],
            blending: 0.5,
            balance: 0.,
        }
    }
}

impl ColorGrading {
    /// Whether every field matches [`Self::default`].
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    /// Whether this grading produces no visible change (all four wheels have
    /// zero saturation and zero luminance, regardless of dormant hue, blending
    /// or balance).
    pub fn is_neutral(&self) -> bool {
        self.regions().iter().all(|r| r[1] == 0. && r[2] == 0.)
    }
    /// All four wheel tuples in [`Region::ALL`] order.
    pub fn regions(&self) -> [[f32; 3]; 4] {
        [self.shadows, self.midtones, self.highlights, self.global]
    }
    /// The `[hue, saturation, luminance]` tuple for `region`.
    pub fn region(&self, region: Region) -> &[f32; 3] {
        match region {
            Region::Shadows => &self.shadows,
            Region::Midtones => &self.midtones,
            Region::Highlights => &self.highlights,
            Region::Global => &self.global,
        }
    }
    /// The mutable `[hue, saturation, luminance]` tuple for `region`.
    pub fn region_mut(&mut self, region: Region) -> &mut [f32; 3] {
        match region {
            Region::Shadows => &mut self.shadows,
            Region::Midtones => &mut self.midtones,
            Region::Highlights => &mut self.highlights,
            Region::Global => &mut self.global,
        }
    }
    /// Resets every wheel, Blending and Balance back to [`Self::default`].
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    /// Checks every field is finite and within Lightroom's bounds.
    pub fn validate(&self) -> Result<()> {
        for r in self.regions() {
            ensure!(
                r[0].is_finite()
                    && (0. ..=1.).contains(&r[0])
                    && r[1].is_finite()
                    && (0. ..=1.).contains(&r[1])
                    && r[2].is_finite()
                    && (-1. ..=1.).contains(&r[2]),
                "Invalid mask color grading"
            );
        }
        ensure!(
            self.blending.is_finite()
                && (0. ..=1.).contains(&self.blending)
                && self.balance.is_finite()
                && (-1. ..=1.).contains(&self.balance),
            "Invalid mask color grading"
        );
        Ok(())
    }
}

/// Puts the Color Grading panel's settings, its wheels, Blending and Balance,
/// back to their values in `defaults`.
pub fn set_defaults(r: &mut Recipe, defaults: &Recipe) {
    for region in Region::ALL {
        *region.grade_mut(r) = *region.grade(defaults);
    }
    r.effects.balance = defaults.effects.balance;
    r.effects.blending = defaults.effects.blending;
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

    #[test]
    fn each_region_reads_what_it_writes_and_no_other_slot() {
        for (i, region) in Region::ALL.into_iter().enumerate() {
            let mut r = Recipe::default();
            let grade = [0.1 * i as f32 + 0.05, 0.5, -0.25];
            *region.grade_mut(&mut r) = grade;
            assert_eq!(region.grade(&r), &grade);
            for other in Region::ALL.into_iter().filter(|o| *o != region) {
                assert_eq!(other.grade(&r), other.grade(&Recipe::default()));
            }
        }
    }

    #[test]
    fn no_number_or_value_is_minus_zero() {
        for (what, v) in [
            ("hue_degrees", hue_degrees(-0.)),
            ("whole_percent", whole_percent(-0.)),
            ("hue_from_degrees", hue_from_degrees(-0.).unwrap()),
            (
                "saturation_from_percent",
                saturation_from_percent(-0.).unwrap(),
            ),
            (
                "luminance_from_percent",
                luminance_from_percent(-0.).unwrap(),
            ),
        ] {
            assert!(v == 0. && v.is_sign_positive(), "{what}: {v}");
        }
    }

    #[test]
    fn typed_numbers_are_held_to_the_settings_limits() {
        assert_eq!(hue_from_degrees(210.), Some(210. / 360.));
        assert_eq!(hue_from_degrees(359.), Some(359. / 360.));
        assert_eq!(hue_from_degrees(360.), Some(359. / 360.));
        assert_eq!(hue_from_degrees(400.), Some(359. / 360.));
        assert_eq!(hue_from_degrees(-5.), Some(0.));
        assert_eq!(saturation_from_percent(40.), Some(0.4));
        assert_eq!(saturation_from_percent(150.), Some(1.));
        assert_eq!(saturation_from_percent(-1.), Some(0.));
        assert_eq!(luminance_from_percent(-42.), Some(-0.42));
        assert_eq!(luminance_from_percent(-150.), Some(-1.));
        assert_eq!(luminance_from_percent(101.), Some(1.));
        // An infinity goes to the end it points at; NaN changes nothing.
        for (from, low, high) in [
            (hue_from_degrees as fn(f32) -> Option<f32>, 0., 359. / 360.),
            (saturation_from_percent, 0., 1.),
            (luminance_from_percent, -1., 1.),
        ] {
            assert_eq!(from(f32::NEG_INFINITY), Some(low));
            assert_eq!(from(f32::INFINITY), Some(high));
            assert_eq!(from(f32::NAN), None);
        }
        assert_eq!(whole_percent(0.426), 43.);
        assert_eq!(hue_degrees(0.5), 180.);
        // A whole turn, as a file may hold, shows 0°, as the wheel does.
        assert_eq!(hue_degrees(1.), 0.);
        assert_eq!(hue_degrees(359.7 / 360.), 0.);
        assert_eq!(hue_degrees(359.4 / 360.), 359.);
        // Whatever is typed, the recipe stays one that loads.
        let mut r = Recipe::default();
        for region in Region::ALL {
            *region.grade_mut(&mut r) = [
                hue_from_degrees(f32::INFINITY).unwrap(),
                saturation_from_percent(1e6).unwrap(),
                luminance_from_percent(f32::NEG_INFINITY).unwrap(),
            ];
        }
        r.validate().unwrap();
    }

    #[test]
    fn mask_color_grading_defaults_neutrality_validation_and_regions() {
        let mut g = ColorGrading::default();
        assert!(g.is_default());
        assert!(g.is_neutral());
        assert_eq!(g.blending, 0.5);
        assert_eq!(g.balance, 0.);
        g.validate().unwrap();

        // Dormant hue, blending and balance are non-default but still neutral.
        g.shadows[0] = 0.5;
        g.blending = 0.8;
        g.balance = -0.3;
        assert!(!g.is_default());
        assert!(g.is_neutral());
        g.validate().unwrap();

        // Any saturation or luminance makes it non-neutral.
        for (i, region) in Region::ALL.into_iter().enumerate() {
            let mut active = ColorGrading::default();
            *active.region_mut(region) = [0.1 * i as f32 + 0.05, 0.25, 0.];
            assert!(!active.is_neutral(), "{region:?} sat");
            assert_eq!(active.region(region)[1], 0.25);

            let mut lum = ColorGrading::default();
            *lum.region_mut(region) = [0., 0., -0.1];
            assert!(!lum.is_neutral(), "{region:?} lum");
        }

        // Reset restores defaults.
        g.highlights = [0.2, 0.4, 0.1];
        g.reset();
        assert!(g.is_default());

        // Validation rejects out-of-range and NaN values.
        for bad in [
            ColorGrading {
                shadows: [-0.01, 0., 0.],
                ..Default::default()
            },
            ColorGrading {
                midtones: [1.01, 0., 0.],
                ..Default::default()
            },
            ColorGrading {
                highlights: [0., -0.01, 0.],
                ..Default::default()
            },
            ColorGrading {
                global: [0., 1.01, 0.],
                ..Default::default()
            },
            ColorGrading {
                shadows: [0., 0., -1.01],
                ..Default::default()
            },
            ColorGrading {
                shadows: [0., 0., 1.01],
                ..Default::default()
            },
            ColorGrading {
                blending: -0.01,
                ..Default::default()
            },
            ColorGrading {
                blending: 1.01,
                ..Default::default()
            },
            ColorGrading {
                balance: -1.01,
                ..Default::default()
            },
            ColorGrading {
                balance: 1.01,
                ..Default::default()
            },
            ColorGrading {
                blending: f32::NAN,
                ..Default::default()
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }

        // Serde round-trip and deny_unknown_fields.
        let edited = ColorGrading {
            shadows: [210. / 360., 0.4, -0.2],
            midtones: [30. / 360., 0.15, 0.05],
            highlights: [50. / 360., 0.3, 0.1],
            global: [0., 0., -0.05],
            blending: 0.7,
            balance: -0.25,
        };
        let json = serde_json::to_value(edited).unwrap();
        assert_eq!(
            serde_json::from_value::<ColorGrading>(json).unwrap(),
            edited
        );
        assert!(serde_json::from_str::<ColorGrading>(r#"{"unknown": 1}"#).is_err());
        let partial: ColorGrading = serde_json::from_str(r#"{"balance": 0.2}"#).unwrap();
        assert_eq!(partial.blending, 0.5);
        assert_eq!(partial.balance, 0.2);
    }
}
