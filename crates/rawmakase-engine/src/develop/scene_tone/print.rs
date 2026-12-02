//! The scene tone stage of a converted negative, which renders as a print
//! ([`crate::develop::negative::renders_as_print`]): no default white point or default
//! black, so the positive stays linear up to white, and a shoulder that rolls the
//! frame's highlights above white off into it, towards neutral white.
//!
//! A photo's default white point maps the sensor's white to 1 with a shoulder from
//! about 0.25 of scene value, and its default black darkens the deepest shadows: a
//! rendition of a scene for display. A converted negative is a print already, its
//! `dmax` at 1 and its midtones where Auto put them; that rendition compressed a
//! chart's white from L* 97.8 to 85.7 while leaving its middle grey where it was.

use super::PhotoMeasures;

/// Where the shoulder starts, in scene value after Exposure: below it the print is
/// left as it is. A shoulder that brings the brightest values down to 1 smoothly has to
/// start below 1; from 0.8 even a frame with highlights far above white keeps a
/// chart's white patch (0.94 linear, L* 97.8) at 0.88 or above (L* 95).
pub(crate) const KNEE: f32 = 0.8;

/// The shoulder above [`KNEE`]: `KNEE + d / (1 + c·d)` with `d = x − KNEE`, which
/// leaves the knee with slope 1 and reaches 1 at the frame's brightest value. Values
/// above that go on rising slowly, and the white curve clips them at 1.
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
    /// `c`: 0 when the frame has nothing above white to roll off; at most
    /// `1 / (1 − KNEE)`, which reaches 1 only far above white.
    curvature: f32,
}

impl PrintCurve {
    /// The shoulder that renders scene value `top` (linear, after Exposure, the frame's
    /// brightest) at 1; none above the knee when `top` is at or below white.
    pub(crate) fn reaching(top: f32) -> Self {
        Self {
            curvature: if top > 1. {
                1. / (1. - KNEE) - 1. / (top - KNEE)
            } else {
                0.
            },
        }
    }

    pub(crate) fn apply(&self, x: f32) -> f32 {
        if x <= KNEE || self.curvature == 0. {
            return x;
        }
        // `d / (1 + c·d)`, written so a huge `d` doesn't overflow.
        KNEE + 1. / (1. / (x - KNEE) + self.curvature)
    }

    /// Linear ProPhoto `p` through the shoulder, DNG RGBTone fashion (its brightest and
    /// darkest channels curved, the middle one keeping its place, negative channels
    /// held at 0), and above white `1 − 1/x²` of the way to neutral at the shoulder's
    /// value of its brightest channel `x`. Up to white a colour keeps its hue and
    /// chroma.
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

    /// What the GPU port reads (`slot::SCENE_PRINT`): the knee and the curvature.
    pub(crate) fn gpu(&self) -> [f32; 2] {
        [KNEE, self.curvature]
    }
}

/// `measures` as the white curves of a print read them at `exposure` stops: its levels
/// through `shoulder`, and the sensor's white at 1, so the default curve is the
/// identity up to white (without a default black, `GlobalTone::new`'s `black_point`
/// false) and positive Whites stretches toward the print's own levels. Log2 values at
/// Exposure 0, as [`PhotoMeasures`] keeps them.
pub(super) fn measures(
    measures: &PhotoMeasures,
    exposure: f32,
    shoulder: PrintCurve,
) -> PhotoMeasures {
    let level = |log: f32| shoulder.apply((log + exposure).exp2()).log2() - exposure;
    PhotoMeasures {
        sensor_white: -exposure,
        max: level(measures.max),
        min: level(measures.min),
        dark: level(measures.dark),
        p99: level(measures.p99),
        whites_p99: level(measures.whites_p99),
        whites_p01: level(measures.whites_p01),
        rendered: false,
        contrast_pivot: measures.contrast_pivot,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shoulder leaves values up to the knee alone, joins them with slope 1, brings
    /// the frame's brightest value to 1 and rises on, more and more slowly, above it.
    #[test]
    fn the_shoulder_reaches_white_at_the_frames_brightest() {
        for top in [1., 0.5, f32::NAN] {
            let s = PrintCurve::reaching(top);
            assert!(
                [0.5, 0.9, 1., 2.].iter().all(|x| s.apply(*x) == *x),
                "{top}"
            );
        }
        for top in [1.01, 1.4, 4., 64.] {
            let s = PrintCurve::reaching(top);
            assert_eq!(s.apply(0.5), 0.5);
            assert_eq!(s.apply(KNEE), KNEE);
            assert!((s.apply(KNEE + 1e-3) - (KNEE + 1e-3)).abs() < 1e-5, "{top}");
            assert!((s.apply(top) - 1.).abs() < 1e-5, "{top}");
            let (a, b, c) = (s.apply(top), s.apply(top + 1.), s.apply(top + 2.));
            assert!(a < b && b < c && c - b < b - a, "{top}: {a} {b} {c}");
        }
        // However far above white the frame reaches, a chart's white stays near it.
        let far = PrintCurve::reaching(f32::MAX);
        assert!(far.apply(0.944) > 0.88, "{}", far.apply(0.944));
        assert!(far.apply(f32::MAX) <= 1.);
    }

    /// Up to white a colour renders through the shoulder alone, its hue and chroma
    /// kept; above it the colour goes towards neutral white, the further the brighter,
    /// so channels far above white by different amounts end at white together. The
    /// shoulder alone keeps a colour's spread above white: only the roll-off narrows
    /// it.
    #[test]
    fn above_white_a_colour_goes_towards_neutral_white() {
        let s = PrintCurve::reaching(3.);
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
