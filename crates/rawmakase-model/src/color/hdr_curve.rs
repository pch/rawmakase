//! How the user's tone curves render in HDR, as Camera Raw 18.7 renders them
//! (docs/records/hdr-stage1-results.md#tone-curves).
//!
//! Both curves work on values in the encoding a look's curve works in
//! ([`encode`]: sRGB's up to graphics white, logarithmic above it), and both render
//! exactly as in SDR below white. They differ above it:
//!
//! - **The master point curve** keeps its own scale: it applies
//!   unchanged up to white and continues along its slope at its last point
//!   ([`ToneCurve::end_slope`], the spline's own, before clamping), so a curve that
//!   ends steeper than the identity brightens highlights and one that overshoots
//!   white and comes back to it darkens them. A curve whose last point is left of
//!   white continues from that point, below white too, where SDR holds its value.
//! - **The parametric curve** is laid over an axis from black to four stops above
//!   white ([`PARAMETRIC_TOP`]): its regions and splits divide that whole range, and
//!   values above it are left alone ([`parametric`]).
//!
//! Measured on gray ramps (sensor white +4 stops, a linear and the ACR3 profile curve,
//! HDR limit 8) through nine point curves and nine parametric settings. Up to four
//! stops above white, the point-curve rule renders each within 0.05 stop (median
//! 0.004–0.046). Camera Raw holds a curve's output back above 16 times white, toward
//! about 49 ([`hold`]): a curve through (128, 100) renders scene 11.8 as 25.8, where
//! its slope alone would reach 31.2; with the hold, 26.3 (0.027 stop). The
//! parametric rule renders each within 0.063 stop (median ≤ 0.016) below and above
//! white, at HDR limits 2, 4 and 8, and the parametric curve applies before the point
//! curve, as in SDR. Above four stops, Camera Raw's point curves drift toward the
//! input, as its look curves do.
//!
//! - **A channel's point curve** renders by the master curve's rule, after it, on that
//!   channel of encoded ProPhoto RGB, as in SDR; its output holds at 16 ([`channel`]).
//!   Measured on the gray ramp through a red curve that brightens and a blue curve that
//!   darkens: within 0.03 stop from white to scene 8, and blue through (128, 100) holds
//!   at 16.003 from scene 7.9. Above scene 8 Camera Raw's red drifts toward the input,
//!   as its master curves do (0.26 stop at scene 15).
pub use crate::camera_profiles::hdr_look::{decode, encode};
use crate::color::curve::{CurveLut, ToneCurve};

/// The value the parametric curve's axis ends at: four stops above graphics white.
pub const PARAMETRIC_TOP: f32 = crate::camera_profiles::hdr_look::PEAK;

/// The most a curve's extension renders: 16 stops above graphics white, eight above the
/// largest HDR limit's peak, whose roll-off takes it to that peak. A steep curve's
/// extension would otherwise decode to infinity, which sharpening and resizing turn
/// into NaN.
pub const CEILING: f32 = 65536.;

/// The encoded value Camera Raw 18.7 holds a steep point curve's HDR output toward:
/// 49.26 times white. Its output follows the curve's extension up to four stops above
/// white ([`PARAMETRIC_TOP`]'s encoding) and rolls off toward this above it, whatever the HDR
/// limit (curves through (128, 140) and (220, 255), (90, 110) and (180, 255), and a
/// profile curve, on gray ramps at limit 8; docs/records/hdr-stage1-results.md#tone-curves).
pub const HOLD: f32 = 2.2723;

/// The most a point curve whose last point is left of white may reach at white,
/// continued from that point along its slope ([`HdrPointCurve::value_at_white`]), for
/// the HDR master to render it. Camera Raw 18.7 continues such a curve from its last
/// point, below white too. On six photos that rule renders a curve through (128, 128)
/// and (230, 240), which reaches 1.051, within the acceptance rule (median 0.008 stop
/// above white, allowed 0.011), and one through (0, 0) and (200, 200) as the identity;
/// one through (128, 140) and (220, 255), which reaches 1.176, misses (0.017), and one
/// through (90, 110) and (180, 255) misses further on the gray and color patches
/// (docs/records/hdr-stage1-results.md#tone-curves).
pub const LEFT_END_MEASURED: f32 = 1.06;

