//! How the user's tone curves render in HDR, as Camera Raw renders them
//! (docs/records/hdr-stage1-results.md#tone-curves).
//!
//! Both curves work on values in the encoding a look's curve works in
//! ([`encode`]: sRGB up to graphics white, C¹-logarithmic up to ~16.29× white, and
//! C¹-linear above it), and both render exactly as in SDR below white. They differ
//! above it:
//!
//! - **The master point curve** keeps its own scale: it applies
//!   unchanged up to white and continues along its slope at its last point
//!   ([`ToneCurve::end_slope`], the spline's own, before clamping), so a curve that
//!   ends steeper than the identity brightens highlights and one that overshoots
//!   white and comes back to it darkens them. A curve whose last point is left of
//!   white continues from that point, below white too, where SDR holds its value.
//!   Its points can also lie above white, up to four stops
//!   ([`crate::color::curve::TOP`]): Camera Raw's extended point curve, the same spline
//!   on the same encoding. It isn't cut at white or at that top between its points.
//!   Because [`decode`] turns linear above ~16.29× white (`hdr_look::KNEE`), steep
//!   extensions grow linearly rather than exponentially above 16× white (for example,
//!   `(128, 100)` renders scene 11.8 as 25.76 against Camera Raw's 25.80).
//! - **The parametric curve** is laid over an axis from black to four stops above
//!   white ([`PARAMETRIC_TOP`]): its regions and splits divide that whole range, and
//!   values above it are left alone ([`parametric`]).
//!
//! Measured on gray ramps and color-patch charts (sensor white +4 stops, linear and
//! ACR3 profile curves, HDR limits 2, 4 and 8) through sixteen master point curves
//! (including steep left-of-white endpoints down to `(128, 255)`), four channel
//! curves, and nine parametric settings. Every master and channel point curve matches
//! Camera Raw 19.0.1 to 0.0001–0.0005 stop median error across the full HDR range up
//! to the 10,000-nit PQ ceiling. The parametric rule renders each within 0.063 stop
//! (median ≤ 0.016) below and above white, and applies before the point curve, as in SDR.
//!
//! - **A channel's point curve** renders by the master curve's rule, after it, on that
//!   channel of encoded ProPhoto RGB, as in SDR, but light up to four stops above white
//!   isn't taken past that ([`HdrChannelCurve`]).
pub use crate::camera_profiles::hdr_look::{decode, encode};
use crate::color::curve::{CurveLut, TOP, ToneCurve};

/// The value the parametric curve's axis ends at: four stops above graphics white.
pub const PARAMETRIC_TOP: f32 = crate::camera_profiles::hdr_look::PEAK;

/// The most a curve's extension renders: 16 stops above graphics white, eight above the
/// largest HDR limit's peak, whose roll-off takes it to that peak. A steep curve's
/// extension would otherwise decode to huge values before roll-off.
pub const CEILING: f32 = 65536.;

/// Whether `curve` renders as the identity in HDR: its points on the diagonal from
/// black, also when it ends left of white, as it continues along the diagonal there
/// (in SDR such a curve holds its last value).
pub fn renders_identity(curve: &ToneCurve) -> bool {
    curve.points.first() == Some(&[0., 0.]) && curve.points.iter().all(|p| p[0] == p[1])
}

/// A point curve as it renders in HDR, on [`encode`]d values.
#[derive(Clone, Debug, PartialEq)]
pub struct HdrPointCurve {
    /// Over 0 to white, or to `start` when that is above white.
    lut: CurveLut,
    /// Where the curve's extension starts: its last point.
    start: f32,
    /// The curve's value at `start`.
    value: f32,
    slope: f32,
}

