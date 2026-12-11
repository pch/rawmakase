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
//! `s^γ·BOOST·G` where there is room, never past the ceiling. Under the knee the rule's
//! lift is held softly under the level the knee renders to, which it nears only where
//! it would lift the pixel near or past the ceiling, and over the fade it is raised to
//! the saturated lift where that is higher: the rendered level never falls as the
//! pixel's rises and never passes the ceiling. Measured against Camera Raw 19.0.1 on 16
//! CC0 photos, 9 of them also at Exposure −2 and +2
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
/// Under the knee, the rule's lift over the room to the level the knee renders to up to
/// which the hold leaves it as it is (the hold, `x / (1 + x^16)^(1/16)` of the room, is
/// then within 5e-7 of the room of it).
pub(crate) const RULE_KEPT: f32 = 0.5;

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

    /// The own level the reshaping fades in from: a stop under [`Self::knee`].
    pub(crate) fn start(&self) -> f32 {
        self.knee - 1.
    }

    /// What to add to the rule's log2 gain `s·unit` at a pixel of own level `own`, for
    /// Highlights `s` (taken up to 1) and the rule's +100 gain `unit` there. From the
    /// knee up, the saturated lift. Under it, the rule's lift held softly under the
    /// level the knee renders to (the rule itself until it nears it), and over the fade
    /// raised to the saturated lift where that is higher. Both rise with the level and
    /// the fade only raises, so the rendered level `own + s·unit + change` never falls
    /// as `own` rises, whatever `unit`: a fade from the rule's own lift fell where the
    /// rule lifted the fade's start past the ceiling (`unit` above about 2.4 stops).
    /// Nothing for a pull or for negative Highlights.
    pub(crate) fn change(&self, own: f32, s: f32, unit: f32) -> f32 {
        if s <= 0. || unit <= 0. {
            return 0.;
        }
        let s = s.min(1.);
        let rule = s * unit;
        if own >= self.knee {
            return self.lift(own, s, unit, 1.) - rule;
        }
        // Far under the knee's level the hold keeps the rule (the room is at least the
        // distance to the knee).
        if own <= self.start() && rule <= RULE_KEPT * (self.knee - own) {
            return 0.;
        }
        let room = self.knee + self.lift(self.knee, s, unit, 1.) - own;
        let x = (rule / room).min(100.);
        let held = if x <= RULE_KEPT {
            rule
        } else {
            let x4 = (x * x) * (x * x);
            let x8 = x4 * x4;
            room * x / (1. + x8 * x8).powf(0.0625)
        };
        if own <= self.start() {
            return held - rule;
        }
        let t = (own - self.start()).min(1.);
        let w = t * t * (3. - 2. * t);
        let raised = self.lift(own, s, unit, w).max(held);
        held + w * (raised - held) - rule
    }

    /// The saturated lift at own level `own`, its slider exponent `w` of the way from 1
    /// to [`GAMMA`]: `room·tanh(s^γ·BOOST·unit / room)`.
    fn lift(&self, own: f32, s: f32, unit: f32, w: f32) -> f32 {
        let room = (self.ceiling - own).max(0.);
        if room < 1e-4 {
            return 0.;
        }
        let s = s.powf(1. - (1. - GAMMA) * w);
        room * (s * BOOST * unit / room).min(TANH_LIMIT).tanh()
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
        for own in [-8., -3., -1.1] {
            for s in [0.25, 0.5, 1.] {
                assert_eq!(PHOTO.change(own, s, 1.2), 0., "{own} {s}");
            }
        }
        // At the fade's start a lift past half the room to the knee's level is held,
        // by a hair.
        for s in [0.25, 0.5, 1.] {
            assert!(PHOTO.change(PHOTO.start(), s, 1.2).abs() < 1e-4, "{s}");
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
        assert_eq!(PHOTO.change(-1.5, 1., 1.), 0.);
        assert!(
            dark.change(-1.5, 1., 3.) < PHOTO.change(-1.5, 1., 3.) - 0.5,
            "{} {}",
            dark.change(-1.5, 1., 3.),
            PHOTO.change(-1.5, 1., 3.)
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

    /// The rendered level never falls as the pixel's level rises, under, through and
    /// over the fade, and never passes the ceiling, whatever the rule's gain: a fade
    /// from the rule's own lift fell by 0.24 stop at a gain of 2.4 and 0.55 at 2.8.
    #[test]
    fn brighter_pixels_never_render_darker() {
        for s in [0.1f32, 0.5, 1.] {
            for unit in [0.1f32, 0.5, 1., 1.9, 2.4, 2.8, 3.5, 5., 8.] {
                let mut last = f32::NEG_INFINITY;
                for k in 0..=1400 {
                    let own = -3. + k as f32 * 0.004;
                    let out = own + s * unit + PHOTO.change(own, s, unit);
                    assert!(out >= last - 1e-5, "{s} {unit} at {own}: {last} → {out}");
                    assert!(
                        out <= PHOTO.ceiling.max(own) + 1e-5,
                        "{s} {unit} at {own}: {out}"
                    );
                    last = out;
                }
            }
        }
    }

    /// Under the fade an ordinary lift is the rule's; one that would lift the pixel
    /// near or past the ceiling is held under the level the knee renders to.
    #[test]
    fn under_the_fade_only_a_lift_near_the_ceiling_changes() {
        for (own, unit) in [(-3., 1.), (-2., 1.), (-1., 0.6), (-1., 1.)] {
            assert!(PHOTO.change(own, 1., unit).abs() < 1e-4, "{own} {unit}");
        }
        assert_eq!(PHOTO.change(-3., 1., 0.5), 0.);
        let knee = PHOTO.knee + 3. + PHOTO.change(PHOTO.knee, 1., 3.);
        let held = 3. + PHOTO.change(-1., 1., 3.);
        assert!(held < 3. && -1. + held < knee, "{held} {knee}");
    }

    #[test]
    fn the_sensor_white_must_be_finite() {
        assert!(HdrHighlights::new(f32::NAN).is_none());
        assert!(HdrHighlights::new(f32::INFINITY).is_none());
    }
}
