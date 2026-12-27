//! The scene tone stage of a converted negative, which renders as a print
//! ([`crate::develop::negative::renders_as_print`]): no default white point or default
//! black, and instead one print curve on the positive ([`PrintCurve`]): a toe to a
//! finite paper black, a bounded lift of a dim frame's upper tones, and a shoulder that
//! rolls the frame's highlights above white off into it, towards neutral white.
//!
//! A photo's default white point maps the sensor's white to 1 with a shoulder from
//! about 0.25 of scene value, and its default black darkens the deepest shadows: a
//! rendition of a scene for display. A converted negative is a print already, its
//! `dmax` at 1 and its midtones where Auto put them; that rendition compressed a
//! chart's white from L* 97.8 to 85.7 while leaving its middle grey where it was.

use super::PhotoMeasures;

/// The print's black, in linear value relative to paper white 1 (L* 5.4): where the
/// toe brings scene black. It is a restrained rendering choice (a density range of
/// 2.2), not a measured paper's Dmax. A chart's black patch (L* 20.7) would make every
/// clipped shadow a visibly raised grey.
pub(crate) const PAPER_BLACK: f32 = 0.006;
/// Where the toe ends, in linear value after Exposure. From here up the toe leaves
/// values alone, joining them in value, slope and curvature.
pub(crate) const TOE_END: f32 = 0.12;
/// Middle grey, where Auto meters the positive. The print curve keeps it, and the upper
/// lift starts from it.
pub(crate) const PIVOT: f32 = 0.18;
/// Where the upper lift aims a dim frame's brightest value (its 128-pixel maximum at
/// Exposure 0). A frame that reaches it is not lifted.
const LIFT_TARGET: f32 = 0.85;
/// The darkest maximum the lift is fitted to. A dimmer frame gets the lift of one this
/// bright, capped by [`LIFT_MAX`], so a low-key frame is not forced up to white.
const LIFT_FLOOR: f32 = 0.35;
/// The largest lift coefficient. It keeps the lift's slope at 0.36 or more.
const LIFT_MAX: f32 = 6.;

/// Where the shoulder starts, in scene value after Exposure: below it the print is
/// left as it is. A shoulder that brings the brightest values down to 1 smoothly has to
/// start below 1; from 0.8 even a frame with highlights far above white keeps a
/// chart's white patch (0.94 linear, L* 97.8) at 0.88 or above (L* 95).
pub(crate) const KNEE: f32 = 0.8;

/// A print's curve on linear values `x >= 0` after Exposure, `s(g(t(x)))`, with its
/// coefficients prepared once per render ([`Self::new`]):
///
/// - The toe `t(x) = x + B·max(1 − x/T, 0)³` brings 0 to the paper black `B`
///   ([`PAPER_BLACK`]) and is the identity from `T` ([`TOE_END`]) up.
/// - The upper lift `g(y) = y + a·(y − P)²·(1 − y)²` between `P` ([`PIVOT`]) and 1
///   brightens a dim frame's upper tones. It joins the identity in value and slope at
///   both ends, and `a` is 0 for a frame that reaches [`LIFT_TARGET`].
/// - The shoulder above [`KNEE`], `KNEE + d / (1 + c·d)` with `d = z − KNEE`, leaves
///   the knee with slope 1 and brings the frame's brightest value to 1. Values above
///   that go on rising slowly, and the white curve clips them at 1.
///
/// Each part is monotone, so the whole is, and middle grey stays where Auto put it.
///
/// Above white a colour also goes towards neutral white ([`Self::render`]), by
/// `1 − 1/x²` of the way at its brightest channel's scene value `x` (three quarters
/// a stop above white, all but a sixteenth two stops above): a print's paper
/// is white where the film let through more light than its white. Film that let next
/// to none through (a holder's edge, the film past the frame) converts to values far
/// above white whose channels differ by the scan's noise; clipped each on its own,
/// they turned into green, blue and magenta speckles on a chart's border.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PrintCurve {
    /// `B`, linear.
    black: f32,
    /// `a`, from 0 up to [`LIFT_MAX`].
    lift: f32,
    /// `c`: 0 when the frame has nothing above white to roll off; at most
    /// `1 / (1 − KNEE)`, which reaches 1 only far above white.
    curvature: f32,
}