impl HdrPointCurve {
    pub fn new(curve: &ToneCurve) -> Self {
        let slope = curve.end_slope();
        let [start, value] = curve.points.last().copied().unwrap_or([1.; 2]);
        let lut = CurveLut::hdr(curve, start.max(1.));
        Self {
            start,
            value,
            slope,
            lut,
        }
    }
    /// Where the curve's extension starts, its value there and its slope beyond, for
    /// the GPU port, which reads the curve's samples from its own copy of the same
    /// [`CurveLut`].
    pub fn extension(&self) -> [f32; 3] {
        [self.start, self.value, self.slope]
    }
    /// The curve's samples, even over 0 to white, or to where its extension starts when
    /// that is above white, for the GPU port.
    pub fn into_samples(self) -> CurveLut {
        self.lut
    }
    /// The encoded output for the encoded input `e`: the curve up to its last point, and
    /// on along its slope there above it. The result can fall below 0, which [`decode`]
    /// reads as 0.
    pub fn evaluate(&self, e: f32) -> f32 {
        if e <= self.start {
            self.lut.evaluate(e / self.start.max(1.))
        } else {
            self.value + self.slope * (e - self.start)
        }
    }
    /// Encoded output scaled by a mask's `CorrectionAmount` (`0..=2`):
    /// - `0 <= a <= 1`: `e + (f(e) - e) * a`
    /// - `1 < a <= 2`: `f(e) + (f(f(e)) - f(e)) * (a - 1)`
    pub fn evaluate_scaled(&self, e: f32, amount: f32) -> f32 {
        let a = amount.clamp(0., 2.);
        let f1 = self.evaluate(e);
        if (a - 1.).abs() < 1e-6 {
            f1
        } else if a <= 1. {
            e + (f1 - e) * a
        } else {
            let f2 = self.evaluate(f1.max(0.));
            f1 + (f2 - f1) * (a - 1.)
        }
    }
}

/// A channel's point curve as it renders in HDR: [`HdrPointCurve`], but inputs up to
/// [`TOP`] give at most that. Above it the curve goes on along its slope, or stays there
/// when it was past it already.
#[derive(Clone, Debug, PartialEq)]
pub struct HdrChannelCurve {
    curve: HdrPointCurve,
    stays: bool,
}

impl HdrChannelCurve {
    pub fn new(curve: &ToneCurve) -> Self {
        let curve = HdrPointCurve::new(curve);
        Self {
            // One that ends there goes on, whatever its samples round to.
            stays: curve.evaluate(TOP) > TOP + 1e-4,
            curve,
        }
    }
    /// The curve without that limit.
    pub fn curve(&self) -> &HdrPointCurve {
        &self.curve
    }
    /// Whether inputs above [`TOP`] stay at it.
    pub fn stays(&self) -> bool {
        self.stays
    }
    /// The encoded output for the encoded input `e`, as [`HdrPointCurve::evaluate`]'s.
    pub fn evaluate(&self, e: f32) -> f32 {
        let y = self.curve.evaluate(e);
        if e <= TOP || self.stays {
            y.min(TOP)
        } else {
            y
        }
    }
}

/// Camera Raw 18.7's master point curve with Refine Saturation (`amount` in 0–1; values
/// above 1 render as 1) in an HDR master, on [`encode`]d values: SDR's C1-smooth
/// hue-preserving curve and per-channel-luma Refine Saturation
/// ([`crate::color::curve::apply_master`]) without the upper bound at white.
pub fn apply_master(input: [f32; 3], curve: impl Fn(f32) -> f32, amount: f32) -> [f32; 3] {
    crate::color::curve::apply_master_unbounded_above(input, curve, amount)
}

/// Refine Saturation on the master point curve in HDR, on [`encode`]d values: `input`
/// before the curve, `curved` after the master curve, and `per_channel` after applying
/// the curve to each channel independently. SDR's rule
/// ([`crate::color::curve::refine_saturation`]) without its bound at white, which would
/// take the color out of light above white: the color keeps its channel differences from
/// before the curve, scaled down only as far as it must to stay above 0.
#[cfg(test)]
pub(crate) fn refine_saturation(
    input: [f32; 3],
    curved: [f32; 3],
    per_channel: [f32; 3],
    amount: f32,
) -> [f32; 3] {
    crate::color::curve::refine_saturation_unbounded_above(input, curved, per_channel, amount)
}

