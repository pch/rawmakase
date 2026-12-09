//! Positive Highlights near and above white in an HDR master. The rule
//! (`local_tone_rule`) is fitted to SDR renders, whose shoulder hides what its gain does
//! near the photo's top. Camera Raw's HDR lift converges under a ceiling a little below
//! the sensor's white whatever the slider, and +50 lifts nearly as much as +100 there.
//! The ceiling moves with Exposure as the sensor's white does: at the photo's own
//! exposure it is 2 to 3 stops above graphics white; on the same photo 2 stops darker
//! Camera Raw lifts nothing past white, and 2 stops brighter nothing is held back under
//! the HDR limit. Further down the rule's gain is kept as it is: the HDR and SDR renders
//! agree there.
//!
//! The reshaping is per pixel, on its own level (log2 scene luminance at the recipe's
//! Exposure, `local_tone::level`). Over the stop under [`KNEE`] (from the sensor's
//! white, so near graphics white at the photo's own exposure) it fades in from the
//! rule's lift `s·G` (`s` the slider, `G` the rule's +100 gain at the pixel) to
//! `room·tanh(s^γ·BOOST·G / room)`, `room` being the distance to the ceiling: about
//! `s^γ·BOOST·G` where there is room, never past the ceiling. Measured against Camera
//! Raw 19.0.1 on 16 CC0 photos, 9 of them also at Exposure −2 and +2
//! (docs/records/hdr-stage1-results.md#highlights-and-shadows).

/// Where the lift saturates, in stops from the sensor's white.
pub(crate) const CEILING: f32 = -0.1;
/// Where the reshaping applies in full, in stops from the sensor's white; it fades in
/// over the stop under. At the photo's own exposure that is near graphics white (own
/// level about −1.1: the master's output is about own level + 1.1 on 29 of 33 photos).
pub(crate) const KNEE: f32 = -1.5;
/// The lift's strength where there is room, over the rule's.
pub(crate) const BOOST: f32 = 1.1;
/// The slider's exponent where the reshaping applies in full (`s^γ`); 1 under it.
pub(crate) const GAMMA: f32 = 0.8;
/// The largest `tanh` argument taken: `tanh` is 1 to f32 precision beyond it, and the
/// GPU's may not be finite for much larger ones.
pub(crate) const TANH_LIMIT: f32 = 10.;

/// An HDR master's positive Highlights near and above white, for one photo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HdrHighlights {
    /// The own level the lift saturates under: the sensor's white at the recipe's
    /// Exposure, plus [`CEILING`].
    pub(crate) ceiling: f32,
    /// The own level the reshaping applies in full from: the sensor's white at the
    /// recipe's Exposure, plus [`KNEE`].
    pub(crate) knee: f32,
}

impl HdrHighlights {
    /// For a photo whose sensor white is `sensor_white` (log2 scene luminance at the
    /// recipe's Exposure); `None` when it is not finite.
    pub(crate) fn new(sensor_white: f32) -> Option<Self> {
        sensor_white.is_finite().then_some(Self {
            ceiling: sensor_white + CEILING,
            knee: sensor_white + KNEE,
        })
    }

    /// The own level at and under which nothing changes: a stop under [`Self::knee`].
    pub(crate) fn start(&self) -> f32 {
        self.knee - 1.
    }

