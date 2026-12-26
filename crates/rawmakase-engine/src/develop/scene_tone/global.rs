//! The scene tone stage's global curves, measured in Camera Raw 18.7 on neutral ramps
//! (`scripts/corpus/scene-tone-tables.py`): the white point with Whites, then Blacks.
//!
//! - `white3.bin`: output per sensor white (log2, −3 to 4 in half stops), stops the
//!   photo's maximum is below it (0 to 5 in half stops) and Whites (−100 to 100 in steps
//!   of 12.5), at log2(x / maximum) −14 to 0 in eighth stops; 16-bit, 0–65535 for 0–1.
//!   Positive Whites stretches toward the photo's maximum, so the curve needs both; on
//!   photos that level is `PhotoMeasures::whites_top`.
//! - `white.bin`: output per white point W* (log2, −1 to 5 in quarter stops) and Whites,
//!   at log2 scene values −16 to 6 in eighth stops, f32. Used at Whites 0 for the shoulder
//!   above a photo's maximum (specks brighter than it) and the toe at W* = 1, and across
//!   all Whites ≤ 0 rows when `sensor < 0` (`W* ∈ [−1, 0)`).
//! - `blacks.bin`: the default render's output to the Blacks render's, per black key
//!   (log2 of the photo's darkest level: −8, then −6.5 to −2 in half stops) and Blacks,
//!   at log2 outputs −16 to 0 in eighth stops, f32.
//! - `default_black.bin`: measured DefaultBlackRender None → Auto transfers,
//!   per absolute scene dark key (−14 to −7 in half stops), at log2 outputs
//!   −16 to 0 in eighth stops, f32. The key includes Exposure and camera baseline
//!   exposure. The response stops changing above −7; lower tails continue with
//!   the first measured sample's ratio. The white tables already include their
//!   calibration's black response (darkest patch 14 stops below their maximum).
//!   `black_correction` replaces it with the photo's response, rather than adding
//!   a second black curve. CPU and GPU use the same composed samples.
//!
//! - `blacks_none.bin`: the output without the default black (DefaultBlackRender None)
//!   to its positive Blacks render, at Blacks 0 to +100 in steps of 12.5, over log2
//!   outputs −16 to 0 in eighth stops, f32. Camera Raw's positive Blacks is a function
//!   of the scene value, not of the default render: with the default black, Blacks +25
//!   renders exactly as no default black at Blacks 0, and +100 as no default black at
//!   +100, whatever the photo's dark key ([`positive_blacks`]).
//!
//! - `masks.bin`: a mask's Whites, then its Blacks: the global stage's output to the
//!   output with the mask, at −1, −0.75, −0.5, −0.25, 0.25, 0.5, 0.75 and 1, over log2
//!   outputs −16 to 0 in eighth stops, f32. Camera Raw applies them after the global
//!   curves, the same at every white point.
//!
//! All include Camera Raw's black point (its toe). Values between the measured ones are
//! interpolated linearly, except `white.bin` at negative white points (`W* ∈ [−1, 0)`),
//! which interpolates geometrically at fixed `u = log2(x) − W*`.

static WHITE3: &[u8] = include_bytes!("white3.bin");
static WHITE: &[u8] = include_bytes!("white.bin");
static BLACKS: &[u8] = include_bytes!("blacks.bin");
static MASKS: &[u8] = include_bytes!("masks.bin");
static DEFAULT_BLACK: &[u8] = include_bytes!("default_black.bin");
static BLACKS_NONE: &[u8] = include_bytes!("blacks_none.bin");
/// Horizontal shift in log2 scene value per stop of `m_norm` below −5.0 for each
/// positive Whites slider row (0 to +100 in steps of 12.5), measured from `white3.bin`
/// at `sensor = 0.0` between `below = 4.0` and `below = 5.0`. At Whites +100 (`alpha = 1`),
/// Camera Raw's curve is scale-invariant in `log2(x) - m_norm`; at Whites 0 (`alpha = 0`),
/// the stretch vanishes continuously.
const POS_WHITES_EXTRAP_ALPHA: [f32; 9] = [0., 0.002, 0.015, 0.063, 0.209, 0.426, 0.646, 0.814, 1.];
/// Rows of `blacks_none.bin`: Blacks 0 to 1 in steps of [`SLIDER_STEP`].
const NONE_ROWS: usize = 9;
/// The Blacks position at which Camera Raw has removed the default black: +25 renders
/// as a profile without one does at 0, and the rest of the slider as that profile's
/// Blacks from 0 to +100 (measured on ramps with dark keys −14 to −8, 2026-11-12).
const BLACK_REMOVED: f32 = 0.25;
/// Absolute scene log luminance of the darkest region, including Exposure.
/// The measured response stops changing above −7 stops.
const DEFAULT_BLACK_KEYS: [f32; 15] = [
    -14., -13.5, -13., -12.5, -12., -11.5, -11., -10.5, -10., -9.5, -9., -8.5, -8., -7.5, -7.,
];
/// The toe's output above which, without a black point, the white curves resolve it.
const LINEAR_TOE: f32 = 1. / 512.;
/// The masks' slider positions in `masks.bin`; 0 is the identity.
pub(crate) const MASK_VALUES: [f32; 8] = [-1., -0.75, -0.5, -0.25, 0.25, 0.5, 0.75, 1.];

/// log2 sensor whites of `white3.bin` and the stops below them.
const SENSOR_FIRST: f32 = -3.;
const SENSOR_STEP: f32 = 0.5;
const SENSORS: usize = 15;
const BELOW_STEP: f32 = 0.5;
const BELOWS: usize = 11;
/// log2(x / maximum) of `white3.bin`'s samples.
pub(crate) const U_FIRST: f32 = -14.;
pub(crate) const U_STEP: f32 = 0.125;
pub(crate) const U_SAMPLES: usize = 113;
/// log2 W* of `white.bin`'s first white point and the step between them.
const WHITE_FIRST: f32 = -1.;
const WHITE_STEP: f32 = 0.25;
const WHITE_POINTS: usize = 25;
/// Whites and Blacks, −1 to 1 in steps of 0.125.
pub(crate) const SLIDER_STEP: f32 = 0.125;
pub(crate) const SLIDERS: usize = 17;
/// log2 scene values of `white.bin`'s samples.
pub(crate) const T_FIRST: f32 = -16.;
pub(crate) const T_STEP: f32 = 0.125;
pub(crate) const T_SAMPLES: usize = 177;
pub(crate) const BLACK_KEYS: [f32; 11] =
    [-8., -6.5, -6., -5.5, -5., -4.5, -4., -3.5, -3., -2.5, -2.];
/// log2 outputs of the blacks table's samples.
pub(crate) const Y_FIRST: f32 = -16.;
pub(crate) const Y_STEP: f32 = 0.125;
pub(crate) const Y_SAMPLES: usize = 129;
/// Rows of a mask's black response: its total Shadows from −1 to 1 in tenths.
pub(crate) const SHADOW_BLACK_ROWS: usize = 21;

fn value(data: &[u8], i: usize) -> f32 {
    f32::from_le_bytes([
        data[4 * i],
        data[4 * i + 1],
        data[4 * i + 2],
        data[4 * i + 3],
    ])
}
fn value16(data: &[u8], i: usize) -> f32 {
    u16::from_le_bytes([data[2 * i], data[2 * i + 1]]) as f32 / 65535.
}
/// The two measured positions around `v` on a grid from `first` in `step`s of `n`
/// positions (clamped to it), and the weight of the upper one.
fn bracket(v: f32, first: f32, step: f32, n: usize) -> (usize, f32) {
    let f = ((v - first) / step).clamp(0., (n - 1) as f32);
    let i = (f as usize).min(n - 2);
    (i, f - i as f32)
}
fn bracket_in(values: &[f32], v: f32) -> (usize, f32) {
    let v = v.clamp(values[0], values[values.len() - 1]);
    let i = values
        .windows(2)
        .position(|w| v <= w[1])
        .unwrap_or(values.len() - 2);
    (i, (v - values[i]) / (values[i + 1] - values[i]))
}
/// A curve sampled at log2 inputs `first`, `first + step`, …: linear below the first
/// sample, as the stage is in deep shadows, and constant above the last.
pub(crate) fn evaluate(samples: &[f32], first: f32, step: f32, x: f32) -> f32 {
    evaluate_with(first, step, samples.len(), x, |k| samples[k])
}
/// [`evaluate`] with the samples read on demand.
fn evaluate_with(first: f32, step: f32, n: usize, x: f32, at: impl Fn(usize) -> f32) -> f32 {
    let low = first.exp2();
    if x <= low {
        return x * at(0) / low;
    }
    let f = (x.log2() - first) / step;
    if f >= (n - 1) as f32 {
        return at(n - 1);
    }
    let i = f as usize;
    let t = f - i as f32;
    at(i) * (1. - t) + at(i + 1) * t
}