/// Levels (RAWmakase's black point, white point and midtone, which Camera Raw doesn't
/// have) on the encoded value `e` in HDR, rendered as Camera Raw renders a point curve
/// of the same shape ([`HdrPointCurve`]): as in SDR up to white, and along its slope
/// at white above it. That slope is 0 when the white point is below white, as a point
/// curve that reaches white early stays near it, and `1 / (midtone (1 − black))`
/// otherwise.
pub fn levels(e: f32, black: f32, white: f32, midtone: f32) -> f32 {
    let sdr = |e: f32| {
        ((e - black) / (white - black))
            .clamp(0., 1.)
            .powf(1. / midtone)
    };
    if e <= 1. {
        return sdr(e);
    }
    let slope = if white < 1. {
        0.
    } else {
        1. / (midtone * (1. - black))
    };
    sdr(1.) + slope * (e - 1.)
}

/// The parametric curve's HDR rendering of the encoded value `e`, given the curve
/// `curve` over 0–1 as SDR applies it: the curve laid over 0 to
/// [`encode`]`(`[`PARAMETRIC_TOP`]`)`, and `e` itself above that.
pub fn parametric(e: f32, curve: impl Fn(f32) -> f32) -> f32 {
    let top = encode(PARAMETRIC_TOP);
    if e >= top {
        e
    } else {
        curve(e.max(0.) / top) * top
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn natural(points: &[[f32; 2]]) -> ToneCurve {
        ToneCurve {
            points: points.iter().map(|p| [p[0] / 255., p[1] / 255.]).collect(),
            ..Default::default()
        }
    }

    fn render(curve: &ToneCurve, x: f32) -> f32 {
        decode(HdrPointCurve::new(curve).evaluate(encode(x)))
    }

    /// Refine Saturation in HDR keeps the color's channel differences from before the
    /// curve, as in SDR, but not within white: a color whose curved luma is near or
    /// above white keeps them in full, where SDR's would scale them down.
    #[test]
    fn hdr_refine_saturation_is_not_bounded_at_white() {
        let input = [1.3, 1.0, 0.8];
        let curved = [1.45, 1.15, 0.95];
        let per_channel = [1.42, 1.18, 0.90];
        let kept = refine_saturation(input, curved, per_channel, 0.);
        let luma = |p: [f32; 3]| 0.30 * p[0] + 0.59 * p[1] + 0.11 * p[2];
        assert!((luma(kept) - luma(per_channel)).abs() < 1e-5);
        for c in 0..3 {
            assert!(((kept[c] - kept[1]) - (input[c] - input[1])).abs() < 1e-5);
        }
        let sdr = crate::color::curve::refine_saturation(input, curved, per_channel, 0.);
        assert!(sdr[0] - sdr[2] < kept[0] - kept[2]);
        assert_eq!(refine_saturation(input, curved, per_channel, 1.), curved);
        // A dark color is still scaled down to stay above 0.
        let dark = refine_saturation([0.3, 0.05, 0.01], [0.1, 0.02, 0.0], [0.1, 0.02, 0.0], 0.);
        assert!(dark.iter().all(|v| *v >= -1e-6), "{dark:?}");
    }

    /// Above white on an S-curve, the HDR master curve matches Camera Raw 18.7's C1-smooth
    /// hue-preserving secant and per-channel-luma Refine Saturation.
    #[test]
    fn hdr_apply_master_matches_camera_raw_above_white() {
        let curve = HdrPointCurve::new(&natural(&[
            [0., 0.],
            [64., 50.],
            [128., 132.],
            [192., 210.],
            [255., 255.],
        ]));
        // Measured Camera Raw 18.7 encoded ProPhoto pixels on the HDR color-patch chart
        // (HDR limit 8) at Refine Saturation 100, 50, and 0 (frozen HDR family captures
        // 1304, 1298, and 1296 against default 1294).
        let p = [0.9311, 1.0001, 0.8546];
        let got_100 = apply_master(p, |e| curve.evaluate(e), 1.);
        let got_50 = apply_master(p, |e| curve.evaluate(e), 0.5);
        let got_0 = apply_master(p, |e| curve.evaluate(e), 0.);
        let want_100 = [0.9568, 1.0004, 0.9083];
        let want_50 = [0.9510, 1.0066, 0.8885];
        let want_0 = [0.9451, 1.0129, 0.8686];
        for c in 0..3 {
            assert!(
                (got_100[c] - want_100[c]).abs() < 2e-4,
                "100%: got {got_100:?}, want {want_100:?}"
            );
            // Above white, `hdr_look::encode` is a fitted approximation to Camera Raw's
            // HDR encoding, so 50% and 0% (which push G above 1.01) match within 2e-3.
            assert!(
                (got_50[c] - want_50[c]).abs() < 2e-3,
                "50%: got {got_50:?}, want {want_50:?}"
            );
            assert!(
                (got_0[c] - want_0[c]).abs() < 2e-3,
                "0%: got {got_0:?}, want {want_0:?}"
            );
        }
        let luma = |q: [f32; 3]| 0.30 * q[0] + 0.59 * q[1] + 0.11 * q[2];
        let per = p.map(|e| curve.evaluate(e).max(0.));
        assert!((luma(got_0) - luma(per)).abs() < 1e-5);
        for c in 0..3 {
            assert!((got_50[c] - 0.5 * (got_0[c] + got_100[c])).abs() < 1e-5);
        }
    }

    /// A curve whose last point is left of white continues from that point along its
    /// slope, below white too, where SDR holds its value: one that ends on the identity
    /// renders as the identity; another follows its end slope from its last point; and
    /// the left of the last point is the curve's own.
    #[test]
    fn a_curve_ending_left_of_white_continues_from_its_last_point() {
        let identity = natural(&[[0., 0.], [200., 200.]]);
        for x in [0.05, 0.5, 0.9, 1., 3., 15., 32., 64.] {
            let rendered = render(&identity, x);
            assert!((rendered / x - 1.).abs() < 1e-3, "{x}: {rendered}");
        }
        let curve = natural(&[[0., 0.], [128., 128.], [230., 240.]]);
        let hdr = HdrPointCurve::new(&curve);
        let (x0, y0, slope) = (230. / 255., 240. / 255., curve.end_slope());
        assert!((slope - 1.12).abs() < 0.01, "{slope}");
        for e in [0.95, 1., 1.3] {
            let expected = y0 + slope * (e - x0);
            assert!((hdr.evaluate(e) - expected).abs() < 1e-5, "{e}");
        }
        // A channel's curve on the diagonal renders its channel as the identity too.
        assert!(renders_identity(&identity));
        assert!(!renders_identity(&curve));
        let lut = CurveLut::new(&curve);
        assert_eq!(hdr.evaluate(0.6), lut.evaluate(0.6));
        // Steep left-of-white curves measured in Camera Raw 19.0.1 (linear profile,
        // HDR limit 8): (128, 140)(220, 255) up to 37.4× white, and (90, 110)(180, 255)
        // up to the 10,000-nit PQ ceiling.
        let steep220 = natural(&[[0., 0.], [128., 140.], [220., 255.]]);
        for (x, want) in [
            (0.93928_f32, 1.40678_f32),
            (1.95655, 4.03407),
            (5.87744, 17.91954),
            (10.19446, 29.67122),
            (14.73289, 37.41866),
        ] {
            let got = render(&steep220, x);
            assert!(
                (got / want).log2().abs() < 0.005,
                "m_220 at {x}: got {got}, want {want}"
            );
        }
        let steep180 = natural(&[[0., 0.], [90., 110.], [180., 255.]]);
        for (x, want) in [
            (0.93928_f32, 3.36865_f32),
            (1.95655, 15.75935),
            (4.07387, 38.22667),
            (5.87744, 48.90336),
        ] {
            let got = render(&steep180, x);
            assert!(
                (got / want).log2().abs() < 0.005,
                "m_180 at {x}: got {got}, want {want}"
            );
        }
    }

    /// Camera Raw 18.7's gray ramp through point curves, HDR limit 8, a linear
    /// profile: the input, and the rendered value.
    #[test]
    fn point_curves_render_as_camera_raw_renders_them() {
        // Each curve's points, and (input, rendered) pairs.
        type Case<'a> = (&'a [[f32; 2]], [(f32, f32); 4]);
        let cases: [Case; 5] = [
            (
                &[
                    [0., 0.],
                    [64., 44.],
                    [128., 132.],
                    [192., 214.],
                    [255., 255.],
                ],
                [
                    (0.3013, 0.3648),
                    (0.9798, 0.9899),
                    (3.8628, 1.8858),
                    (11.8173, 3.16),
                ],
            ),
            (
                &[[0., 0.], [128., 100.], [255., 255.]],
                [
                    (0.3013, 0.1957),
                    (0.9798, 0.9731),
                    (3.8628, 6.3877),
                    (11.8173, 25.7986),
                ],
            ),
            (
                &[[0., 0.], [230., 255.], [255., 255.]],
                [
                    (0.3013, 0.635),
                    (0.9798, 1.0012),
                    (3.8628, 0.9391),
                    (11.8173, 0.8965),
                ],
            ),
            (
                &[[0., 25.], [255., 255.]],
                [
                    (0.3013, 0.3493),
                    (0.9798, 0.9817),
                    (3.8628, 3.3385),
                    (11.8173, 9.0562),
                ],
            ),
            (
                &[[40., 0.], [255., 255.]],
                [
                    (0.3013, 0.2213),
                    (0.9798, 0.976),
                    (3.8628, 5.1197),
                    (11.8173, 19.3676),
                ],
            ),
        ];
        for (points, measured) in cases {
            let curve = natural(points);
            for (x, want) in measured {
                let got = render(&curve, x);
                let stops = (got / want).log2().abs();
                // Above ~16.29× white (`hdr_look::KNEE`), `decode` switches C¹-smoothly to
                // linear, matching Camera Raw's 25.80 for `(128, 100)` at 11.82.
                assert!(stops < 0.015, "{points:?} at {x}: {got} against {want}");
            }
        }
    }

    /// Camera Raw 18.7's gray ramp through one channel's point curve, HDR limit 8, a
    /// linear profile: the scene value, and that ProPhoto channel as rendered. The
    /// other channels stay the scene's.
    #[test]
    fn channel_curves_render_as_camera_raw_renders_them() {
        type Case<'a> = (&'a [[f32; 2]], [(f32, f32); 6]);
        let cases: [Case; 2] = [
            (
                &[[0., 0.], [128., 160.], [255., 255.]],
                [
                    (0.3041, 0.4558),
                    (0.9785, 0.9874),
                    (1.9928, 1.515),
                    (3.8574, 2.2305),
                    (7.8561, 3.388),
                    (11.7959, 4.5863),
                ],
            ),
            (
                &[[0., 0.], [128., 100.], [255., 255.]],
                [
                    (0.3041, 0.196),
                    (0.9785, 0.9752),
                    (1.9928, 2.5746),
                    (3.8574, 6.4009),
                    (7.8561, 16.0031),
                    (11.7959, 16.0029),
                ],
            ),
        ];
        for (points, measured) in cases {
            let curve = HdrChannelCurve::new(&natural(points));
            for (x, want) in measured {
                let got = decode(curve.evaluate(encode(x)));
                let stops = (got / want).log2().abs();
                // Far above white Camera Raw 18.7 drifts toward the input, by 0.09 stop in
                // red at 11.8; 19.1 no longer does (below).
                let allowed = if x > 10. { 0.1 } else { 0.03 };
                assert!(stops < allowed, "{points:?} at {x}: {got} against {want}");
            }
        }
    }

    /// Camera Raw 19.1, above four stops over white (16): a channel's curve that is past
    /// it there already stays, one that isn't goes on along its slope. Below, it is the point
    /// curve's own, held there, also between two points a step apart.
    #[test]
    fn channel_curves_stay_within_four_stops_of_white_up_to_there() {
        let through = |points: &[[f32; 2]]| HdrChannelCurve::new(&natural(points));
        let steep = through(&[[0., 0.], [128., 90.], [255., 255.]]);
        let extended = through(&[[0., 0.], [120., 170.], [300., 360.], [500., 500.]]);
        for (curve, measured) in [
            (
                &steep,
                [(4., 8.103), (8., 16.005), (24., 16.002), (40., 16.001)],
            ),
            (
                &extended,
                [(4., 6.421), (8., 10.294), (24., 21.063), (40., 31.161)],
            ),
        ] {
            for (x, want) in measured {
                let got = decode(curve.evaluate(encode(x)));
                assert!(
                    (got / want).log2().abs() < 0.01,
                    "{x}: {got} against {want}"
                );
            }
        }
        let step = through(&[[0., 0.], [127., 0.], [128., 500.]]);
        assert!((step.evaluate(128. / 255.) - TOP).abs() < 0.01);
        for curve in [&steep, &extended, &step] {
            for i in 0..=1960 {
                let e = i as f32 / 1000.;
                assert_eq!(curve.evaluate(e), curve.curve().evaluate(e).min(TOP));
            }
        }
    }

    /// Camera Raw 19.1's gray ramp through extended point curves, HDR limit 8, a linear
    /// profile: the input, and the rendered value. The first pulls the top end down, the
    /// next two brighten from below white, the fourth lifts black, and the last two
    /// overshoot white and four stops above it between their points, which nothing holds.
    #[test]
    fn curves_above_white_render_as_camera_raw_renders_them() {
        type Case<'a> = (&'a [[f32; 2]], &'a [(f32, f32)]);
        let cases: [Case; 6] = [
            (
                &[[0., 0.], [255., 255.], [500., 476.]],
                &[
                    (0.22365, 0.2327),
                    (1.0698, 1.06597),
                    (4.20697, 3.69176),
                    (13.09324, 9.97591),
                    (37.03555, 29.60333),
                ],
            ),
            (
                &[
                    [0., 0.],
                    [123., 162.],
                    [209., 309.],
                    [344., 452.],
                    [411., 500.],
                ],
                &[
                    (0.22365, 0.42204),
                    (1.0698, 3.67797),
                    (4.20697, 13.37477),
                    (13.09324, 26.28403),
                ],
            ),
            (&[[0., 0.], [90., 500.]], &[(0.04669, 2.33664)]),
            (
                &[[40., 0.], [255., 255.], [400., 450.]],
                &[
                    (0.22365, 0.13663),
                    (1.0698, 1.09096),
                    (4.20697, 7.33284),
                    (13.09324, 29.27458),
                ],
            ),
            (
                &[[0., 0.], [128., 220.], [255., 255.]],
                &[
                    (0.25153, 0.7802),
                    (0.75216, 1.0173),
                    (0.95118, 1.00423),
                    (7.86842, 0.86561),
                ],
            ),
            (
                &[[0., 0.], [200., 480.], [500., 500.]],
                &[
                    (0.19895, 2.1524),
                    (0.69579, 16.66318),
                    (2.95846, 29.65706),
                    (12.10724, 18.8715),
                ],
            ),
        ];
        for (points, measured) in cases {
            let curve = natural(points);
            curve.validate_extended().unwrap();
            for (x, want) in measured {
                let got = render(&curve, *x);
                let stops = (got / want).log2().abs();
                assert!(stops < 0.002, "{points:?} at {x}: {got} against {want}");
            }
        }
    }

    /// Below white the point curve renders as in SDR, on sRGB-encoded values.
    #[test]
    fn below_white_a_point_curve_is_its_sdr_curve() {
        let curve = natural(&[[0., 0.], [128., 160.], [255., 255.]]);
        let lut = CurveLut::new(&curve);
        let hdr = HdrPointCurve::new(&curve);
        for i in 0..=100 {
            let e = i as f32 / 100.;
            assert_eq!(hdr.evaluate(e), lut.evaluate(e));
        }
        // And it continues from its value at white without a step.
        assert!((hdr.evaluate(1.0001) - lut.evaluate(1.)).abs() < 1e-3);
    }

    /// The end slope is the spline's own derivative at its last point, not the clamped
    /// table's: a curve that overshoots white and comes back slopes down.
    #[test]
    fn the_end_slope_is_the_splines_unclamped_derivative() {
        let dark = natural(&[[0., 0.], [128., 100.], [255., 255.]]);
        assert!(
            (dark.end_slope() - 1.33).abs() < 0.01,
            "{}",
            dark.end_slope()
        );
        let clip = natural(&[[0., 0.], [230., 255.], [255., 255.]]);
        assert!(
            (clip.end_slope() + 0.054).abs() < 0.002,
            "{}",
            clip.end_slope()
        );
        assert_eq!(ToneCurve::default().end_slope(), 1.);
        let linear = ToneCurve {
            points: vec![[0., 0.], [0.5, 0.25], [1., 1.]],
            smooth: false,
            natural: false,
        };
        assert_eq!(linear.end_slope(), 1.5);
    }

    /// Levels renders as in SDR below white and continues along its slope at white
    /// without a step; with its white point below white it holds white above it.
    #[test]
    fn levels_continue_along_their_slope_at_white() {
        let sdr = |e: f32, b: f32, w: f32, m: f32| ((e - b) / (w - b)).clamp(0., 1.).powf(1. / m);
        for (b, w, m) in [(0., 1., 1.), (0.1, 1., 1.), (0., 1., 1.5), (0.05, 0.9, 0.8)] {
            for i in 0..=100 {
                let e = i as f32 / 100.;
                assert_eq!(levels(e, b, w, m), sdr(e, b, w, m));
            }
            assert!((levels(1.0001, b, w, m) - levels(1., b, w, m)).abs() < 1e-3);
        }
        assert_eq!(levels(1.5, 0., 1., 1.), 1.5);
        // Black 0.1, midtone 1.5: slope 1 / (1.5 × 0.9) above white.
        assert!((levels(2., 0.1, 1., 1.5) - (1. + 1. / 1.35)).abs() < 1e-5);
        assert_eq!(levels(1.8, 0.05, 0.9, 0.8), 1.);
    }

    #[test]
    fn the_parametric_axis_spans_four_stops_above_white() {
        let identity = |x: f32| x;
        for x in [0., 0.01, 0.5, 1., 4., 15.9, 16., 40.] {
            let e = encode(x);
            assert!((parametric(e, identity) - e).abs() < 1e-5);
        }
        // A curve that doubles its input near black reaches further up the encoding
        // than in SDR, and nothing above the top moves.
        let top = encode(PARAMETRIC_TOP);
        assert!((parametric(top * 0.25, |x| x * 2.) - top * 0.5).abs() < 1e-5);
        assert_eq!(parametric(encode(20.), |_| 0.), encode(20.));
    }

    /// Mask curve scaling with `CorrectionAmount`: 0 is identity, 1 matches `evaluate`,
    /// 0.5 blends halfway in encoded space, and 1.5–2.0 extrapolate via `f(f(e))`.
    #[test]
    fn scaled_point_curve_follows_correction_amount() {
        let curve = natural(&[[0., 0.], [128., 160.], [255., 255.]]);
        let hdr = HdrPointCurve::new(&curve);
        for x in [0.1f32, 0.5, 1.0, 4.0, 12.0, 32.0, 64.0] {
            let e = encode(x);
            let f1 = hdr.evaluate(e);
            let f2 = hdr.evaluate(f1);
            assert_eq!(hdr.evaluate_scaled(e, 0.), e, "a=0 must be identity at {x}");
            assert!((hdr.evaluate_scaled(e, 1.) - f1).abs() < 1e-5, "{x}");
            assert!(
                (hdr.evaluate_scaled(e, 0.5) - (e + 0.5 * (f1 - e))).abs() < 1e-5,
                "{x}"
            );
            assert!(
                (hdr.evaluate_scaled(e, 1.5) - (f1 + 0.5 * (f2 - f1))).abs() < 1e-5,
                "{x}"
            );
            assert!((hdr.evaluate_scaled(e, 2.0) - f2).abs() < 1e-5, "{x}");
        }
    }
}
