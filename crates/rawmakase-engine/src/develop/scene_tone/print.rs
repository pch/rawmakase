//! The scene tone stage of a converted negative, which renders as a print
//! ([`crate::develop::negative::renders_as_print`]): no default white point or default
//! black, so the positive stays linear up to white, and a shoulder that rolls the
//! frame's highlights above white off into it.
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
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shoulder {
    /// `c`: 0 would be no shoulder; at most `1 / (1 − KNEE)`, which reaches 1 only far
    /// above white.
    curvature: f32,
}

impl Shoulder {
    /// The shoulder that renders scene value `top` (linear, after Exposure) at 1, or
    /// none when `top` is at or below white: nothing to roll off.
    pub(crate) fn reaching(top: f32) -> Option<Self> {
        (top > 1.).then(|| Self {
            curvature: 1. / (1. - KNEE) - 1. / (top - KNEE),
        })
    }

    pub(crate) fn apply(&self, x: f32) -> f32 {
        if x <= KNEE {
            return x;
        }
        // `d / (1 + c·d)`, written so a huge `d` doesn't overflow.
        KNEE + 1. / (1. / (x - KNEE) + self.curvature)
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
    shoulder: Option<Shoulder>,
) -> PhotoMeasures {
    let level = |log: f32| match shoulder {
        Some(s) => s.apply((log + exposure).exp2()).log2() - exposure,
        None => log,
    };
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
        assert_eq!(Shoulder::reaching(1.), None);
        assert_eq!(Shoulder::reaching(0.5), None);
        assert_eq!(Shoulder::reaching(f32::NAN), None);
        for top in [1.01, 1.4, 4., 64.] {
            let s = Shoulder::reaching(top).unwrap();
            assert_eq!(s.apply(0.5), 0.5);
            assert_eq!(s.apply(KNEE), KNEE);
            assert!((s.apply(KNEE + 1e-3) - (KNEE + 1e-3)).abs() < 1e-5, "{top}");
            assert!((s.apply(top) - 1.).abs() < 1e-5, "{top}");
            let (a, b, c) = (s.apply(top), s.apply(top + 1.), s.apply(top + 2.));
            assert!(a < b && b < c && c - b < b - a, "{top}: {a} {b} {c}");
        }
        // However far above white the frame reaches, a chart's white stays near it.
        let far = Shoulder::reaching(f32::MAX).unwrap();
        assert!(far.apply(0.944) > 0.88, "{}", far.apply(0.944));
        assert!(far.apply(f32::MAX) <= 1.);
    }
}