/// The global part of a render's scene tone stage: the white point and Whites as one
/// curve applied DNG RGBTone fashion (the brightest and darkest channel curved, the
/// middle one keeping its place), then Blacks on each channel.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GlobalTone {
    /// log2 of the level Whites stretches toward (at the render's Exposure), within the
    /// measured range of sensor whites and maxima.
    top: f32,
    black_key: f32,
    black_point: bool,
    rendered: bool,
    whites: f32,
    blacks: f32,
    /// The white curves of this photo's sensor white and maximum, one per Whites
    /// position, over log2(x / maximum).
    rows: Box<[[f32; U_SAMPLES]; SLIDERS]>,
    /// The curve at the recipe's Whites.
    white: [f32; U_SAMPLES],
    /// Above the maximum: the default curve at the photo's white point, over log2 x.
    tail: Box<[f32; T_SAMPLES]>,
    /// Without a black point: the toe to divide out (the default curve at W* = 1).
    toe: Option<Box<[f32; T_SAMPLES]>>,
    /// Without a black point: the scene value below which the curve continues linearly,
    /// where the 16-bit white curves no longer resolve the toe.
    linear_below: f32,
    /// SDR negative Whites transfer (default white-curve output -> negative Whites output)
    /// sampled uniformly on linear `[0, 1]`, applied as a scalar gain on
    /// `L255 = 0.25 R + 0.50 G + 0.25 B`.
    neg_whites: Option<Box<[f32; Y_SAMPLES]>>,
    /// Replace the black response already in the white calibration with the photo's
    /// response, over log2 white-curve outputs. Absent for DefaultBlackRender None.
    default_black: Option<Box<[f32; Y_SAMPLES]>>,
    blacks_curve: Option<Box<[f32; Y_SAMPLES]>>,
    /// Default-black curves at a total Shadows of −1 to 1 in steps of 0.1
    /// ([`SHADOW_BLACK_ROWS`]), for masks, with the recipe's own Shadows.
    shadow_black: Option<(f32, Vec<f32>)>,
    /// An HDR render's ([`Self::hdr`]): its Whites as log2 gains over log2 scene value.
    hdr: Option<Box<[f32; super::hdr_whites::SAMPLES]>>,
    /// A print's curve ([`super::print`]), applied before everything else: the
    /// toe, upper lift and shoulder, rolling highlights above white towards neutral.
    print: Option<super::print::PrintCurve>,
}
/// Camera Raw's luminance weight for negative Whites and positive Blacks scalar gains.
fn luma_255(p: [f32; 3]) -> f32 {
    0.25 * p[0] + 0.50 * p[1] + 0.25 * p[2]
}
/// Apply an SDR monotone output curve sampled on the log2 `Y_SAMPLES` grid as a scalar
/// gain on [`luma_255`], preserving channel ratios and clamping to 1. Values at or above
/// white (`l >= 1.`) keep gain 1 so SDR positive-Whites overshoot does not darken
/// unclipped channels by `1 / l`.
fn apply_luma_curve(p: [f32; 3], curve: &[f32; Y_SAMPLES]) -> [f32; 3] {
    let l = luma_255(p);
    let gain = if l >= 1. {
        1.
    } else if l > 1e-12 {
        evaluate(&curve[..], Y_FIRST, Y_STEP, l) / l
    } else {
        curve[0] / Y_FIRST.exp2()
    };
    p.map(|v| (v * gain).min(1.))
}
/// Apply an SDR `[0, 1]` output curve sampled uniformly on `k / (Y_SAMPLES - 1)` as a
/// scalar gain on [`luma_255`], preserving channel ratios and clamping to 1.
/// Linear spacing resolves the steep highlight shoulder near `y = 1` (needed by negative
/// Whites at high white points) far more accurately than a log2 grid.
fn apply_luma_linear_curve(p: [f32; 3], curve: &[f32; Y_SAMPLES]) -> [f32; 3] {
    let l = luma_255(p);
    let max_idx = (Y_SAMPLES - 1) as f32;
    let gain = if l > 1e-12 {
        let f = l.clamp(0., 1.) * max_idx;
        let i = (f as usize).min(Y_SAMPLES - 2);
        let t = f - i as f32;
        let y = curve[i] * (1. - t) + curve[i + 1] * t;
        y / l
    } else {
        curve[1] * max_idx
    };
    p.map(|v| (v * gain).min(1.))
}
impl GlobalTone {
    /// Inert placeholder used while `CurveSet` defers building the real scene-tone
    /// tables until final post-shift measures are ready.
    pub(crate) fn placeholder() -> Self {
        Self {
            top: 0.,
            black_key: 0.,
            black_point: false,
            rendered: false,
            whites: 0.,
            blacks: 0.,
            rows: Box::new([[0.; U_SAMPLES]; SLIDERS]),
            white: [0.; U_SAMPLES],
            tail: Box::new([0.; T_SAMPLES]),
            toe: None,
            linear_below: 0.,
            neg_whites: None,
            default_black: None,
            blacks_curve: None,
            shadow_black: None,
            hdr: None,
            print: None,
        }
    }
    /// For the sensor's white, the photo's maximum, the level positive Whites stretches
    /// toward (`PhotoMeasures::whites_top`) and the white point (log2, at the render's
    /// Exposure), Whites and Blacks (−1 to 1), the photo's black key (log2 of its darkest
    /// level, for Blacks), the level the default black follows (`PhotoMeasures::dark_key`),
    /// whether the profile has Camera Raw's default black point (its DefaultBlackRender
    /// is Auto), and whether the source is a rendered file (JPEG/PNG/TIFF, which keeps
    /// its legacy Lightroom-calibrated Whites and Blacks rules).
    pub(crate) fn new(
        [sensor, top, stretch, white_point]: [f32; 4],
        whites: f32,
        blacks: f32,
        black_key: f32,
        dark_key: f32,
        black_point: bool,
        rendered: bool,
    ) -> Self {
        // Outside the measured sensor whites and maxima the nearest curves apply to the
        // scene values as they are: the curves are over x relative to the maximum, so it
        // is clamped with them, and Exposure keeps its effect.
        let last = SENSOR_FIRST + (SENSORS - 1) as f32 * SENSOR_STEP;
        let max_below = (BELOWS - 1) as f32 * BELOW_STEP;
        let raw_sensor = sensor;
        let sensor = sensor.clamp(SENSOR_FIRST, last);
        let within = |t: f32| sensor - (sensor - t).clamp(0., max_below);
        let top = within(top);
        let row_at = |w: usize, s: usize, k: usize| value(WHITE, (w * SLIDERS + s) * T_SAMPLES + k);
        let row = |w: usize, k: usize| row_at(w, SLIDERS / 2, k);
        // For negative white points (`W* ∈ [-1, 0)`), the curve expands steeply to 1 at
        // `x = 2^W*`. Interpolating two bracketing `white.bin` rows geometrically at fixed
        // `u = log2(x) - W*` keeps `y(2^W*) = 1` and exact identity in the linear region,
        // avoiding the ~0.23 EV white-ceiling dip of fixed-`log` blending.
        let neg_white_at = |wp: f32, s: usize| {
            let (w, tw) = bracket(wp, WHITE_FIRST, WHITE_STEP, WHITE_POINTS);
            let wp0 = WHITE_FIRST + w as f32 * WHITE_STEP;
            let wp1 = wp0 + WHITE_STEP;
            let r0: [f32; T_SAMPLES] = std::array::from_fn(|k| row_at(w, s, k));
            let r1: [f32; T_SAMPLES] = std::array::from_fn(|k| row_at(w + 1, s, k));
            move |log: f32| -> f32 {
                if tw == 0. {
                    return evaluate(&r0, T_FIRST, T_STEP, log.exp2());
                }
                let u = log - wp;
                let y0 = evaluate(&r0, T_FIRST, T_STEP, (wp0 + u).exp2());
                let y1 = evaluate(&r1, T_FIRST, T_STEP, (wp1 + u).exp2());
                if y0 > 0. && y1 > 0. {
                    y0.powf(1. - tw) * y1.powf(tw)
                } else {
                    y0 * (1. - tw) + y1 * tw
                }
            }
        };
        let white_row = |wp: f32| -> [f32; T_SAMPLES] {
            if wp < 0. {
                let eval = neg_white_at(wp, SLIDERS / 2);
                std::array::from_fn(|k| eval(T_FIRST + k as f32 * T_STEP))
            } else {
                let (w, tw) = bracket(wp, WHITE_FIRST, WHITE_STEP, WHITE_POINTS);
                std::array::from_fn(|k| row(w, k) * (1. - tw) + row(w + 1, k) * tw)
            }
        };
        let tail: Box<[f32; T_SAMPLES]> = Box::new(white_row(white_point));
        let tail_at = |log: f32| evaluate(&tail[..], T_FIRST, T_STEP, log.exp2());
        // The measured curves around a sensor white `s_val` and maximum `max` at Whites
        // row `s`, read at log2 scene value `log` each (relative to its own maximum) and
        // blended. Above a curve's maximum it rolls on to white with `tail_fn`, as
        // `sdr_white_at` does above the photo's.
        let curve_at = |s_val: f32, max: f32, s: usize, log: f32, tail_fn: &dyn Fn(f32) -> f32| {
            let (i, ti) = bracket(s_val, SENSOR_FIRST, SENSOR_STEP, SENSORS);
            let (j, tj) = bracket(s_val - max, 0., BELOW_STEP, BELOWS);
            let at = |i: usize, j: usize| {
                let corner = SENSOR_FIRST + i as f32 * SENSOR_STEP - j as f32 * BELOW_STEP;
                let base = ((i * BELOWS + j) * SLIDERS + s) * U_SAMPLES;
                let f = (log - corner - U_FIRST) / U_STEP;
                if f > (U_SAMPLES - 1) as f32 {
                    let at_top = value16(WHITE3, base + U_SAMPLES - 1);
                    let (r, rm) = (tail_fn(log), tail_fn(corner));
                    return if rm < 1. {
                        at_top + (1. - at_top) * ((r - rm) / (1. - rm)).clamp(0., 1.)
                    } else {
                        at_top
                    };
                }
                let f = f.max(0.);
                let n = (f as usize).min(U_SAMPLES - 2);
                let t = f - n as f32;
                value16(WHITE3, base + n) * (1. - t) + value16(WHITE3, base + n + 1) * t
            };
            (at(i, j) * (1. - tj) + at(i, j + 1) * tj) * (1. - ti)
                + (at(i + 1, j) * (1. - tj) + at(i + 1, j + 1) * tj) * ti
        };
        // Precompute the positive-Whites reference curve coordinates for RAW files:
        // Camera Raw keys positive Whites on `m_norm = (stretch - w_neg).min(sensor.max(1.))`
        // in `w_neg = sensor.clamp(-1., 0.)`-normalized coordinates, allowing `m_norm` up to
        // +1 even when `sensor < 1`, and continuing seamlessly below `below > 5` stops
        // (natively down to `m_norm = -5` via `s_ref >= 0`, then shifting by
        // `POS_WHITES_EXTRAP_ALPHA` beyond −5).
        let w_neg = raw_sensor.clamp(-1., 0.);
        let m_norm = (stretch - w_neg).min(sensor.max(1.));
        let s_ref = sensor.clamp(m_norm, m_norm + max_below).clamp(0., last);
        let m_clamped = m_norm.max(-max_below);
        let extra = (-max_below - m_norm).max(0.);
        let ref_tail = white_row(if w_neg < 0. {
            s_ref
        } else {
            white_point.max(s_ref)
        });
        let ref_tail_at = |log: f32| evaluate(&ref_tail[..], T_FIRST, T_STEP, log.exp2());
        let neg_white = (w_neg < 0.).then(|| white_row(w_neg));
        let rendered_stretch = within(stretch);
        // The default and negative Whites follow the photo's maximum; positive Whites
        // adds the stretch toward `stretch` (twice its non-flat 99th percentile on
        // photos, with the narrow-DR lift), so the rows meet at Whites 0.
        let one = ((0. - WHITE_FIRST) / WHITE_STEP) as usize;
        let toe = (!black_point).then(|| Box::new(std::array::from_fn(|k| row(one, k))));
        let linear_below = toe.as_ref().map_or(0., |toe| {
            let k = toe
                .iter()
                .position(|y| *y >= LINEAR_TOE)
                .unwrap_or(T_SAMPLES - 1);
            (T_FIRST + k as f32 * T_STEP).exp2()
        });
        let zero = SLIDERS / 2;
        let rows: Box<[[f32; U_SAMPLES]; SLIDERS]> = Box::new(std::array::from_fn(|s| {
            // For `sensor < 0` and `Whites <= 0`, Camera Raw's white curve depends only on
            // `W* = sensor.max(-1)` and `Whites` (independent of `below`), so reading the
            // quarter-stop `white.bin` rows aligned to `W*` avoids `white3.bin`'s half-stop
            // fixed-`log` blending artifact across the expansion knee.
            let neg_eval = (w_neg < 0.).then(|| neg_white_at(w_neg, s.min(zero)));
            let mut row: [f32; U_SAMPLES] = std::array::from_fn(|k| {
                let log = top + U_FIRST + k as f32 * U_STEP;
                let default = match &neg_eval {
                    Some(eval) => eval(log),
                    None => curve_at(sensor, top, s.min(zero), log, &tail_at),
                };
                if s <= zero {
                    default
                } else if rendered {
                    default + curve_at(sensor, rendered_stretch, s, log, &tail_at)
                        - curve_at(sensor, rendered_stretch, zero, log, &tail_at)
                } else {
                    let log_norm = log - w_neg;
                    let ref_s = curve_at(
                        s_ref,
                        m_clamped,
                        s,
                        log_norm + POS_WHITES_EXTRAP_ALPHA[s - zero] * extra,
                        &ref_tail_at,
                    );
                    let ref_0 = curve_at(s_ref, m_clamped, zero, log_norm, &ref_tail_at);
                    if let Some(neg_row) = &neg_white {
                        let scale = w_neg.exp2();
                        let y_s = evaluate(&neg_row[..], T_FIRST, T_STEP, scale * ref_s);
                        let y_0 = evaluate(&neg_row[..], T_FIRST, T_STEP, scale * ref_0);
                        (default + y_s - y_0).max(0.)
                    } else {
                        (default + ref_s - ref_0).max(0.)
                    }
                }
            });
            // Without a black point, Camera Raw's toe is divided out of the curve.
            if let Some(toe) = &toe {
                for (k, v) in row.iter_mut().enumerate() {
                    let x = (top + U_FIRST + k as f32 * U_STEP).exp2();
                    *v *= x.min(1.) / evaluate(&toe[..], T_FIRST, T_STEP, x).max(1e-9);
                }
            }
            // The stretch's difference, added to the default curve, can dip where the
            // stretch level is below the photo's maximum, and so can the toe's removal;
            // the curve never decreases.
            for k in 1..U_SAMPLES {
                row[k] = row[k].max(row[k - 1]);
            }
            row
        }));
        // The white probes' darkest patch is 14 stops below their maximum.
        // Their black response is already present; adding the photo's response
        // directly would apply black rendering twice.
        // With the default black (Auto):
        // - 0 < blacks <= +25 fades out the default black per channel (`positive_blacks`).
        // - blacks > +25 removes the calibration black per channel in `default_black` and
        //   applies `blacks_none.bin` in `blacks_curve` as an `L255` scalar gain.
        // Without a default black on a RAW profile (`DefaultBlackRender::None`, `!rendered`):
        // - blacks > 0 applies `blacks_none.bin` directly at `t = blacks` as an `L255`
        //   scalar gain (Camera Raw 18.7, measured on neutral and saturated patches).
        // Rendered files keep `blacks.bin` per channel as calibrated against Lightroom.
        let fade_black = black_point && blacks > 0. && blacks <= BLACK_REMOVED;
        let luma_auto_blacks = black_point && blacks > BLACK_REMOVED;
        let luma_none_blacks = !black_point && !rendered && blacks > 0.;
        let default_black = if luma_auto_blacks {
            Some(remove_calibration_black(top - 14.))
        } else if fade_black {
            Some(positive_blacks(blacks, dark_key, top - 14.))
        } else {
            black_point
                .then(|| black_correction(dark_key, top - 14.))
                .filter(|curve| {
                    // An output LUT interpolated on a log input grid does not render
                    // the identity exactly between knots. Bypass a true no-op.
                    curve
                        .iter()
                        .enumerate()
                        .any(|(k, value)| *value != (Y_FIRST + k as f32 * Y_STEP).exp2())
                })
        };
        let blacks_curve = if luma_auto_blacks {
            Some(blacks_none_row(
                (blacks - BLACK_REMOVED) / (1. - BLACK_REMOVED),
            ))
        } else if luma_none_blacks {
            Some(blacks_none_row(blacks))
        } else if blacks != 0. && !fade_black {
            let corners = blacks_corners(black_key, blacks);
            Some(Box::new(std::array::from_fn(|k| {
                blacks_sample(&corners, k)
            })))
        } else {
            None
        };
        let mut tone = Self {
            top,
            black_key,
            black_point,
            rendered,
            whites,
            blacks,
            rows,
            white: [0.; U_SAMPLES],
            tail,
            toe,
            linear_below,
            neg_whites: None,
            default_black,
            blacks_curve,
            shadow_black: None,
            hdr: None,
            print: None,
        };
        tone.white = tone.row_at(whites);
        if whites < 0. && (black_point || !rendered) {
            tone.neg_whites = Some(tone.build_neg_whites());
        }
        tone
    }
    /// The global curves of an HDR render, as Camera Raw 18.7 renders them in HDR:
    /// the default curve is the identity from [`super::hdr_whites::IDENTITY_FROM`] up,
    /// with the default black point's toe below it (the default curve at a white point
    /// of 1, which is that toe), whatever the photo's sensor white and maximum. Whites
    /// is a measured gain over scene value that follows neither of them nor the HDR
    /// limit; positive Whites follows the photo's level `whites_level` (log2, at the
    /// render's Exposure; [`super::PhotoMeasures::hdr_whites_level`]). Blacks and the
    /// default black follow the photo as in SDR: below 0.25 Camera Raw's HDR and SDR
    /// renders of Blacks ±100 agree to 0.001 stop.
    pub(crate) fn hdr(
        whites: f32,
        whites_level: f32,
        blacks: f32,
        black_key: f32,
        dark_key: f32,
        black_point: bool,
    ) -> Self {
        let gains = super::hdr_whites::gains(whites, whites_level);
        // Camera Raw applies the default black toe after positive Whites, against the
        // stretched dark key.
        let effective_dark = if whites > 0. {
            dark_key + super::hdr_whites::gain(&gains, dark_key.exp2())
        } else {
            dark_key
        };
        let mut tone = Self::new(
            [0.; 4],
            0.,
            blacks,
            black_key,
            effective_dark,
            black_point,
            true,
        );
        // Keep HDR positive Blacks per-channel (matching `main`): the L255 gain split is
        // SDR-only.
        if black_point && blacks > BLACK_REMOVED {
            tone.default_black = Some(positive_blacks(blacks, effective_dark, tone.top - 14.));
            tone.blacks_curve = None;
        }
        tone.whites = whites;
        tone.hdr = Some(Box::new(gains));
        tone
    }
    /// These curves after a print's curve ([`super::print`]).
    pub(crate) fn with_print(self, print: Option<super::print::PrintCurve>) -> Self {
        Self { print, ..self }
    }
    /// The white curve at Whites `whites`, between the two rows around it.
    fn row_at(&self, whites: f32) -> [f32; U_SAMPLES] {
        let (s, t) = bracket(whites, -1., SLIDER_STEP, SLIDERS);
        std::array::from_fn(|k| self.rows[s][k] * (1. - t) + self.rows[s + 1][k] * t)
    }
    /// The white curve at the recipe's Whites on one value, as [`Self::apply`] reads
    /// it for each channel it curves.
    pub(crate) fn white_curve(&self, x: f32) -> f32 {
        self.white_at(&self.white, self.print.map_or(x, |s| s.apply(x)))
    }
    /// The white curve `curve` at scene value `x`.
    fn white_at(&self, curve: &[f32; U_SAMPLES], x: f32) -> f32 {
        if let Some(gains) = &self.hdr {
            let g = super::hdr_whites::gain(gains, x).exp2();
            return if self.whites > 0. {
                self.hdr_toe(curve, x * g)
            } else {
                self.hdr_toe(curve, x) * g
            };
        }
        self.sdr_white_at(curve, x)
    }
    /// An HDR render's default curve at scene value `x`: the identity from
    /// [`super::hdr_whites::IDENTITY_FROM`] up, the default black point's toe below it.
    fn hdr_toe(&self, curve: &[f32; U_SAMPLES], x: f32) -> f32 {
        if x >= super::hdr_whites::IDENTITY_FROM {
            x
        } else {
            self.sdr_white_at(curve, x)
        }
    }
    fn sdr_white_at(&self, curve: &[f32; U_SAMPLES], x: f32) -> f32 {
        let top = self.top.exp2();
        let y = if x <= top {
            evaluate(curve, self.top + U_FIRST, U_STEP, x)
        } else {
            // Specks brighter than the maximum roll on to white with the default curve;
            // a curve Whites has already stretched past white stays there.
            let at_top = curve[U_SAMPLES - 1];
            let r = evaluate(&self.tail[..], T_FIRST, T_STEP, x);
            let rm = evaluate(&self.tail[..], T_FIRST, T_STEP, top);
            if rm < 1. && at_top < 1. {
                at_top + (1. - at_top) * ((r - rm) / (1. - rm)).clamp(0., 1.)
            } else {
                at_top
            }
        };
        // The rows carry the toe's removal (`new`); below `linear_below` the curve
        // without a black point is linear.
        match &self.toe {
            Some(_) if x > 0. && x < self.linear_below => {
                self.sdr_white_at(curve, self.linear_below) * x / self.linear_below
            }
            _ => y,
        }
    }
    /// Build the SDR negative Whites transfer `default_white_output -> neg_whites_output`
    /// on the uniform linear `[0, 1]` grid of `Y_SAMPLES` points by inverting the monotone
    /// default white curve.
    fn build_neg_whites(&self) -> Box<[f32; Y_SAMPLES]> {
        let def = &self.rows[SLIDERS / 2];
        // Binary search on log2(x) in [top + U_FIRST - 6, max(top, 6) + 2] for the
        // smallest x with `sdr_white_at(def, x) >= y`, handling both `rows` and `tail`.
        let lo_log = self.top + U_FIRST - 6.;
        let hi_log = self.top.max(6.) + 2.;
        let max_idx = (Y_SAMPLES - 1) as f32;
        Box::new(std::array::from_fn(|k| {
            if k == 0 {
                return 0.;
            }
            let y = k as f32 / max_idx;
            if y <= self.sdr_white_at(def, lo_log.exp2()) {
                let x = lo_log.exp2() * y / self.sdr_white_at(def, lo_log.exp2()).max(1e-12);
                return self.sdr_white_at(&self.white, x);
            }
            let (mut a, mut b) = (lo_log, hi_log);
            for _ in 0..32 {
                let m = 0.5 * (a + b);
                if self.sdr_white_at(def, m.exp2()) < y {
                    a = m;
                } else {
                    b = m;
                }
            }
            self.sdr_white_at(&self.white, (0.5 * (a + b)).exp2())
        }))
    }
    /// Whether `blacks_curve` applies as a scalar gain on [`luma_255`] (Camera Raw's SDR
    /// positive Blacks above `BLACK_REMOVED` with Auto default black, or above 0 on a
    /// non-rendered `DefaultBlackRender::None` RAW profile) rather than per channel.
    fn blacks_is_luma(&self) -> bool {
        self.hdr.is_none()
            && ((self.black_point && self.blacks > BLACK_REMOVED)
                || (!self.black_point && !self.rendered && self.blacks > 0.))
    }
    /// Black responses for a mask's total Shadows: one dark key for each tenth from
    /// −1 to 1, with the recipe's own `shadows`.
    pub(crate) fn set_shadow_black(&mut self, shadows: f32, dark_keys: &[f32; SHADOW_BLACK_ROWS]) {
        if self.black_point {
            self.shadow_black = Some((
                shadows,
                dark_keys
                    .iter()
                    .flat_map(|key| {
                        let key = match &self.hdr {
                            Some(gains) if self.whites > 0. => {
                                *key + super::hdr_whites::gain(gains, key.exp2())
                            }
                            _ => *key,
                        };
                        if self.hdr.is_none() && self.blacks > BLACK_REMOVED {
                            remove_calibration_black(self.top - 14.).to_vec()
                        } else if self.blacks > 0. {
                            positive_blacks(self.blacks, key, self.top - 14.).to_vec()
                        } else {
                            black_correction(key, self.top - 14.).to_vec()
                        }
                    })
                    .collect(),
            ));
        }
    }
    pub(crate) fn shadow_black_samples(&self) -> Option<(f32, &[f32])> {
        self.shadow_black
            .as_ref()
            .map(|(s, rows)| (*s, rows.as_slice()))
    }
    pub(crate) fn apply(&self, p: [f32; 3]) -> [f32; 3] {
        self.apply_with_shadow(p, 0.)
    }
    fn apply_with_shadow(&self, p: [f32; 3], shadow_delta: f32) -> [f32; 3] {
        let p = match &self.print {
            Some(s) => s.render(p),
            None => p,
        };
        let p = match (&self.hdr, &self.neg_whites) {
            // Positive Whites in HDR is a scalar gain keyed on L255 (`0.25 R + 0.50 G +
            // 0.25 B`), applied before the default black toe (`hdr_toe` + `default_black`),
            // matching Camera Raw 19.0.1.
            (Some(gains), _) if self.whites > 0. => {
                // Clamp negative channels before L255 to match `rgb_tone` and `develop.wgsl`.
                let p = p.map(|v| v.max(0.));
                let gain = super::hdr_whites::gain(gains, luma_255(p)).exp2();
                rgb_tone(p.map(|v| v * gain), |x| self.hdr_toe(&self.white, x))
            }
            (None, Some(neg)) => {
                // Camera Raw applies global negative Whites as a scalar gain on L255
                // after the default white curve (RGBTone).
                let def = &self.rows[SLIDERS / 2];
                let base = rgb_tone(p, |x| self.sdr_white_at(def, x));
                apply_luma_linear_curve(base, neg)
            }
            _ => rgb_tone(p, |x| self.white_at(&self.white, x)),
        };
        let p = if let Some((shadows, rows)) = &self.shadow_black
            && shadow_delta != 0.
        {
            let f = ((shadows + shadow_delta).clamp(-1., 1.) + 1.) * 10.;
            let i = (f as usize).min(SHADOW_BLACK_ROWS - 2);
            let t = f - i as f32;
            p.map(|v| {
                if v < 1. {
                    let a = evaluate(
                        &rows[i * Y_SAMPLES..(i + 1) * Y_SAMPLES],
                        Y_FIRST,
                        Y_STEP,
                        v,
                    );
                    let b = evaluate(
                        &rows[(i + 1) * Y_SAMPLES..(i + 2) * Y_SAMPLES],
                        Y_FIRST,
                        Y_STEP,
                        v,
                    );
                    a + (b - a) * t
                } else {
                    v
                }
            })
        } else {
            match &self.default_black {
                // Above white (positive Whites' overshoot) it leaves the output alone.
                Some(curve) => p.map(|v| {
                    if v < 1. {
                        evaluate(&curve[..], Y_FIRST, Y_STEP, v)
                    } else {
                        v
                    }
                }),
                None => p,
            }
        };
        match &self.blacks_curve {
            // SDR positive Blacks scalar gain on L255 (see `Self::blacks_is_luma`:
            // Auto above +25, or non-rendered DefaultBlackRender::None RAW above 0).
            // At or above white (`l >= 1`), `apply_luma_curve` keeps gain 1.
            Some(blacks) if self.blacks_is_luma() => apply_luma_curve(p, blacks),
            // In HDR, Blacks leaves values above white alone, as Camera Raw's HDR
            // renders of Blacks −100 keep the default's peak.
            Some(blacks) if self.hdr.is_some() => p.map(|v| {
                if v < 1. {
                    evaluate(&blacks[..], Y_FIRST, Y_STEP, v)
                } else {
                    v
                }
            }),
            Some(blacks) => p.map(|v| evaluate(&blacks[..], Y_FIRST, Y_STEP, v)),
            None => p,
        }
    }
    /// As [`Self::apply`], then a mask's Whites (−1 to 1) on the result, as its own
    /// curve. A mask's Blacks runs later, in the color stage (`masks::local::blacks_sdr` /
    /// `blacks_hdr`), after the profile tone curve and global curves.
    pub(crate) fn apply_at(&self, p: [f32; 3], whites: f32, shadows: f32) -> [f32; 3] {
        let p = self.apply_with_shadow(p, shadows);
        match (whites != 0., self.hdr.is_some()) {
            (false, _) => p,
            (true, false) => rgb_tone(p, |y| mask_curve(0, whites, y)),
            (true, true) => {
                let gain = hdr_mask_whites(whites, super::luminance(p)).exp2();
                p.map(|v| v * gain)
            }
        }
    }
    /// What the GPU reads with the curves: the photo's maximum, the black key, whether
    /// there is a black point, the recipe's Whites, whether `blacks_curve` runs as an
    /// `L255` scalar gain ([`Self::blacks_is_luma`]), and where the curve continues
    /// linearly without a black point.
    pub(crate) fn gpu_keys(&self) -> [f32; 6] {
        [
            self.top,
            self.black_key,
            self.black_point as u8 as f32,
            self.whites,
            self.blacks_is_luma() as u8 as f32,
            self.linear_below,
        ]
    }
    /// The print curve for the GPU port ([`super::print::PrintCurve::gpu`]), or zeros.
    pub(crate) fn gpu_print(&self) -> [f32; 6] {
        self.print.map_or([0.; 6], |s| s.gpu())
    }
    /// The curves for the GPU port: the white rows (which carry the toe's removal
    /// without a black point), then the tail.
    pub(crate) fn gpu_curves(&self) -> Vec<f32> {
        let mut out: Vec<f32> = self.rows.iter().flatten().copied().collect();
        out.extend(self.tail.iter());
        out
    }
    /// The default black's samples, for the GPU port.
    pub(crate) fn default_black_samples(&self) -> Option<&[f32]> {
        self.default_black.as_deref().map(|b| &b[..])
    }
    /// The SDR negative Whites L255 transfer curve's samples, for the GPU port.
    pub(crate) fn neg_whites_samples(&self) -> Option<&[f32]> {
        self.neg_whites.as_deref().map(|n| &n[..])
    }
    /// An HDR render's Whites gains ([`Self::hdr`]) over log2 scene value, for the GPU
    /// port; `None` renders SDR.
    pub(crate) fn hdr_gains(&self) -> Option<&[f32]> {
        self.hdr.as_deref().map(|g| &g[..])
    }
    /// The blacks curve's samples, for the GPU port.
    pub(crate) fn blacks_samples(&self) -> Option<&[f32]> {
        self.blacks_curve.as_deref().map(|b| &b[..])
    }
}
/// A mask's Whites (`kind` 0; `masks.bin` still carries the legacy `kind` 1 rows) at
/// slider `s` applied to output `y`: between the measured positions, with the identity at 0.
fn mask_curve(kind: usize, s: f32, y: f32) -> f32 {
    if s == 0. {
        return y;
    }
    let s = s.clamp(-1., 1.);
    // Slots: the measured positions with the identity at 0 between them.
    const IDENTITY: usize = 4;
    let position = |slot: usize| match slot {
        IDENTITY => 0.,
        _ => MASK_VALUES[if slot < IDENTITY { slot } else { slot - 1 }],
    };
    let output = |slot: usize| match slot {
        IDENTITY => y,
        _ => {
            let row = if slot < IDENTITY { slot } else { slot - 1 };
            evaluate_with(Y_FIRST, Y_STEP, Y_SAMPLES, y, |k| {
                value(MASKS, (kind * MASK_VALUES.len() + row) * Y_SAMPLES + k)
            })
        }
    };
    let j = (0..MASK_VALUES.len())
        .position(|k| s <= position(k + 1))
        .unwrap_or(MASK_VALUES.len() - 1);
    let t = (s - position(j)) / (position(j + 1) - position(j));
    output(j) * (1. - t) + output(j + 1) * t
}
/// A mask's Whites (−1 to 1) in an HDR master, as a log2 gain at a pixel of luminance
/// `y` (linear, 1 = graphics white). Camera Raw 18.7's HDR mask Whites is one shape over
/// brightness ([`HDR_MASK_WHITES_SHAPE`]) times 0.874 of the largest change its SDR mask
/// curve makes (SDR's peak, near three quarters of white), at every setting measured
/// (−100, −50, +20, +40, +100): unlike SDR's, it keeps going above white
/// (docs/records/hdr-stage1-results.md#masks).
fn hdr_mask_whites(s: f32, y: f32) -> f32 {
    let x = y.max(1e-9).log2();
    let f = (x - HDR_MASK_WHITES_FIRST).clamp(0., (HDR_MASK_WHITES_SHAPE.len() - 1) as f32);
    let i = (f as usize).min(HDR_MASK_WHITES_SHAPE.len() - 2);
    let t = f - i as f32;
    let shape = HDR_MASK_WHITES_SHAPE[i] * (1. - t) + HDR_MASK_WHITES_SHAPE[i + 1] * t;
    HDR_MASK_WHITES_SCALE * sdr_mask_whites_peak(s) * shape
}
/// How much of SDR's largest change Camera Raw 18.7's HDR mask Whites makes at 16 times
/// white: 0.870–0.877 over the five settings measured.
const HDR_MASK_WHITES_SCALE: f32 = 0.874;
/// log2 of the luminance at [`HDR_MASK_WHITES_SHAPE`]'s first sample; one per stop after.
const HDR_MASK_WHITES_FIRST: f32 = -10.;
/// The HDR mask Whites' effect over brightness, relative to its effect at 16 times white,
/// from 2^-10 to 16 a stop apart: the mean of five settings', each within 0.015 of it.
const HDR_MASK_WHITES_SHAPE: [f32; 15] = [
    0.5356, 0.5601, 0.596, 0.6445, 0.7025, 0.7617, 0.8171, 0.8647, 0.9029, 0.9329, 0.9552, 0.9724,
    0.9844, 0.993, 1.,
];
/// The largest change, as a signed log2 gain, SDR's mask Whites curve makes at `s` on
/// outputs from 1/1024 to 1023/1024, interpolated from a table of it by slider value.
/// That range is the one [`HDR_MASK_WHITES_SCALE`] was calibrated on (SDR's peak, +0.83
/// stop at +100, Camera Raw's own 0.828); the curve's table reaches a slightly larger
/// change in the deepest blacks, outside it.
fn sdr_mask_whites_peak(s: f32) -> f32 {
    use std::sync::OnceLock;
    const STEPS: usize = 64;
    static PEAKS: OnceLock<Vec<f32>> = OnceLock::new();
    let peaks = PEAKS.get_or_init(|| {
        (0..=2 * STEPS)
            .map(|k| {
                let s = k as f32 / STEPS as f32 - 1.;
                (1..1024)
                    .map(|i| {
                        let y = i as f32 / 1024.;
                        (mask_curve(0, s, y).max(1e-9) / y).log2()
                    })
                    .fold(0f32, |a, b| if b.abs() > a.abs() { b } else { a })
            })
            .collect()
    });
    let f = ((s.clamp(-1., 1.) + 1.) * STEPS as f32).min((2 * STEPS) as f32);
    let i = (f as usize).min(2 * STEPS - 1);
    let t = f - i as f32;
    peaks[i] * (1. - t) + peaks[i + 1] * t
}
/// The masks' curves as values, for the GPU port.
pub(crate) fn gpu_mask_table() -> Vec<f32> {
    (0..MASKS.len() / 4).map(|i| value(MASKS, i)).collect()
}
/// The four measured blacks curves around a black key and Blacks, and their weights.
fn blacks_corners(black_key: f32, blacks: f32) -> [(usize, f32); 4] {
    let (b, tb) = bracket_in(&BLACK_KEYS, black_key);
    let (s, ts) = bracket(blacks, -1., SLIDER_STEP, SLIDERS);
    [
        (b * SLIDERS + s, (1. - tb) * (1. - ts)),
        (b * SLIDERS + s + 1, (1. - tb) * ts),
        ((b + 1) * SLIDERS + s, tb * (1. - ts)),
        ((b + 1) * SLIDERS + s + 1, tb * ts),
    ]
}
fn blacks_sample(corners: &[(usize, f32); 4], k: usize) -> f32 {
    corners
        .iter()
        .map(|(r, w)| value(BLACKS, r * Y_SAMPLES + k) * w)
        .sum()
}
/// Camera Raw's None → Auto transfer at an absolute scene dark key,
/// interpolated between measured keys and clamped outside their range.
fn default_black(key: f32, k: usize) -> f32 {
    let (b, t) = bracket_in(&DEFAULT_BLACK_KEYS, key);
    default_black_row(b, k) * (1. - t) + default_black_row(b + 1, k) * t
}
/// Measured DefaultBlackRender None → Auto transfer. The generator fills each
/// low tail from its first measured sample; zero is an output, not missing data.
fn default_black_row(b: usize, k: usize) -> f32 {
    value(DEFAULT_BLACK, b * Y_SAMPLES + k)
}