impl PrintCurve {
    /// The curve of a frame whose brightest value (its 128-pixel maximum, log2 at
    /// Exposure 0, [`PhotoMeasures::max`]) is `max`, at `exposure` stops. The lift is
    /// keyed on the maximum before Exposure, so Exposure moves tones through a fixed
    /// lift; the shoulder follows Exposure and brings the exposed maximum to 1. A
    /// maximum that isn't finite gives no lift, and one that isn't a number no shoulder
    /// either.
    pub(crate) fn new(max: f32, exposure: f32) -> Self {
        let unexposed = max.exp2();
        let lift = if unexposed.is_finite() && unexposed < LIFT_TARGET {
            let m = unexposed.clamp(LIFT_FLOOR, LIFT_TARGET);
            let (d, e) = (m - PIVOT, 1. - m);
            ((LIFT_TARGET - m) / (d * d * e * e)).clamp(0., LIFT_MAX)
        } else {
            0.
        };
        let top = (max + exposure).exp2();
        Self {
            black: PAPER_BLACK,
            lift,
            curvature: if top > 1. {
                1. / (1. - KNEE) - 1. / (top - KNEE)
            } else {
                0.
            },
        }
    }

    /// The curve on one value. A negative value, or NaN, counts as 0.
    pub(crate) fn apply(&self, x: f32) -> f32 {
        let x = x.max(0.);
        let u = (1. - x / TOE_END).max(0.);
        let mut y = x + self.black * u * u * u;
        if y > PIVOT && y < 1. {
            let (d, e) = (y - PIVOT, 1. - y);
            y += self.lift * d * d * e * e;
        }
        if y <= KNEE || self.curvature == 0. {
            return y;
        }
        // `d / (1 + c·d)`, written so a huge `d` doesn't overflow.
        KNEE + 1. / (1. / (y - KNEE) + self.curvature)
    }

    /// Linear ProPhoto `p` through the curve, DNG RGBTone fashion (its brightest and
    /// darkest channels curved, the middle one keeping its place, negative channels
    /// held at 0). Above white it goes `1 − 1/x²` of the way to neutral at the curve's
    /// value of its brightest channel `x`, keyed on `x` before the curve so the
    /// shoulder can't hide a colour above white. Greys stay grey; the toe lowers a dark
    /// colour's chroma as it lifts it towards the neutral paper black.
    pub(crate) fn render(&self, p: [f32; 3]) -> [f32; 3] {
        let toned = super::rgb_tone(p, |x| self.apply(x));
        // `f32::max` passes over a NaN channel, so it counts as 0 here.
        let x = p.into_iter().fold(0f32, f32::max);
        if x <= 1. {
            return toned;
        }
        let (white, towards) = (self.apply(x), 1. - 1. / (x * x));
        toned.map(|v| v + (white - v) * towards)
    }

    /// What the GPU port reads (`slot::SCENE_PRINT`): `[B, T, P, a, KNEE, c]`. All
    /// zeros (a knee of 0) means no print.
    pub(crate) fn gpu(&self) -> [f32; 6] {
        [self.black, TOE_END, PIVOT, self.lift, KNEE, self.curvature]
    }
}

