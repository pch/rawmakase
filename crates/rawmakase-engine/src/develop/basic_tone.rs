//! The global Contrast slider, as Camera Raw's measured response on the synthetic
//! chart moved to each photo's pivot. Values between the measured slider positions are
//! interpolated linearly, with 0 as the identity.
use super::basic_tone_data::{CONTRAST_CHART, CONTRAST_PIVOT, SLIDER_VALUES};
use super::tone_lut::ToneLut;
use crate::color::{srgb_decode, srgb_encode};

/// What a render's Contrast follows of the photo.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PhotoTone {
    /// The encoded level Contrast pivots at.
    pub(crate) contrast_pivot: f32,
}
/// The pivot of a photo whose own isn't measured: about the middle of the photos'.
pub(crate) const TYPICAL_PIVOT: f32 = 0.5;

/// Camera Raw's Contrast pivot for a raw photo, from its default rendering (encoded
/// sRGB) reduced to blocks and `p999`, the 99.9th percentile of its scene luminance
/// (log2, [`crate::develop::scene_tone::PhotoMeasures::p999`]): it rises with the
/// median block luminance and falls as the brightest highlights reach further.
pub(crate) fn photo_pivot(blocks: &[[f32; 3]], p999: f32) -> f32 {
    let Some(levels) = Levels::of(blocks) else {
        return TYPICAL_PIVOT;
    };
    // Held to the range the fit saw: a frame far darker or brighter than any training
    // photo pivots as the nearest of them would.
    let p999 = if p999.is_finite() {
        p999.clamp(P999_RANGE[0], P999_RANGE[1])
    } else {
        0.
    };
    (PIVOT_FIT[0] + PIVOT_FIT[1] * levels.median + PIVOT_FIT[2] * p999).clamp(PIVOT_MIN, PIVOT_MAX)
}
/// The block luminances [`photo_pivot`] and [`rendered_pivot`] read.
struct Levels {
    mean: f32,
    median: f32,
    /// Halfway between the 1st and 99th percentiles.
    middle: f32,
}
impl Levels {
    fn of(blocks: &[[f32; 3]]) -> Option<Self> {
        let mut lum: Vec<f32> = blocks
            .iter()
            .map(|p| {
                let [r, g, b] = p.map(|v| srgb_decode(v.clamp(0., 1.)));
                srgb_encode((crate::color::luminance([r, g, b])).clamp(1e-5, 1.))
            })
            .collect();
        if lum.is_empty() {
            return None;
        }
        let mean = lum.iter().sum::<f32>() / lum.len() as f32;
        lum.sort_by(f32::total_cmp);
        let last = lum.len() - 1;
        let percentile = |q: f32| {
            let at = last as f32 * q;
            let i = at as usize;
            let j = (i + 1).min(last);
            lum[i] + (lum[j] - lum[i]) * (at - i as f32)
        };
        Some(Self {
            mean,
            median: percentile(0.5),
            middle: (percentile(0.01) + percentile(0.99)) / 2.,
        })
    }
}
/// How much higher Camera Raw's Contrast pivot sits on a rendered file than the
/// mean-and-range rule raw photos used before #1392 puts it: fitted on 32 photos
/// saved as JPEG and rendered by Lightroom Classic 15.6 (Camera Raw 18.7) at
/// Contrast +100 (rms 0.048 → 0.032; Contrast +100's mean error 4.4 → 3.0 levels).
/// Synthetic scenes disagree (their error grows 2.5 → 5.4); photos are what people
/// edit.
pub(crate) const RENDERED_PIVOT_OFFSET: f32 = 0.035;
/// A rendered file's pivot, from its default rendering reduced to blocks: it rises
/// with the mean luminance and falls with the middle of its range, as fitted on 33
/// raw photos and the chart, then [`RENDERED_PIVOT_OFFSET`] higher. The offset was
/// fitted on top of that rule, so rendered files keep it rather than [`photo_pivot`].
pub(crate) fn rendered_pivot(blocks: &[[f32; 3]]) -> f32 {
    let Some(levels) = Levels::of(blocks) else {
        return (TYPICAL_PIVOT + RENDERED_PIVOT_OFFSET).clamp(PIVOT_MIN, PIVOT_MAX);
    };
    let [c, mean, middle] = RENDERED_PIVOT_FIT;
    let pivot = (c + mean * levels.mean + middle * levels.middle).clamp(PIVOT_MIN, PIVOT_MAX);
    (pivot + RENDERED_PIVOT_OFFSET).clamp(PIVOT_MIN, PIVOT_MAX)
}
/// The lowest a photo's Contrast pivot goes.
const PIVOT_MIN: f32 = 0.3;
/// The highest a photo's Contrast pivot goes, a rendered file's too.
const PIVOT_MAX: f32 = 0.75;
/// `pixels` (`width` × `height`, encoded) averaged into blocks 48 across, as the
/// photos [`photo_pivot`] was fitted on were measured.
pub(crate) fn blocks(pixels: &[[f32; 3]], width: usize, height: usize) -> Vec<[f32; 3]> {
    const COLUMNS: usize = 48;
    let rows = ((COLUMNS * height) as f32 / width.max(1) as f32)
        .round()
        .max(1.) as usize;
    let edge = |i: usize, n: usize, size: usize| i * size / n;
    let mut out = Vec::with_capacity(rows * COLUMNS);
    for r in 0..rows {
        for c in 0..COLUMNS {
            let (x0, x1) = (edge(c, COLUMNS, width), edge(c + 1, COLUMNS, width));
            let (y0, y1) = (edge(r, rows, height), edge(r + 1, rows, height));
            let mut sum = [0f32; 3];
            let mut n = 0;
            for y in y0..y1.max(y0 + 1).min(height) {
                for x in x0..x1.max(x0 + 1).min(width) {
                    let p = pixels[y * width + x];
                    (0..3).for_each(|k| sum[k] += p[k]);
                    n += 1;
                }
            }
            if n > 0 {
                out.push(sum.map(|v| v / n as f32));
            }
        }
    }
    out
}
/// Constant, median and `p999` weights of [`photo_pivot`]. Fitted to the pivot that
/// best moves [`CONTRAST_CHART`] onto Camera Raw 18.7's Contrast at ±25, ±50 and ±100 on
/// 58 training photos (Adobe Standard) by `scripts/corpus/contrast-curve.py
/// pivot-dataset`: held out, it predicts their pivots to 0.041 (leave-one-out) and 56
/// validation photos' to 0.037 (with [`P999_RANGE`]), where the mean-and-range rule
/// ([`rendered_pivot`] without its offset) was off by 0.056 and 0.043. Both sets' pivots range
/// from 0.19 to 0.68; below [`PIVOT_MIN`] they are fitted as [`PIVOT_MIN`], where the
/// engine holds them.
const PIVOT_FIT: [f32; 3] = [0.3449, 0.3144, -0.0463];
/// The `p999` (log2) of the training photos [`PIVOT_FIT`] was fitted on, lowest and
/// highest, rounded outward. Held to it, the validation photos' pivots come out 0.0374
/// off, not 0.0378.
const P999_RANGE: [f32; 2] = [-3.9, 1.4];
/// Constant, mean and range-middle weights of [`rendered_pivot`].
const RENDERED_PIVOT_FIT: [f32; 3] = [0.577, 0.568, -0.689];