/// Compose the desired response with the inverse of the calibration's response.
/// Both run after the white curve. Subtracting the sampled calibration output
/// preserves the identity exactly when the two keys match.
fn black_correction(key: f32, calibration_key: f32) -> Box<[f32; Y_SAMPLES]> {
    let calibration: [f32; Y_SAMPLES] = std::array::from_fn(|k| default_black(calibration_key, k));
    let desired: [f32; Y_SAMPLES] = std::array::from_fn(|k| default_black(key, k));
    Box::new(std::array::from_fn(|k| {
        let y = (Y_FIRST + k as f32 * Y_STEP).exp2();
        let input = without_black(&calibration, y);
        let before = evaluate(&calibration, Y_FIRST, Y_STEP, input);
        let after = evaluate(&desired, Y_FIRST, Y_STEP, input);
        (y + (after - before)).max(0.)
    }))
}
/// The output without a default black that the None → Auto transfer `calibration`
/// maps to `y`.
fn without_black(calibration: &[f32; Y_SAMPLES], y: f32) -> f32 {
    if y < calibration[0] {
        return y / calibration[0].max(1e-12) * Y_FIRST.exp2();
    }
    let j = calibration
        .partition_point(|v| *v < y)
        .clamp(1, Y_SAMPLES - 1);
    let t =
        ((y - calibration[j - 1]) / (calibration[j] - calibration[j - 1]).max(1e-12)).clamp(0., 1.);
    (Y_FIRST + (j as f32 - 1. + t) * Y_STEP).exp2()
}
/// `blacks_none.bin` row at normalized positive Blacks `t` (0 to 1).
fn blacks_none_row(t: f32) -> Box<[f32; Y_SAMPLES]> {
    let (r, w) = bracket(t, 0., SLIDER_STEP, NONE_ROWS);
    Box::new(std::array::from_fn(|k| {
        value(BLACKS_NONE, r * Y_SAMPLES + k) * (1. - w)
            + value(BLACKS_NONE, (r + 1) * Y_SAMPLES + k) * w
    }))
}
/// Remove the white calibration's default black response (leaving the DefaultBlackRender
/// None output before `blacks_none.bin` runs as an `L255` gain above +25).
fn remove_calibration_black(calibration_key: f32) -> Box<[f32; Y_SAMPLES]> {
    let calibration: [f32; Y_SAMPLES] = std::array::from_fn(|k| default_black(calibration_key, k));
    Box::new(std::array::from_fn(|k| {
        let y = (Y_FIRST + k as f32 * Y_STEP).exp2();
        without_black(&calibration, y)
    }))
}
/// The default black and positive Blacks (0 to [`BLACK_REMOVED`]) as one per-channel curve
/// over white-curve outputs, which carry the black response of `calibration_key`.
///
/// Camera Raw 18.7's positive Blacks works on the scene value, not on the default
/// render: on ramps with dark keys from −14 to −8, Blacks +25 with the default black
/// equals the render without one to six digits, and +100 equals +100 without one. Above
/// [`BLACK_REMOVED`], [`remove_calibration_black`] removes the calibration black per
/// channel and `blacks_none.bin` runs as an `L255` scalar gain (`apply_luma_curve`).
///
/// Below [`BLACK_REMOVED`] the default black fades out per channel, faster near +25 and by
/// an amount that depends on the key (at +12.5, 0.90 of it is left at a key of −8 and 0.69
/// at −12). `blacks.bin`'s first row is that fade measured at a key of −8. The output
/// goes from the photo's default black alone to the value without it by the share of
/// the way that row has gone at the same scene value: exact at a key of −8, within 0.03
/// to 0.09 EV RMS at +6, +12.5 and +19 on a ramp with a key of −12, and never darker
/// for a higher Blacks.
fn positive_blacks(blacks: f32, key: f32, calibration_key: f32) -> Box<[f32; Y_SAMPLES]> {
    let calibration: [f32; Y_SAMPLES] = std::array::from_fn(|k| default_black(calibration_key, k));
    if blacks >= BLACK_REMOVED {
        let row = blacks_none_row((blacks - BLACK_REMOVED) / (1. - BLACK_REMOVED));
        return Box::new(std::array::from_fn(|k| {
            let y = (Y_FIRST + k as f32 * Y_STEP).exp2();
            evaluate(&row[..], Y_FIRST, Y_STEP, without_black(&calibration, y))
        }));
    }
    let row = |blacks: f32| -> [f32; Y_SAMPLES] {
        let corners = blacks_corners(BLACK_KEYS[0], blacks);
        std::array::from_fn(|k| blacks_sample(&corners, k))
    };
    // The row at 0 is measured too, and not exactly the identity: the share is counted
    // from it, so that the fade starts at nothing.
    let (measured_zero, measured, measured_removed) = (row(0.), row(blacks), row(BLACK_REMOVED));
    let photo: [f32; Y_SAMPLES] = std::array::from_fn(|k| default_black(key, k));
    let reference: [f32; Y_SAMPLES] = std::array::from_fn(|k| default_black(BLACK_KEYS[0], k));
    let removed = blacks_none_row(0.);
    Box::new(std::array::from_fn(|k| {
        let y = (Y_FIRST + k as f32 * Y_STEP).exp2();
        let input = without_black(&calibration, y);
        let before = evaluate(&calibration, Y_FIRST, Y_STEP, input);
        let after = |response: &[f32; Y_SAMPLES]| {
            (y + (evaluate(response, Y_FIRST, Y_STEP, input) - before)).max(0.)
        };
        // How far the measured fade has gone at this scene value.
        let reference = after(&reference);
        let at = |row: &[f32; Y_SAMPLES]| evaluate(row, Y_FIRST, Y_STEP, reference);
        let (start, now, end) = (at(&measured_zero), at(&measured), at(&measured_removed));
        let share = if end - start > 1e-9 {
            ((now - start) / (end - start)).clamp(0., 1.)
        } else {
            blacks / BLACK_REMOVED
        };
        let (low, high) = (
            after(&photo),
            evaluate(&removed[..], Y_FIRST, Y_STEP, input),
        );
        low + (high - low).max(0.) * share
    }))
}
/// DNG RGBTone: clamps negative inputs to 0 (as Camera Raw 18.7 does before its scene
/// tone curve, preventing a negative channel from lifting the middle channel when
/// `curve(0) == 0`), maps the brightest and darkest channel through `curve`, and keeps
/// the middle channel's relative place between them.
pub(crate) fn rgb_tone(p: [f32; 3], curve: impl Fn(f32) -> f32) -> [f32; 3] {
    let p = p.map(|v| v.max(0.));
    let lo = p.into_iter().fold(f32::INFINITY, f32::min);
    let hi = p.into_iter().fold(f32::NEG_INFINITY, f32::max);
    let (a, b) = (curve(lo), curve(hi));
    if hi - lo > 1e-12 {
        p.map(|v| a + (b - a) * (v - lo) / (hi - lo))
    } else {
        [a; 3]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A photo whose maximum is its sensor's white at 2^`sensor`.
    fn reaching(sensor: f32, whites: f32, blacks: f32, black_point: bool) -> GlobalTone {
        GlobalTone::new(
            [sensor, sensor, sensor, sensor],
            whites,
            blacks,
            -8.,
            -8.,
            black_point,
            false,
        )
    }

    /// Beyond the measured sensor whites and maxima the curves keep the scene's scale:
    /// Exposure keeps darkening a photo far below its white, and a maximum far below the
    /// sensor's white does not brighten the photo.
    #[test]
    fn exposure_keeps_working_outside_the_measured_range() {
        let gray = |sensor: f32| reaching(sensor, 0., 0., true).apply([0.18 * sensor.exp2(); 3])[1];
        for sensor in [-2., -3., -4., -5., -6.] {
            assert!(gray(sensor - 1.) < gray(sensor) * 0.75, "{sensor}");
        }
        let dim = |top: f32| {
            GlobalTone::new([0., top, top, 0.], 0., 0., -8., -8., true, false)
                .apply([2f32.powf(-7.); 3])[1]
        };
        assert!(
            (dim(-6.) / dim(-10.) - 1.).abs() < 0.1,
            "{} {}",
            dim(-6.),
            dim(-10.)
        );
    }

    /// Without a black point the darkest values stay linear, below the levels the 16-bit
    /// white curves resolve.
    #[test]
    fn without_a_black_point_the_darkest_values_stay_linear() {
        let tone = reaching(0., 0., 0., false);
        for x in [1e-4f32, 3e-5, 1e-5] {
            let (a, b) = (tone.apply([x; 3])[1], tone.apply([2. * x; 3])[1]);
            assert!(a > 0. && (b / a - 2.).abs() < 0.05, "{x}: {a} {b}");
        }
    }

    /// Between the measured sensor whites and maxima the curves blend at the same scene
    /// value: a mid gray renders as at every measured corner, whatever the photo's maximum.
    #[test]
    fn curves_between_measured_maxima_keep_mid_gray() {
        let gray = |sensor: f32, top: f32| {
            GlobalTone::new([sensor, top, top, sensor], 0., 0., -8., -8., true, false)
                .apply([0.18; 3])[1]
        };
        let corner = gray(0.5, 0.5);
        for (sensor, top) in [(0.862, 0.726), (0.25, -0.6), (1.7, 0.2)] {
            let g = gray(sensor, top);
            assert!(
                (g / corner - 1.).abs() < 0.005,
                "{sensor} {top}: {g} against {corner}"
            );
        }
    }

    /// Between measured maxima, a measured curve continues past its own maximum with the
    /// default shoulder rather than stopping: no shoulder appears below the photo's
    /// maximum (found in review: 0.774 where the curve at W* = 1 gives 0.842).
    #[test]
    fn no_shoulder_below_the_photos_maximum() {
        let x = 0.840896;
        let between =
            GlobalTone::new([0., -0.25, -0.25, 0.], 0., 0., -8., -8., true, false).apply([x; 3])[1];
        let measured = reaching(0., 0., 0., true).apply([x; 3])[1];
        assert!(
            (between - measured).abs() < 0.02,
            "{between} against {measured}"
        );
    }

    /// The level positive Whites stretches toward leaves the default and negative Whites
    /// as the photo's maximum makes them, and positive Whites meets them at 0.
    #[test]
    fn the_stretch_level_moves_only_positive_whites() {
        let at = |stretch: f32, whites: f32, x: f32| {
            GlobalTone::new([2., 2., stretch, 2.], whites, 0., -8., -8., true, false).apply([x; 3])
                [1]
        };
        for whites in [0., -0.5, -1.] {
            for x in [0.1, 1., 2.] {
                assert_eq!(at(2., whites, x), at(-1., whites, x), "{whites} {x}");
            }
        }
        for x in [0.1, 1., 2.] {
            assert!((at(-1., 0.001, x) - at(-1., 0., x)).abs() < 0.005, "{x}");
        }
        // Below white, a lower level stretches further.
        for x in [0.05, 0.1, 0.2] {
            assert!(at(-1., 1., x) > at(2., 1., x), "{x}");
        }
    }

    #[test]
    fn tables_have_their_documented_size() {
        assert_eq!(WHITE3.len(), 2 * SENSORS * BELOWS * SLIDERS * U_SAMPLES);
        assert_eq!(WHITE.len(), 4 * WHITE_POINTS * SLIDERS * T_SAMPLES);
        assert_eq!(BLACKS.len(), 4 * BLACK_KEYS.len() * SLIDERS * Y_SAMPLES);
        assert_eq!(
            DEFAULT_BLACK.len(),
            4 * DEFAULT_BLACK_KEYS.len() * Y_SAMPLES
        );
    }

    #[test]
    fn a_white_point_of_one_leaves_scene_values_alone_but_for_the_toe() {
        // Camera Raw's measured outputs, the toe of its black point included.
        let tone = reaching(0., 0., 0., true);
        for (x, want) in [
            (0.01f32, 0.009),
            (0.05, 0.048),
            (0.18, 0.177),
            (0.5, 0.499),
            (1., 1.),
        ] {
            let y = tone.apply([x; 3])[0];
            assert!((y - want).abs() < 0.003, "{x}: {y}, Camera Raw {want}");
        }
    }

    #[test]
    fn a_higher_white_point_rolls_highlights_off_to_it() {
        // Measured: W* = 4 renders scene 1 at 0.693 and 4 at 1.
        let tone = reaching(2., 0., 0., true);
        assert!((tone.apply([1.; 3])[0] - 0.693).abs() < 0.005);
        assert!((tone.apply([4.; 3])[0] - 1.).abs() < 2e-3);
        assert!((tone.apply([0.18; 3])[0] - 0.177).abs() < 0.003);
    }

    #[test]
    fn positive_whites_stretches_a_dim_photo_toward_white() {
        // A photo four stops below its sensor's white: Whites +100 brightens it far more
        // than a photo reaching its white point.
        let dim = GlobalTone::new([2., -2., -2., 0.], 1., 0., -8., -8., true, false);
        let bright = reaching(2., 1., 0., true);
        let x = 0.2;
        assert!(dim.apply([x; 3])[0] > bright.apply([x; 3])[0] + 0.2);
    }

    #[test]
    fn curves_are_monotone() {
        let monotone = |tone: &GlobalTone, case: &str| {
            let mut last = -1f32;
            for i in 0..400 {
                let x = 2f32.powf(-14. + i as f32 * 0.05);
                let y = tone.apply([x; 3])[0];
                assert!(y >= last - 2e-4, "{case}: {x} -> {y} < {last}");
                last = y;
            }
        };
        for (sensor, top) in [(-1., -1.), (0., -2.), (1.3, 1.3), (2., -1.), (3.7, 1.)] {
            // Whites stretches toward the photo's maximum or, on photos, a level below it
            // (a dark photo with a small bright highlight).
            for stretch in [top, top - 1., top - 3.] {
                for whites in [-1., -0.3, 0., 0.6, 1.] {
                    for blacks in [-1., 0., 0.5, 1.] {
                        // With Camera Raw's black point, and without (DefaultBlackRender
                        // None), where its toe is divided out.
                        for black_point in [true, false] {
                            let tone = GlobalTone::new(
                                [sensor, top, stretch, top + 1.],
                                whites,
                                blacks,
                                -5.,
                                -5.,
                                black_point,
                                false,
                            );
                            monotone(
                                &tone,
                                &format!(
                                    "{sensor} {top} {stretch} {whites} {blacks} {black_point}"
                                ),
                            );
                        }
                    }
                }
            }
        }
        // Found in review: a brighter input came out darker.
        let tone = GlobalTone::new([2., 2., -1., 2.], 1., 0., -14., -14., true, false);
        monotone(&tone, "review case");
        let tone = GlobalTone::new([-1., -2., -5., -1.], 0.75, 0., -14., -14., false, false);
        monotone(&tone, "review case without a black point");
    }

    #[test]
    fn without_the_black_point_deep_shadows_stay_linear() {
        let without = reaching(0., 0., 0., false);
        for x in [0.0005f32, 0.004, 0.02, 0.18] {
            let y = without.apply([x; 3])[0];
            assert!((y / x - 1.).abs() < 0.025, "{x}: {y}");
        }
        let with = reaching(2., 0., 0., true);
        let without = reaching(2., 0., 0., false);
        for x in [0.001f32, 0.004, 0.02] {
            let y = without.apply([x; 3])[0];
            assert!(y > with.apply([x; 3])[0] && y > 0.75 * x, "{x}: {y}");
        }
        assert!((with.apply([1.; 3])[0] - without.apply([1.; 3])[0]).abs() < 2e-3);
    }

    #[test]
    fn a_masks_whites_follows_the_global_curves() {
        let render = GlobalTone::new([1.3, 0.2, 0.2, 1.2], 0.2, -0.1, -5., -5., true, false);
        let p = [0.4f32, 0.3, 0.6];
        assert_eq!(render.apply_at(p, 0., 0.), render.apply(p));
        // Measured: a mask's Whites +50 takes 0.18 (default output 0.177) to 0.240.
        let plain = reaching(0., 0., 0., true);
        let lifted = plain.apply_at([0.18; 3], 0.5, 0.)[0];
        assert!((lifted - 0.240).abs() < 0.005, "{lifted}");
        // Continuous through 0.
        let small = plain.apply_at([0.18; 3], 0.01, 0.)[0];
        assert!((small - plain.apply([0.18; 3])[0]).abs() < 0.005);
    }

    /// Camera Raw's default black adapts to the photo's darkest level (its 0.1th
    /// percentile) relative to the sensor's white: a photo whose darkest level is high
    /// (8.5 stops below the sensor's white) renders its darkest values darker than one
    /// whose darkest level is low (14 stops below, as the white ramps the white curves
    /// come from: none), and mid gray the same. The synthetic chart, 11.6 stops below,
    /// has none either.
    #[test]
    fn the_default_black_follows_the_photos_darkest_level() {
        // The minimum (Blacks' key) at 2^-14 throughout: the default black reads the
        // percentile only.
        let keyed = |dark: f32, black_point: bool| {
            GlobalTone::new([0., 0., 0., 0.], 0., 0., -14., dark, black_point, false)
        };
        assert!(keyed(-14., false).default_black_samples().is_none());
        assert_eq!(
            GlobalTone::new([0.; 4], 0., 0., -8.5, -8.5, true, false).default_black_samples(),
            keyed(-8.5, true).default_black_samples()
        );
        // Camera baseline exposure is not subtracted from the scene key. The
        // Camera Raw ramp regression covers the pixel outputs across baselines
        // and the change in response when Exposure moves the scene values.
        let (high, low) = (keyed(-8.5, true), keyed(-14., true));
        for x in [2f32.powf(-8.), 2f32.powf(-7.5)] {
            let (h, l) = (high.apply([x; 3])[1], low.apply([x; 3])[1]);
            assert!(h < 0.95 * l, "{x}: {h} against {l}");
        }
        let (h, l) = (high.apply([0.18; 3])[1], low.apply([0.18; 3])[1]);
        assert!((h / l - 1.).abs() < 0.01, "{h} against {l}");
        // Without a default black the level changes nothing.
        for x in [2f32.powf(-10.), 2f32.powf(-6.), 0.18] {
            assert_eq!(
                keyed(-8.5, false).apply([x; 3]),
                keyed(-14., false).apply([x; 3])
            );
        }
    }

    /// Camera Raw 18.7 on a neutral ramp whose darkest level is 2^-10 (sensor white 4,
    /// DefaultBlackRender Auto): linear output at six scene values for Blacks +25, +62.5
    /// and +100. Blacks read after the photo's own default black rendered 2^-9 to 2^-7
    /// 0.3 to 0.8 EV too light here (#474).
    #[test]
    fn positive_blacks_follows_camera_raw_below_the_measured_key() {
        const SCENE: [f32; 6] = [
            0.001960226,
            0.003992238,
            0.007727906,
            0.01573882,
            0.06204801,
            0.2446153,
        ];
        const CAMERA_RAW: [(f32, [f32; 6]); 3] = [
            (
                0.25,
                [
                    0.00195318, 0.00397197, 0.00775794, 0.015767, 0.0621517, 0.244442,
                ],
            ),
            (
                0.625,
                [
                    0.00264288, 0.00533213, 0.010309, 0.0204643, 0.0738112, 0.257927,
                ],
            ),
            (
                1.,
                [
                    0.00363501, 0.0072665, 0.0138012, 0.0266115, 0.0865195, 0.269715,
                ],
            ),
        ];
        for (blacks, outputs) in CAMERA_RAW {
            let tone = GlobalTone::new([2.; 4], 0., blacks, -10., -10., true, false);
            for (x, y) in SCENE.into_iter().zip(outputs) {
                let ours = tone.apply([x; 3])[1];
                assert!(
                    (ours / y).log2().abs() < 0.03,
                    "{blacks} at {x}: {ours}, {y}"
                );
            }
        }
    }

    /// From +25 up the photo's dark key plays no part; below it the curve meets the
    /// default black at 0 and the key-free curve at +25 without a step.
    #[test]
    fn positive_blacks_leaves_the_default_black_continuously() {
        let tone =
            |blacks: f32, dark: f32| GlobalTone::new([2.; 4], 0., blacks, dark, dark, true, false);
        for x in [2f32.powf(-9.), 2f32.powf(-7.), 2f32.powf(-5.), 0.18] {
            let at = |blacks: f32, dark: f32| tone(blacks, dark).apply([x; 3])[1];
            assert_eq!(at(0.5, -12.), at(0.5, -8.5));
            assert!((at(0.001, -11.) / at(0., -11.) - 1.).abs() < 0.01);
            assert!((at(1e-6, -11.) / at(0., -11.) - 1.).abs() < 1e-4);
            assert!((at(0.249, -11.) / at(0.25, -11.) - 1.).abs() < 0.01);
            assert!((at(0.251, -11.) / at(0.25, -11.) - 1.).abs() < 0.01);
            assert!(at(0.1, -11.) > at(0., -11.) && at(0.25, -11.) > at(0.1, -11.));
        }
        // The smallest Blacks changes nothing, down to the darkest values and at a
        // calibration key between the measured ones (a photo whose top is 0.525).
        for dark in [-14., -12., -9.3] {
            let tone = |blacks: f32| {
                GlobalTone::new([1., 0.525, 0.525, 1.], 0., blacks, dark, dark, true, false)
            };
            for x in [
                2f32.powf(-18.),
                2f32.powf(-16.),
                2f32.powf(-13.),
                2f32.powf(-9.),
                0.1,
            ] {
                let (zero, tiny) = (tone(0.).apply([x; 3])[1], tone(1e-6).apply([x; 3])[1]);
                assert!(
                    (tiny - zero).abs() <= 1e-4 * zero,
                    "{dark} {x}: {tiny}, {zero}"
                );
            }
        }
        // Raising Blacks never darkens, at any dark key (`blacks.bin` read after a
        // darker default black than its own overshoots the value at +25).
        for dark in [-14., -11., -8.] {
            for x in [
                0.0015522925,
                2f32.powf(-11.),
                2f32.powf(-7.),
                2f32.powf(-4.),
                0.18,
            ] {
                let mut last = 0.;
                for step in 0..=100 {
                    let y = tone(step as f32 / 100., dark).apply([x; 3])[1];
                    assert!(y >= last * 0.9999, "{dark} {x} +{step}: {y} after {last}");
                    last = y;
                }
            }
        }
        // Its masks' Shadows rows carry the same curve.
        let mut masked = tone(0.5, -11.);
        masked.set_shadow_black(0.3, &[-11.; SHADOW_BLACK_ROWS]);
        let (_, rows) = masked.shadow_black_samples().unwrap();
        assert_eq!(&rows[..Y_SAMPLES], masked.default_black_samples().unwrap());
    }

    #[test]
    fn black_correction_preserves_order_and_the_calibration_identity() {
        for step in 0..=28 {
            let key = -14. + step as f32 * 0.25;
            let identity = black_correction(key, key);
            for (k, y) in identity.iter().enumerate() {
                assert_eq!(*y, (Y_FIRST + k as f32 * Y_STEP).exp2());
            }
            for calibration in [-16., -14., -12., -10., -8., -6.] {
                let curve = black_correction(key, calibration);
                assert!(curve.iter().all(|v| v.is_finite() && *v >= 0.));
                assert!(
                    curve.windows(2).all(|v| v[1] + 1e-7 >= v[0]),
                    "key {key}, calibration {calibration}"
                );
            }
        }
    }

    /// Through the white curve; the default black after it works on each channel, so
    /// matching the calibration's darkest level leaves that response unchanged.
    #[test]
    fn the_middle_channel_keeps_its_place() {
        let tone = GlobalTone::new([2.; 4], 0.5, 0., -12., -12., true, false);
        let [r, g, b] = tone.apply([1.2, 0.6, 0.3]);
        assert!(r > g && g > b);
        assert!(((g - b) / (r - b) - (0.6 - 0.3) / (1.2 - 0.3)).abs() < 1e-5);
    }

    /// Global positive Blacks above +25 and negative Whites preserve channel ratios on
    /// saturated colors via scalar gain on `L255 = 0.25 R + 0.50 G + 0.25 B`.
    #[test]
    fn positive_blacks_and_negative_whites_preserve_channel_ratios() {
        let p = [0.4f32, 0.15, 0.05];
        // Positive Blacks above +25 (default black removed): exact scalar gain.
        let b50 = GlobalTone::new([2.; 4], 0., 0.5, -12., -12., true, false).apply(p);
        let b100 = GlobalTone::new([2.; 4], 0., 1., -12., -12., true, false).apply(p);
        let ratios: [f32; 3] = std::array::from_fn(|c| b100[c] / b50[c]);
        assert!(ratios[0] > 1.05, "{ratios:?}");
        assert!((ratios[0] - ratios[1]).abs() < 1e-5 && (ratios[1] - ratios[2]).abs() < 1e-5);
        // Negative Whites -100 relative to default: exact scalar gain (dark_key = top - 14
        // so `default_black` is the identity and bypassed).
        let def = GlobalTone::new([2.; 4], 0., 0., -12., -12., true, false).apply(p);
        let wneg = GlobalTone::new([2.; 4], -1., 0., -12., -12., true, false).apply(p);
        let wratios: [f32; 3] = std::array::from_fn(|c| wneg[c] / def[c]);
        assert!(wratios[0] < 0.99, "{wratios:?}");
        assert!((wratios[0] - wratios[1]).abs() < 1e-5 && (wratios[1] - wratios[2]).abs() < 1e-5);
    }

    /// Negative Whites' uniform linear `[0, 1]` LUT resolves the steep highlight shoulder
    /// at high white points (`W* = 4`, `16`) to within `0.0005` of the direct white curve.
    #[test]
    fn negative_whites_linear_lut_tracks_highlight_shoulder() {
        for sw in [2.0f32, 4.0] {
            let tone = GlobalTone::new([sw; 4], -1., 0., sw - 14., sw - 14., true, false);
            for x in [0.25f32, 0.5, 1.0, 2.0, 3.0, 4.0, 8.0] {
                let want = tone.white_curve(x);
                let got = tone.apply([x; 3])[1];
                assert!(
                    (got - want).abs() < 0.0005,
                    "sw={sw} x={x}: got={got} want={want}"
                );
            }
        }
    }

    /// Camera Raw 18.7 clamps negative ProPhoto channels to 0 before RGBTone in the
    /// scene tone stage (measured on linear-profile DNGs and rendered JPEGs in the
    /// cool-magenta corner): a negative blue channel must not lift red on saturated
    /// cyan/green patches or greys.
    #[test]
    fn rgb_tone_clamps_negative_channels_without_lifting_midtones() {
        let tone = GlobalTone::new([0.; 4], 0., 0., -12., -12., false, false);
        // Saturated cyan/green where both red and blue are negative after WB: red must
        // stay 0 rather than being lifted by `-lo / (hi - lo)`.
        let [r, g, b] = tone.apply([-0.022, 0.523, -0.134]);
        assert_eq!(r, 0., "negative red must stay 0, got [{r}, {g}, {b}]");
        assert_eq!(b, 0., "negative blue must stay 0, got [{r}, {g}, {b}]");
        assert!(g > 0.4, "{g}");

        // Positive red with negative blue: `r / g` must match `0.10 / 0.65` exactly.
        let [r, g, b] = tone.apply([0.10, 0.65, -0.24]);
        assert_eq!(b, 0., "negative blue must stay 0, got [{r}, {g}, {b}]");
        assert!(
            (r / g - 0.10 / 0.65).abs() < 1e-5,
            "negative blue lifted red: r/g = {}, want {} (rgb = [{r}, {g}, {b}])",
            r / g,
            0.10 / 0.65
        );
    }

    /// Positive Whites on RAW files continues stretching past `below > 5.0` stops
    /// (scale-invariant in `log2(x) - stretch` at +100), stays continuous across
    /// `m_norm = -5.0`, and stays monotone.
    #[test]
    fn positive_whites_continues_beyond_five_stops_below_sensor() {
        let eval = |sensor: f32, stretch: f32, whites: f32, x: f32| {
            GlobalTone::new(
                [sensor, sensor, stretch, sensor],
                whites,
                0.,
                -14.,
                -14.,
                true,
                false,
            )
            .apply([x; 3])[1]
        };
        // At sensor = +1.75 (like a dark night scene), stretch = -4.5 (below = 6.25) and
        // -6.0 (below = 7.75) stretch strictly further than the old 5-stop clamp (-3.25).
        let x = (-7.0f32).exp2();
        let at_clamp = eval(1.75, -3.25, 1., x);
        let at_625 = eval(1.75, -4.5, 1., x);
        let at_775 = eval(1.75, -6.0, 1., x);
        assert!(
            at_625 > at_clamp + 0.15 && at_775 > at_625 + 0.25,
            "at_clamp={at_clamp} at_625={at_625} at_775={at_775}"
        );
        // Scale invariance at Whites +100 past m_norm = -5: shifting both stretch and log2(x)
        // by -1.5 stops gives the same output within interpolation tolerance.
        for u in [-4.0f32, -3.0, -2.5] {
            let a = eval(0., -5.0, 1., (-5.0 + u).exp2());
            let b = eval(0., -6.5, 1., (-6.5 + u).exp2());
            assert!(
                (a - b).abs() < 0.01,
                "u={u}: m=-5.0 gave {a}, m=-6.5 gave {b}"
            );
        }
        // Continuity across m_norm = -5.0 at intermediate positive Whites sliders.
        for whites in [0.25f32, 0.5, 0.75, 1.0] {
            let below = eval(0., -5.002, whites, (-7.0f32).exp2());
            let above = eval(0., -4.998, whites, (-7.0f32).exp2());
            assert!(
                (below - above).abs() < 0.005,
                "whites={whites}: below={below} above={above}"
            );
        }
        // Monotonicity deep into the extrapolated region.
        for (sensor, stretch) in [(1.75, -6.5), (0.0, -8.0), (-1.0, -7.0)] {
            let tone = GlobalTone::new(
                [sensor, sensor, stretch, sensor],
                1.,
                0.,
                -14.,
                -14.,
                true,
                false,
            );
            let mut prev = 0.0f32;
            for i in 0..320 {
                let x = 2f32.powf(-16. + i as f32 * 0.05);
                let y = tone.apply([x; 3])[1];
                assert!(
                    y >= prev - 2e-4,
                    "({sensor}, {stretch}) at {x}: {y} < {prev}"
                );
                prev = y;
            }
        }
    }

    /// Positive Whites with negative `sensor` (e.g. `Exposure -1`) allows `m_norm` up to
    /// +1.0 (preventing bright-bulk over-stretching) and is continuous across `sensor = 0`.
    #[test]
    fn positive_whites_negative_sensor_respects_cap_and_continuity() {
        let eval = |sensor: f32, stretch: f32, x: f32| {
            let wp = if sensor < 0. { sensor.max(-1.) } else { sensor };
            GlobalTone::new(
                [sensor, sensor, stretch, wp],
                1.,
                0.,
                -14.,
                -14.,
                true,
                false,
            )
            .apply([x; 3])[1]
        };
        // At sensor = -1.0, a bright bulk (stretch = 0.0 -> m_norm = +1.0) stretches far less
        // than a darker scene (stretch = -1.0 -> m_norm = 0.0).
        let x = 0.125;
        let bright_bulk = eval(-1.0, 0.0, x);
        let dark_bulk = eval(-1.0, -1.0, x);
        assert!(
            bright_bulk < dark_bulk - 0.10,
            "bright_bulk={bright_bulk} dark_bulk={dark_bulk}"
        );
        // Continuous across sensor = 0.0 (both dark and bright stretch levels).
        for stretch in [-2.0f32, 0.0, 0.8] {
            let neg = eval(-0.002, stretch, 0.18);
            let pos = eval(0.002, stretch, 0.18);
            assert!(
                (neg - pos).abs() < 0.015,
                "stretch={stretch}: neg={neg} pos={pos}"
            );
        }
    }

    /// Non-rendered `DefaultBlackRender::None` RAW profiles use `L255` scalar gains for
    /// positive Blacks (> 0, `blacks_none.bin` directly at `t = blacks`) and negative Whites,
    /// while rendered files (`rendered = true`) keep their legacy Lightroom-calibrated paths.
    #[test]
    fn default_black_none_raw_uses_l255_while_rendered_keeps_legacy_path() {
        let p = [0.4f32, 0.15, 0.05];
        // Positive Blacks > 0 on RAW None profile: L255 scalar gain + blacks_none_row(blacks).
        for blacks in [0.25f32, 0.5, 1.0] {
            let raw_zero = GlobalTone::new([0.; 4], 0., 0., -8., -8., false, false);
            let raw_pos = GlobalTone::new([0.; 4], 0., blacks, -8., -8., false, false);
            let ren_pos = GlobalTone::new([0.; 4], 0., blacks, -8., -8., false, true);
            assert_eq!(
                raw_pos.gpu_keys()[4],
                1.0,
                "RAW None blacks={blacks} must set luma flag"
            );
            assert_eq!(
                ren_pos.gpu_keys()[4],
                0.0,
                "Rendered blacks={blacks} must stay per-channel"
            );
            let base = raw_zero.apply(p);
            let lifted = raw_pos.apply(p);
            let ratios: [f32; 3] = std::array::from_fn(|c| lifted[c] / base[c]);
            assert!(ratios[0] > 1.02, "blacks={blacks}: {ratios:?}");
            assert!(
                (ratios[0] - ratios[1]).abs() < 1e-5 && (ratios[1] - ratios[2]).abs() < 1e-5,
                "blacks={blacks} ratios diverged: {ratios:?}"
            );
            // Neutral output matches `blacks_none_row(blacks)` evaluated on `raw_zero`.
            let neutral_base = raw_zero.apply([0.0625; 3])[1];
            let neutral_got = raw_pos.apply([0.0625; 3])[1];
            let want_row = blacks_none_row(blacks);
            let neutral_want = evaluate(&want_row[..], Y_FIRST, Y_STEP, neutral_base);
            assert!(
                (neutral_got - neutral_want).abs() < 1e-5,
                "blacks={blacks}: got={neutral_got} want={neutral_want}"
            );
            // Rendered file keeps `blacks.bin` per-channel (different channel ratios).
            let ren_base = GlobalTone::new([0.; 4], 0., 0., -8., -8., false, true).apply(p);
            let ren_lifted = ren_pos.apply(p);
            let ren_ratios: [f32; 3] = std::array::from_fn(|c| ren_lifted[c] / ren_base[c]);
            assert!(
                (ren_ratios[2] - ren_ratios[0]).abs() > 0.05,
                "rendered blacks={blacks} should stay per-channel: {ren_ratios:?}"
            );
        }
        // Negative Whites on RAW None profile: L255 scalar gain (`neg_whites_samples().is_some()`),
        // while rendered file keeps RGBTone (`neg_whites_samples().is_none()`).
        let raw_def = GlobalTone::new([2.; 4], 0., 0., -8., -8., false, false);
        let raw_wneg = GlobalTone::new([2.; 4], -1., 0., -8., -8., false, false);
        let ren_wneg = GlobalTone::new([2.; 4], -1., 0., -8., -8., false, true);
        assert!(raw_wneg.neg_whites_samples().is_some());
        assert!(ren_wneg.neg_whites_samples().is_none());
        let def_p = raw_def.apply(p);
        let wneg_p = raw_wneg.apply(p);
        let wratios: [f32; 3] = std::array::from_fn(|c| wneg_p[c] / def_p[c]);
        assert!(wratios[0] < 0.99, "{wratios:?}");
        assert!(
            (wratios[0] - wratios[1]).abs() < 1e-5 && (wratios[1] - wratios[2]).abs() < 1e-5,
            "RAW None neg whites ratios diverged: {wratios:?}"
        );
    }

    /// For negative sensor white (`sensor ∈ (-1, 0)`), Camera Raw expands `x = 2^sensor`
    /// to `1.0` smoothly without the fixed-`log` blending dip of half-stop `white3.bin`
    /// rows. Matches the measured Camera Raw 19.0 neutral ramp at `sensor = -0.62 EV`.
    #[test]
    fn negative_sensor_white_expands_cleanly_to_one_between_grid_points() {
        for s in [-0.25f32, -0.62, -0.75] {
            let tone = GlobalTone::new([s, s, s, s], 0., 0., -8., -8., true, false);
            let at_white = tone.white_curve(s.exp2());
            assert!(
                (at_white - 1.0).abs() < 1e-4,
                "sensor={s}: white_curve(2^s) = {at_white}, expected 1.0"
            );
        }
        // Measured CR 19.0 ramp_sw088 at Exposure -1.5 (sensor = -0.62 EV):
        // x = 0.402 -> 0.4382, x = 0.511 -> 0.6106, x = 0.651 -> 1.0000.
        let tone = GlobalTone::new([-0.62; 4], 0., 0., -8., -8., true, false);
        for (x, cr) in [(0.402f32, 0.4382f32), (0.511, 0.6106), (0.651, 1.0)] {
            let got = tone.white_curve(x);
            assert!((got - cr).abs() < 0.005, "x={x}: got={got}, CR19={cr}");
        }
        // Continuous across sensor = 0 and sensor = -1 for Whites -100, 0, +100.
        for whites in [-1.0f32, 0., 1.] {
            for boundary in [-1.0f32, 0.0] {
                let lo = boundary - 0.002;
                let hi = boundary + 0.002;
                let a =
                    GlobalTone::new([lo, lo, lo, lo.max(-1.)], whites, 0., -8., -8., true, false)
                        .apply([0.3; 3])[1];
                let b =
                    GlobalTone::new([hi, hi, hi, hi.max(-1.)], whites, 0., -8., -8., true, false)
                        .apply([0.3; 3])[1];
                assert!(
                    (a - b).abs() < 0.005,
                    "whites={whites} boundary={boundary}: lo={a} hi={b}"
                );
            }
        }
    }

    /// HDR positive Whites clamps negative channels before L255 (matching `develop.wgsl`),
    /// stretches `set_shadow_black` dark keys identically to `default_black` (no step at
    /// feathered mask edges), and keeps `white_curve` in sync with `apply` below 0.5.
    #[test]
    fn hdr_positive_whites_edge_cases_and_mask_continuity() {
        let mut tone = GlobalTone::hdr(0.5, -4., 0., -7.5, -7.5, true);
        // Finding 2: negative channel must be clamped to 0 before L255, matching GPU.
        assert_eq!(
            tone.apply([0.5, 0.1, -0.3]),
            tone.apply([0.5, 0.1, 0.0]),
            "negative channels should clamp before L255"
        );
        // Finding 4: white_curve(x) applies gain before hdr_toe, matching apply on grays
        // when black_point is disabled (no extra default_black pass).
        let no_bp = GlobalTone::hdr(0.5, -4., 0., -7.5, -7.5, false);
        for x in [0.002f32, 0.02, 0.1, 0.4, 2.0] {
            let got = no_bp.white_curve(x);
            let applied = no_bp.apply([x; 3])[0];
            assert!(
                (got - applied).abs() < 1e-6,
                "x={x}: white_curve={got} apply={applied}"
            );
        }
        // Finding 3: set_shadow_black with uniform dark_key=-7.5 must be continuous as
        // shadow_delta -> 0 (matching self.default_black's stretched effective_dark).
        let keys = [-7.5f32; SHADOW_BLACK_ROWS];
        tone.set_shadow_black(0., &keys);
        for x in [2f32.powi(-9), 2f32.powi(-8), 2f32.powi(-7), 0.1] {
            let uncovered = tone.apply_with_shadow([x; 3], 0.)[0];
            let tiny_mask = tone.apply_with_shadow([x; 3], 1e-4)[0];
            assert!(
                (uncovered - tiny_mask).abs() < 1e-5,
                "step at shadow_delta->0 for x={x}: {uncovered} vs {tiny_mask}"
            );
        }
    }
}