/// `measures` as the white curves of a print read them at `exposure` stops: its levels
/// through `curve`, and the sensor's white at 1, so the default curve is the
/// identity up to white (without a default black, `GlobalTone::new`'s `black_point`
/// false) and positive Whites stretches toward the print's own levels. Log2 values at
/// Exposure 0, as [`PhotoMeasures`] keeps them.
pub(super) fn measures(
    measures: &PhotoMeasures,
    exposure: f32,
    curve: PrintCurve,
) -> PhotoMeasures {
    let level = |log: f32| curve.apply((log + exposure).exp2()).log2() - exposure;
    PhotoMeasures {
        sensor_white: -exposure,
        max: level(measures.max),
        min: level(measures.min),
        dark: level(measures.dark),
        p99: level(measures.p99),
        whites_p99: level(measures.whites_p99),
        hdr_whites_p99: level(measures.hdr_whites_p99),
        hdr_whites_p01: level(measures.hdr_whites_p01),
        whites_p01: level(measures.whites_p01),
        rendered: false,
        contrast_pivot: measures.contrast_pivot,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The curve of a frame whose brightest value is `top` at Exposure 0.
    fn reaching(top: f32) -> PrintCurve {
        PrintCurve::new(top.log2(), 0.)
    }

    /// The shoulder leaves values from the toe's end up to the knee alone when the
    /// frame reaches the lift's target, joins them with slope 1, brings the frame's
    /// brightest value to 1 and rises on, more and more slowly, above it.
    #[test]
    fn the_shoulder_reaches_white_at_the_frames_brightest() {
        for top in [1., LIFT_TARGET, f32::NAN] {
            let s = reaching(top);
            assert!(
                [TOE_END, 0.5, 0.9, 1., 2.]
                    .iter()
                    .all(|x| s.apply(*x) == *x),
                "{top}"
            );
        }
        for top in [1.01, 1.4, 4., 64.] {
            let s = reaching(top);
            assert_eq!(s.apply(0.5), 0.5);
            assert_eq!(s.apply(KNEE), KNEE);
            assert!((s.apply(KNEE + 1e-3) - (KNEE + 1e-3)).abs() < 1e-5, "{top}");
            assert!((s.apply(top) - 1.).abs() < 1e-5, "{top}");
            let (a, b, c) = (s.apply(top), s.apply(top + 1.), s.apply(top + 2.));
            assert!(a < b && b < c && c - b < b - a, "{top}: {a} {b} {c}");
        }
        // However far above white the frame reaches, a chart's white stays near it.
        let far = reaching(f32::MAX);
        assert!(far.apply(0.944) > 0.88, "{}", far.apply(0.944));
        assert!(far.apply(f32::MAX) <= 1.);
    }

    /// Scene black renders at the paper black, the curve rises throughout, and it
    /// leaves values from the toe's end to middle grey alone, so middle grey stays where
    /// Auto put it, whether or not the frame's upper tones are lifted.
    #[test]
    fn the_print_starts_at_paper_black_and_keeps_middle_grey() {
        for top in [0.05, 0.35, 0.5, 0.7, LIFT_TARGET, 1., 4.] {
            let s = reaching(top);
            assert_eq!(s.apply(0.), PAPER_BLACK, "{top}");
            assert_eq!(s.apply(-1.), PAPER_BLACK, "{top}");
            assert_eq!(s.apply(PIVOT), PIVOT, "{top}");
            for x in [TOE_END, 0.14, 0.16, PIVOT] {
                assert_eq!(s.apply(x), x, "{top}: {x}");
            }
            let mut last = s.apply(0.);
            for i in 1..=4000 {
                let y = s.apply(i as f32 / 1000.);
                assert!(y > last, "{top}: at {} {y} after {last}", i as f32 / 1000.);
                last = y;
            }
        }
    }

    /// A frame dimmer than the lift's target has its upper tones lifted between middle
    /// grey and white, its maximum towards the target, the lift capped for a very dim
    /// frame; a frame that reaches the target, or whose maximum isn't finite, isn't.
    #[test]
    fn a_dim_frames_upper_tones_are_lifted() {
        let dim = reaching(0.75);
        assert!(dim.lift > 0. && dim.lift < LIFT_MAX, "{}", dim.lift);
        assert!(
            (dim.apply(0.75) - LIFT_TARGET).abs() < 1e-5,
            "{}",
            dim.apply(0.75)
        );
        assert!(dim.apply(0.4) > 0.4);
        assert_eq!(dim.apply(1.), 1.);
        assert_eq!(reaching(0.01).lift, LIFT_MAX);
        assert_eq!(reaching(LIFT_TARGET).lift, 0.);
        // Exposure doesn't re-key the lift.
        assert_eq!(PrintCurve::new(0.75f32.log2(), 1.5).lift, dim.lift);
    }

    /// A frame whose brightest isn't a finite value has nothing to key the lift on, so
    /// its upper tones render as they are, from middle grey up to the knee.
    #[test]
    fn a_maximum_that_isnt_finite_lifts_nothing() {
        for max in [f32::NAN, f32::INFINITY] {
            let s = PrintCurve::new(max, 0.);
            for x in [PIVOT, 0.3, 0.5, 0.7, KNEE] {
                assert_eq!(s.apply(x), x, "{max}: {x}");
            }
        }
    }

    /// A dim frame that Exposure pushes above white is lifted and has a shoulder, and
    /// its colours above white still go towards neutral white by how far their brightest
    /// channel was above white before the curve, not after it.
    #[test]
    fn a_lifted_print_rolls_off_on_its_brightest_before_the_curve() {
        let s = PrintCurve::new(0.6f32.log2(), 2.);
        assert!(s.lift > 0. && s.curvature > 0., "{s:?}");
        let width = |q: [f32; 3]| {
            q.iter().copied().fold(0f32, f32::max) - q.iter().copied().fold(f32::INFINITY, f32::min)
        };
        for x in [1.2f32, 2., 4.] {
            let p = [x, 0.5 * x, 0.25 * x];
            let shouldered = super::super::rgb_tone(p, |v| s.apply(v));
            assert!(width(shouldered) > 0.05, "{x}: {shouldered:?}");
            let rolled = width(s.render(p));
            assert!(
                (rolled - width(shouldered) / (x * x)).abs() < 1e-5,
                "{x}: {rolled}"
            );
        }
    }

    /// Up to white a colour renders through the shoulder alone, its hue and chroma
    /// kept; above it the colour goes towards neutral white, the further the brighter,
    /// so channels far above white by different amounts end at white together. The
    /// shoulder alone keeps a colour's spread above white: only the roll-off narrows
    /// it.
    #[test]
    fn above_white_a_colour_goes_towards_neutral_white() {
        let s = reaching(3.);
        for p in [[0.3, 0.1, 0.05], [0.95, 0.5, 0.2], [0.1, 0.99, 0.4]] {
            assert_eq!(s.render(p), super::super::rgb_tone(p, |x| s.apply(x)));
        }
        let width = |q: [f32; 3]| {
            q.iter().copied().fold(0f32, f32::max) - q.iter().copied().fold(f32::INFINITY, f32::min)
        };
        let mut last = f32::INFINITY;
        for x in [1.1f32, 1.5, 2., 4., 8.] {
            let p = [x, 0.5 * x, 0.25 * x];
            let (rolled, shouldered) = (
                width(s.render(p)),
                width(super::super::rgb_tone(p, |v| s.apply(v))),
            );
            let left = 1. / (x * x);
            assert!(
                (rolled - left * shouldered).abs() < 1e-5,
                "{x}: {rolled} {shouldered}"
            );
            assert!(rolled < last, "{x}");
            last = rolled;
        }
        let spread = |p: [f32; 3]| {
            let q = s.render(p);
            q.iter().copied().fold(0f32, f32::max) - q.iter().copied().fold(f32::INFINITY, f32::min)
        };
        let (a, b, c) = (
            spread([1.2, 0.6, 0.3]),
            spread([2.4, 1.2, 0.6]),
            spread([24., 12., 6.]),
        );
        assert!(a > b && b > c && c < 0.01, "{a} {b} {c}");
        let speckle = s.render([400., 60., 900.]);
        assert!(
            speckle.iter().all(|v| (v - speckle[2]).abs() < 2e-3),
            "{speckle:?}"
        );
        // Neutral values go through the shoulder alone, as the white curve reads them.
        assert_eq!(s.render([2.; 3]), [s.apply(2.); 3]);
    }
}