/// A point curve's encoded HDR output `e` held toward [`HOLD`] from [`PARAMETRIC_TOP`]'s encoding
/// up: unchanged below it, then an exponential approach with the same slope there.
pub fn hold(e: f32) -> f32 {
    let knee = encode(PARAMETRIC_TOP);
    if e <= knee {
        return e;
    }
    let room = HOLD - knee;
    knee + room * (1. - (-(e - knee) / room).exp())
}

/// Whether `curve` renders as the identity in HDR: its points on the diagonal from
/// black, also when it ends left of white, as it continues along the diagonal there
/// (in SDR such a curve holds its last value).
pub fn renders_identity(curve: &ToneCurve) -> bool {
    curve.points.first() == Some(&[0., 0.]) && curve.points.iter().all(|p| p[0] == p[1])
}

/// A point curve as it renders in HDR, on [`encode`]d values.
#[derive(Clone, Debug, PartialEq)]
pub struct HdrPointCurve {
    lut: CurveLut,
    /// Where the curve's extension starts: white, or its last point when that is left
    /// of white.
    start: f32,
    /// The curve's value at `start`.
    value: f32,
    slope: f32,
    /// Whether its output is held above four stops over white ([`hold`]): a curve
    /// that doesn't render as the identity.
    holds: bool,
}

impl HdrPointCurve {
    pub fn new(curve: &ToneCurve) -> Self {
        let slope = curve.end_slope();
        let lut = CurveLut::new(curve);
        let (start, value) = match curve.points.last() {
            Some(&[x, y]) if x < 1. => (x, y),
            _ => (1., lut.evaluate(1.)),
        };
        Self {
            start,
            value,
            slope,
            holds: !renders_identity(curve),
            lut,
        }
    }
    /// The curve's extension at white: at most [`LEFT_END_MEASURED`] for one whose last
    /// point is left of white, whose extension starts there.
    pub fn value_at_white(&self) -> f32 {
        self.value + self.slope * (1. - self.start)
    }
    /// Whether its output is held above four stops over white ([`hold`]).
    pub fn holds(&self) -> bool {
        self.holds
    }
    /// Where the curve's extension starts, its value there and its slope beyond, for
    /// the GPU port, which reads the curve's samples from its own copy of the same
    /// [`CurveLut`].
    pub fn extension(&self) -> [f32; 3] {
        [self.start, self.value, self.slope]
    }
    /// The unheld encoded output for the encoded input `e` (before [`hold`]): the curve
    /// up to white, or to its last point when that is left of white, and on along its
    /// slope there above it.
    pub fn evaluate_unheld(&self, e: f32) -> f32 {
        if e <= self.start {
            self.lut.evaluate(e)
        } else {
            self.value + self.slope * (e - self.start)
        }
    }
    /// Unheld encoded output scaled by a mask's `CorrectionAmount` (`0..=2`):
    /// - `0 <= a <= 1`: `e + (f(e) - e) * a`
    /// - `1 < a <= 2`: `f(e) + (f(f(e)) - f(e)) * (a - 1)`
    pub fn evaluate_scaled_unheld(&self, e: f32, amount: f32) -> f32 {
        let a = amount.clamp(0., 2.);
        let f1 = self.evaluate_unheld(e);
        if (a - 1.).abs() < 1e-6 {
            f1
        } else if a <= 1. {
            e + (f1 - e) * a
        } else {
            let f2 = self.evaluate_unheld(f1.max(0.));
            f1 + (f2 - f1) * (a - 1.)
        }
    }
    /// Encoded output scaled by a mask's `CorrectionAmount` (`0..=2`), applying [`hold`]
    /// when the curve is not the identity. For `amount <= 1` this blends linearly from
    /// `e` to [`Self::evaluate`]`(e)`, so `amount = 0` is an exact identity at every
    /// brightness (including above 16× white) with no discontinuity as `amount -> 0+`.
    pub fn evaluate_scaled(&self, e: f32, amount: f32) -> f32 {
        let a = amount.clamp(0., 2.);
        if a <= 1. {
            let f1 = self.evaluate(e);
            if (a - 1.).abs() < 1e-6 {
                f1
            } else {
                e + (f1 - e) * a
            }
        } else {
            let out = self.evaluate_scaled_unheld(e, a);
            if self.holds { hold(out) } else { out }
        }
    }
    /// The encoded output for the encoded input `e`: the curve up to white, or to its
    /// last point when that is left of white, and on along its slope there above it.
    /// The result can fall below 0, which [`decode`] reads as 0.
    pub fn evaluate(&self, e: f32) -> f32 {
        let out = self.evaluate_unheld(e);
        if self.holds { hold(out) } else { out }
    }
}