/// The Contrast curve for `contrast` at the photo's pivot; `None` at 0, the identity.
pub(crate) fn contrast_curve(contrast: f32, photo: &PhotoTone) -> Option<ToneLut> {
    if contrast == 0. {
        return None;
    }
    Some(ToneLut::rising(|x| {
        contrast_at(contrast, photo.contrast_pivot, x)
    }))
}

/// Contrast in an HDR render, as Camera Raw 18.7 renders it
/// (docs/records/hdr-stage1-results.md#contrast). It is built from the SDR Contrast
/// curve at the photo's pivot, and works in the encoding of a look's curve in HDR
/// ([`crate::camera_profiles::hdr_look::encode`]):
///
/// - Positive Contrast follows its SDR curve up to where the curve lifts its input
///   most, then runs parallel to the identity at that lift, as a look's curve does,
///   with no ceiling.
/// - Negative Contrast is its SDR curve stretched in stops: the curve's fixed point
///   moves up by [`HDR_FLAT_PIVOT`] and graphics white to [`HDR_TOP`], four stops
///   above it, so it flattens the HDR range as it flattens the SDR one.
///
/// Above [`HDR_TOP`] positive Contrast adds a constant and negative Contrast continues
/// along its slope there, as Camera Raw renders them. Measured on gray ramps
/// whose Contrast pivots differ, both profile curves and HDR limits 2, 4 and 8 (the
/// limit does not change it); colors take it RGBTone fashion.
pub(crate) struct HdrContrast {
    /// Encoded output at encoded inputs evenly spaced from 0 to `encode(HDR_TOP)`.
    table: Vec<f32>,
    /// The linear output at [`HDR_TOP`] and the slope there, for brighter inputs.
    top: f32,
    slope: f32,
}
/// How far up negative Contrast moves its fixed point in HDR, as a factor of linear
/// value (fitted on 11 ramp and slider cases; median error 0.019 stop).
const HDR_FLAT_PIVOT: f32 = 1.671;
/// Where Contrast in HDR takes graphics white: four stops above it.
const HDR_TOP: f32 = 16.;
const HDR_SAMPLES: usize = 2048;
/// [`HDR_SAMPLES`] and [`HDR_TOP`], for the GPU port's reading of the table.
pub(crate) const HDR_CONTRAST_SAMPLES: usize = HDR_SAMPLES;
pub(crate) const HDR_CONTRAST_TOP: f32 = HDR_TOP;
impl HdrContrast {
    /// Contrast `contrast` at the photo's pivot; `None` at 0.
    pub(crate) fn new(contrast: f32, photo: &PhotoTone) -> Option<Self> {
        (contrast != 0.).then(|| {
            Self::from_sdr(contrast > 0., |e| {
                contrast_at(contrast, photo.contrast_pivot, e)
            })
        })
    }
    /// From the SDR Contrast curve `sdr` (encoded, 0–1 in and out), positive or not.
    fn from_sdr(positive: bool, sdr: impl Fn(f32) -> f32) -> Self {
        use crate::camera_profiles::hdr_look::{decode, encode};
        let render: Box<dyn Fn(f32) -> f32> = if positive {
            // The first point of the largest lift.
            let (mut until, mut lift) = (0f32, 0f32);
            for i in 0..=4096 {
                let e = i as f32 / 4096.;
                if sdr(e) - e > lift + 1e-6 {
                    (until, lift) = (e, sdr(e) - e);
                }
            }
            let sdr = &sdr;
            Box::new(move |x: f32| {
                let e = encode(x);
                decode(if e <= until { sdr(e) } else { e + lift })
            })
        } else {
            let linear = |x: f32| srgb_decode(sdr(srgb_encode(x)));
            // The curve's fixed point: where it stops lifting the shadows.
            let mut fixed = 1f32;
            for i in 1..=2000 {
                let x = (i as f32 / 2000. * 12. - 12.).exp2();
                if linear(x) <= x {
                    fixed = x;
                    break;
                }
            }
            let pivot = HDR_FLAT_PIVOT * fixed;
            let stretch = (HDR_TOP / pivot).log2() / (1. / fixed).log2().max(1e-6);
            Box::new(move |x: f32| {
                let sdr_x = fixed * ((x.max(0.) / pivot).log2() / stretch).exp2();
                if sdr_x >= 1. {
                    x
                } else {
                    pivot * (stretch * (linear(sdr_x).max(1e-9) / fixed).log2()).exp2()
                }
            })
        };
        let end = encode(HDR_TOP);
        let table = (0..=HDR_SAMPLES)
            .map(|i| encode(render(decode(end * i as f32 / HDR_SAMPLES as f32))))
            .collect();
        let top = render(HDR_TOP);
        // Positive Contrast adds a constant above it (+6.1 at +100), negative goes on
        // along its slope.
        let slope = if positive {
            1.
        } else {
            ((top - render(HDR_TOP * 0.99)) / (HDR_TOP * 0.01)).max(0.)
        };
        Self { table, top, slope }
    }
    /// The table, the output at [`HDR_TOP`] and the slope beyond, for the GPU port.
    pub(crate) fn gpu(&self) -> (&[f32], f32, f32) {
        (&self.table, self.top, self.slope)
    }
    /// The encoded output for an encoded input.
    fn evaluate(&self, e: f32) -> f32 {
        use crate::camera_profiles::hdr_look::{decode, encode};
        let end = encode(HDR_TOP);
        if e > end {
            return encode(self.top + self.slope * (decode(e) - HDR_TOP));
        }
        let f = (e.max(0.) / end) * HDR_SAMPLES as f32;
        let i = (f as usize).min(HDR_SAMPLES - 1);
        self.table[i] + (self.table[i + 1] - self.table[i]) * (f - i as f32)
    }
    /// Linear ProPhoto RGB (1 = graphics white, unbounded) through Contrast: the
    /// brightest and darkest channels through the curve, the middle one keeping its
    /// encoded place between them (DNG RGBTone), as SDR Contrast applies.
    pub(crate) fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        use crate::camera_profiles::hdr_look::{decode, encode};
        let p = rgb.map(|v| encode(if v.is_nan() { 0. } else { v }));
        let lo = p.into_iter().fold(f32::INFINITY, f32::min);
        let hi = p.into_iter().fold(0., f32::max);
        let (a, b) = (self.evaluate(lo), self.evaluate(hi));
        if hi - lo > 1e-8 && hi.is_finite() {
            p.map(|v| decode(a + (b - a) * (v - lo) / (hi - lo)))
        } else {
            [decode(b); 3]
        }
    }
}