    /// What to add to the rule's log2 gain `s·unit` at a pixel of own level `own`, for
    /// Highlights `s` (taken up to 1) and the rule's +100 gain `unit` there. Nothing at
    /// or under [`Self::start`], for a pull, or for negative Highlights.
    pub(crate) fn change(&self, own: f32, s: f32, unit: f32) -> f32 {
        if own <= self.start() || s <= 0. || unit <= 0. {
            return 0.;
        }
        let s = s.min(1.);
        let t = (own - self.start()).min(1.);
        let w = t * t * (3. - 2. * t);
        let room = (self.ceiling - own).max(0.);
        let lift = if room < 1e-4 {
            0.
        } else {
            let s = s.powf(1. - (1. - GAMMA) * w);
            room * (s * BOOST * unit / room).min(TANH_LIMIT).tanh()
        };
        w * (lift - s * unit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A photo whose sensor white is at own level 2.5: the reshaping starts at 0 and
    /// applies in full from 1, under a ceiling at 2.4.
    const PHOTO: HdrHighlights = HdrHighlights {
        ceiling: 2.4,
        knee: 1.,
    };

    #[test]
    fn nothing_changes_under_the_fade_in_nor_for_a_pull() {
        assert_eq!(HdrHighlights::new(2.5), Some(PHOTO));
        for own in [-8., -3., -1.1, 0.] {
            for s in [0.25, 0.5, 1.] {
                assert_eq!(PHOTO.change(own, s, 1.2), 0., "{own} {s}");
            }
        }
        for own in [0.5, 1.5, 2.] {
            assert_eq!(PHOTO.change(own, -0.5, 1.2), 0.);
            assert_eq!(PHOTO.change(own, 0.5, -0.4), 0.);
            assert_eq!(PHOTO.change(own, 0., 1.2), 0.);
        }
    }

    #[test]
    fn the_change_fades_in_continuously_over_its_stop() {
        let mut last = 0f32;
        for k in 1..=100 {
            let own = PHOTO.start() + k as f32 / 100.;
            let c = PHOTO.change(own, 1., 0.3);
            assert!((c - last).abs() < 0.02, "{own}: {last} → {c}");
            last = c;
        }
    }

    #[test]
    fn the_lift_stays_under_the_ceiling_whatever_the_slider() {
        for own in [1., 1.6, 2.2, 2.39] {
            for unit in [0.2, 1., 3., 12.] {
                for s in [0.25f32, 0.5, 1., 1.5] {
                    let ev = s.min(1.) * unit + PHOTO.change(own, s, unit);
                    assert!(
                        ev > 0. && own + ev <= PHOTO.ceiling + 1e-5,
                        "{own} {unit} {s}: {ev}"
                    );
                }
            }
        }
        // At and past the ceiling nothing is lifted.
        for own in [2.4, 3., 6.] {
            assert_eq!(1.2 + PHOTO.change(own, 1., 1.2), 0.);
        }
    }

    #[test]
    fn the_shape_moves_with_the_sensor_white() {
        // Exposure moves the photo's levels and its sensor white alike: so does the
        // change. Two stops darker it reaches under graphics white (own level −1.1),
        // where at the photo's own exposure nothing changes.
        let dark = HdrHighlights::new(0.5).unwrap();
        for own in [0.3, 0.8, 1.4, 2.3] {
            for unit in [0.4, 1.5, 3.] {
                let (a, b) = (
                    PHOTO.change(own, 0.7, unit),
                    dark.change(own - 2., 0.7, unit),
                );
                assert!((a - b).abs() < 1e-5, "{own} {unit}: {a} {b}");
            }
        }
        assert_eq!(PHOTO.change(-1.5, 1., 3.), 0.);
        assert!(
            dark.change(-1.5, 1., 3.) < -0.5,
            "{}",
            dark.change(-1.5, 1., 3.)
        );
    }

    #[test]
    fn half_the_slider_lifts_more_than_half_as_much_where_the_shape_applies() {
        for own in [1., 1.5, 2.] {
            let lift = |s: f32| s * 0.4 + PHOTO.change(own, s, 0.4);
            assert!(
                lift(0.5) > 0.55 * lift(1.),
                "{own}: {} {}",
                lift(0.5),
                lift(1.)
            );
            assert!(lift(0.5) < lift(1.));
        }
    }

    #[test]
    fn where_there_is_room_the_lift_is_boosted() {
        let (own, unit) = (PHOTO.knee, 0.05);
        let ev = unit + PHOTO.change(own, 1., unit);
        assert!((ev / unit - BOOST).abs() < 1e-3, "{}", ev / unit);
    }

    #[test]
    fn the_sensor_white_must_be_finite() {
        assert!(HdrHighlights::new(f32::NAN).is_none());
        assert!(HdrHighlights::new(f32::INFINITY).is_none());
    }
}