/// The linear value one channel's curve renders the encoded value `e` as: the curve's
/// HDR rendering ([`HdrPointCurve::evaluate`]), held at [`PARAMETRIC_TOP`] (16), as
/// Camera Raw holds a channel's output there, and not below 0.
pub fn channel(curve: &HdrPointCurve, e: f32) -> f32 {
    decode(curve.evaluate(e)).min(PARAMETRIC_TOP)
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
        assert!((hdr.value_at_white() - 1.051).abs() < 1e-3);
        assert!(hdr.value_at_white() <= LEFT_END_MEASURED);
        // A channel's curve on the diagonal renders its channel as the identity too,
        // not held at 16.
        assert!(renders_identity(&identity));
        assert!(!renders_identity(&curve));
        let lut = CurveLut::new(&curve);
        assert_eq!(hdr.evaluate(0.6), lut.evaluate(0.6));
        let steep = HdrPointCurve::new(&natural(&[[0., 0.], [128., 140.], [220., 255.]]));
        assert!(steep.value_at_white() > LEFT_END_MEASURED);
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
                // Camera Raw holds back outputs far above 16 ([`hold`]): the curve
                // that ends steepest renders 11.8 as 25.8, the slope alone 31.2.
                assert!(stops < 0.06, "{points:?} at {x}: {got} against {want}");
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
            let curve = HdrPointCurve::new(&natural(points));
            for (x, want) in measured {
                let got = channel(&curve, encode(x));
                let stops = (got / want).log2().abs();
                // Far above white Camera Raw drifts toward the input, as for the master
                // curve: red at 11.8 departs by 0.09 stop.
                let allowed = if x > 10. { 0.28 } else { 0.03 };
                assert!(stops < allowed, "{points:?} at {x}: {got} against {want}");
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
            let f1 = hdr.evaluate_unheld(e);
            let f2 = hdr.evaluate_unheld(f1);
            assert_eq!(hdr.evaluate_scaled(e, 0.), e, "a=0 must be identity at {x}");
            assert!(
                (hdr.evaluate_scaled(e, 1.) - hdr.evaluate(e)).abs() < 1e-5,
                "{x}"
            );
            // Continuous as Amount leaves 0% even above 16x white (no hold jump).
            let near_zero = hdr.evaluate_scaled(e, 0.01);
            assert!(
                (near_zero - e).abs() < 0.02 * (hdr.evaluate(e) - e).abs() + 1e-5,
                "discontinuity at a=0.01 for x={x}: {near_zero} vs {e}"
            );
            assert!(
                (hdr.evaluate_scaled_unheld(e, 0.5) - (e + 0.5 * (f1 - e))).abs() < 1e-5,
                "{x}"
            );
            assert!(
                (hdr.evaluate_scaled_unheld(e, 1.5) - (f1 + 0.5 * (f2 - f1))).abs() < 1e-5,
                "{x}"
            );
            assert!(
                (hdr.evaluate_scaled_unheld(e, 2.0) - f2).abs() < 1e-5,
                "{x}"
            );
        }
        // A steep curve ending left of white scales its white value with Amount.
        let left_ok = HdrPointCurve::new(&natural(&[[0., 0.], [128., 128.], [230., 240.]]));
        assert!(left_ok.evaluate_scaled_unheld(1., 1.0) <= LEFT_END_MEASURED);
        assert!(left_ok.evaluate_scaled_unheld(1., 2.0) > LEFT_END_MEASURED);
    }
}