/// The measured tables in the order `develop.wgsl`'s local Contrast reads them: the
/// slider positions, the chart's Contrast (6 × 64) and its pivot.
pub(crate) fn gpu_tables() -> Vec<f32> {
    let mut out: Vec<f32> = SLIDER_VALUES.to_vec();
    out.extend(CONTRAST_CHART.iter().flatten());
    out.push(CONTRAST_PIVOT);
    out
}
/// One measured table: curve for slider `s` at input `x`.
fn slider(table: &[[f32; 64]; 6], s: f32, x: f32) -> f32 {
    if s == 0. {
        return x;
    }
    let s = s.clamp(-1., 1.);
    // Bracketing measured positions, with the identity at 0.
    let mut points: Vec<(f32, Option<&[f32; 64]>)> = SLIDER_VALUES
        .iter()
        .zip(table)
        .map(|(v, t)| (*v, Some(t)))
        .collect();
    points.insert(3, (0., None));
    let j = points
        .windows(2)
        .position(|w| s <= w[1].0)
        .unwrap_or(points.len() - 2);
    let (s0, t0) = points[j];
    let (s1, t1) = points[j + 1];
    let w = (s - s0) / (s1 - s0);
    let y0 = t0.map_or(x, |t| curve(t, x));
    let y1 = t1.map_or(x, |t| curve(t, x));
    y0 + (y1 - y0) * w
}

/// The chart's Contrast at slider `s`, moved so it pivots at `pivot` instead of
/// [`CONTRAST_PIVOT`]: a power warp of gamma-2.2 encoded values takes one pivot to the
/// other, which fits each photo's Camera Raw Contrast to 0.002–0.01 at every amount.
/// The local adjustments evaluate it per pixel, without [`contrast_curve`]'s table and
/// monotone clean-up.
pub(crate) fn contrast_at(s: f32, pivot: f32, x: f32) -> f32 {
    if s == 0. {
        return x;
    }
    let to = |v: f32| srgb_decode(v.clamp(0., 1.)).powf(1. / 2.2);
    let from = |w: f32| srgb_encode(w.clamp(0., 1.).powf(2.2));
    let k = to(CONTRAST_PIVOT).ln() / to(pivot).ln();
    let y = slider(&CONTRAST_CHART, s, from(to(x).powf(k)));
    from(to(y).powf(1. / k))
}

/// Linear interpolation between bin centres; linear extrapolation to 0 and 1.
fn curve(t: &[f32; 64], x: f32) -> f32 {
    let f = (x * 64. - 0.5).clamp(-0.5, 63.5);
    let i = (f.floor() as isize).clamp(0, 62) as usize;
    let y = t[i] + (t[i + 1] - t[i]) * (f - i as f32);
    y.clamp(0., 1.)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neutral_contrast_is_identity_and_curves_are_monotone() {
        let typical = PhotoTone {
            contrast_pivot: TYPICAL_PIVOT,
        };
        assert!(contrast_curve(0., &typical).is_none());
        for c in [-1., -0.6, -0.1, 0.1, 0.4, 1.] {
            let t = contrast_curve(c, &typical).unwrap();
            assert!(t.values().windows(2).all(|p| p[1] >= p[0] - 1e-4), "{c}");
            assert!(t.values().iter().all(|v| (0. ..=1.).contains(v)));
        }
        // A small slider value changes the curve only slightly.
        let t = contrast_curve(0.01, &typical).unwrap();
        assert!((0..=10).all(|i| (t.eval(i as f32 / 10.) - i as f32 / 10.).abs() < 0.01));
        // Positive contrast darkens shadows and brightens highlights.
        let t = contrast_curve(0.5, &typical).unwrap();
        assert!(t.eval(0.2) < 0.2 && t.eval(0.8) > 0.8);
        let gray = t.apply([0.3; 3]);
        assert!((gray[0] - gray[1]).abs() < 1e-6 && (gray[1] - gray[2]).abs() < 1e-6);
    }

    /// Camera Raw 18.7 on the synthetic chart's gray ramp, whose Contrast pivot is the
    /// chart's: the default level and the level with this Contrast (encoded, 0–1).
    #[test]
    fn contrast_matches_camera_raw_on_the_chart() {
        let cases: [(f32, [[f32; 2]; 3]); 2] = [
            (0.5, [[0.2372, 0.1823], [0.4798, 0.4527], [0.6915, 0.7256]]),
            (-1., [[0.1803, 0.2759], [0.4798, 0.5181], [0.7847, 0.7118]]),
        ];
        for (contrast, levels) in cases {
            let t = contrast_curve(
                contrast,
                &PhotoTone {
                    contrast_pivot: CONTRAST_PIVOT,
                },
            )
            .unwrap();
            for [x, expected] in levels {
                let y = t.eval(x);
                assert!(
                    (y - expected).abs() < 2. / 255.,
                    "Contrast {contrast}: {x} gives {y}, Camera Raw {expected}"
                );
            }
        }
    }

    #[test]
    fn contrast_pivots_where_the_photo_puts_it() {
        for pivot in [0.35, 0.45, 0.6] {
            let t = contrast_curve(
                0.8,
                &PhotoTone {
                    contrast_pivot: pivot,
                },
            )
            .unwrap();
            assert!((t.eval(pivot) - pivot).abs() < 0.01, "{pivot}");
            assert!(t.eval(pivot - 0.1) < pivot - 0.1 && t.eval(pivot + 0.1) > pivot + 0.1);
        }
        // A raw photo pivots higher the brighter its median block, and lower the further
        // its brightest highlights reach: a photo whose top 0.1% is two stops brighter
        // pivots about 0.09 lower (#1392).
        let flat = |level: f32| vec![[level; 3]; 100];
        let [c, median, top] = PIVOT_FIT;
        assert!((photo_pivot(&flat(0.5), -1.) - (c + median * 0.5 - top)).abs() < 1e-3);
        assert!(photo_pivot(&flat(0.6), 0.) > photo_pivot(&flat(0.4), 0.));
        let reach = photo_pivot(&flat(0.47), -1.) - photo_pivot(&flat(0.47), 1.);
        assert!((reach + 2. * top).abs() < 1e-3 && reach > 0.05, "{reach}");
        assert_eq!(photo_pivot(&[], 0.), TYPICAL_PIVOT);
        // Outside the fitted range of `p999`, the nearest end of it.
        assert_eq!(
            photo_pivot(&flat(0.2), -14.),
            photo_pivot(&flat(0.2), P999_RANGE[0])
        );
        assert_eq!(
            photo_pivot(&flat(0.5), 9.),
            photo_pivot(&flat(0.5), P999_RANGE[1])
        );
        assert_eq!(
            photo_pivot(&flat(0.5), f32::NAN),
            photo_pivot(&flat(0.5), 0.)
        );
        assert_eq!(blocks(&vec![[0.5; 3]; 960 * 640], 960, 640).len(), 48 * 32);
    }

    /// Camera Raw 18.7's gray ramp (sensor white +6 stops, a linear profile, HDR limit
    /// 8) at Contrast −100 and +100: its SDR Contrast curve (encoded, at i / 16), and
    /// the HDR render of inputs from the profile's curve.
    #[test]
    fn hdr_contrast_renders_as_camera_raw_renders_it() {
        /// Positive or not, the SDR curve, and measured (input, HDR render) pairs.
        type Case = (bool, [f32; 17], [(f32, f32); 9]);
        let cases: [Case; 2] = [
            (
                false,
                [
                    0.0554, 0.1379, 0.2065, 0.2623, 0.3091, 0.3490, 0.3837, 0.4159, 0.4514, 0.4912,
                    0.5360, 0.5869, 0.6453, 0.7131, 0.7924, 0.8866, 1.0000,
                ],
                [
                    (0.05, 0.0963),
                    (0.1, 0.1400),
                    (0.5, 0.3426),
                    (1., 0.5922),
                    (2., 1.0419),
                    (4., 1.9828),
                    (8., 4.8158),
                    (12., 9.3095),
                    (24., 31.8785),
                ],
            ),
            (
                true,
                [
                    0.0008, 0.0084, 0.0415, 0.1018, 0.1755, 0.2623, 0.3622, 0.4693, 0.5682, 0.6572,
                    0.7362, 0.8050, 0.8637, 0.9124, 0.9512, 0.9803, 1.0000,
                ],
                [
                    (0.05, 0.0252),
                    (0.1, 0.0832),
                    (0.5, 0.6975),
                    (1., 1.3256),
                    (2., 2.7882),
                    (4., 5.7132),
                    (8., 11.5636),
                    (12., 17.3772),
                    (24., 30.0821),
                ],
            ),
        ];
        for (positive, sdr, measured) in cases {
            let curve = |e: f32| {
                let f = e.clamp(0., 1.) * 16.;
                let i = (f as usize).min(15);
                sdr[i] + (sdr[i + 1] - sdr[i]) * (f - i as f32)
            };
            let hdr = HdrContrast::from_sdr(positive, curve);
            for (x, expected) in measured {
                let got = hdr.apply([x; 3])[1];
                // At −100 the stretch is 0.11 stop dark at scene 1–2, within 0.03
                // elsewhere; above four stops the extension is a straight line.
                let tolerance = if x > 16. { 0.2 } else { 0.12 };
                assert!(
                    (got / expected).log2().abs() < tolerance,
                    "{positive} {x}: {got} against {expected}"
                );
            }
        }
    }

    #[test]
    fn hdr_contrast_is_finite_and_rising_and_none_at_zero() {
        let photo = PhotoTone {
            contrast_pivot: TYPICAL_PIVOT,
        };
        assert!(HdrContrast::new(0., &photo).is_none());
        for c in [-1., -0.3, -0.01, 0.01, 0.4, 1.] {
            let hdr = HdrContrast::new(c, &photo).unwrap();
            let mut last = -1.;
            for i in 0..=400 {
                let x = (i as f32 / 400. * 16. - 10.).exp2();
                let y = hdr.apply([x; 3])[0];
                assert!(y.is_finite() && y >= last - 1e-4, "{c} {x} {y}");
                last = y;
            }
            assert!(
                hdr.apply([f32::INFINITY, 1., 0.])
                    .iter()
                    .all(|v| !v.is_nan())
            );
        }
        // Nearly no Contrast is nearly no change.
        let slight = HdrContrast::new(-0.01, &photo).unwrap();
        for x in [0.05, 0.5, 3., 12.] {
            assert!((slight.apply([x; 3])[0] / x).log2().abs() < 0.02, "{x}");
        }
    }

    /// On 32 photos saved as JPEG, Lightroom's Contrast pivot is the mean-and-range
    /// rule's plus 0.035 (rms 0.048 → 0.032), within the same limits: an even photo
    /// pivots a little below the middle, and one whose levels sit low in their range
    /// (dark, with a few bright highlights) lower still.
    #[test]
    fn a_rendered_photo_pivots_a_little_higher() {
        let flat = |level: f32| vec![[level; 3]; 100];
        let even = 0.577 + 0.568 * 0.5 - 0.689 * 0.5;
        assert!((rendered_pivot(&flat(0.5)) - (even + 0.035)).abs() < 1e-5);
        let mut dark = flat(0.3);
        dark.extend(flat(0.95).into_iter().take(5));
        assert!(rendered_pivot(&dark) < rendered_pivot(&flat(0.3)) - 0.15);
        // Clamped before the offset as well as after: black with a tenth white goes to
        // 0.335, not to the 0.324 its levels give, and white with a tenth black to 0.75.
        let split = |low: f32, high: f32| {
            let mut v = flat(low);
            v.truncate(90);
            v.extend(flat(high).into_iter().take(10));
            v
        };
        assert!((rendered_pivot(&split(0., 1.)) - 0.335).abs() < 1e-6);
        assert_eq!(rendered_pivot(&split(1., 0.)), 0.75);
        assert_eq!(rendered_pivot(&[]), TYPICAL_PIVOT + RENDERED_PIVOT_OFFSET);
    }
}
