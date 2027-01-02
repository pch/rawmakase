//! Color Range and Luminance Range components: weights from the developed color of
//! each pixel, before local adjustments, as Lightroom's range masks select.
use crate::color::srgb_decode;
use crate::model::masks::{ColorSample, MAX_AREA_COLORS};
use crate::rendered::Rendered;

/// Developed display pixels (sRGB-encoded, 0–1) aligned with the region the weights
/// are made for.
pub(crate) type RangeInput<'a> = &'a Rendered;

/// Oklab of a display pixel.
pub fn oklab(p: [f32; 3]) -> [f32; 3] {
    let l = p.map(|v| srgb_decode(v.clamp(0., 1.)));
    let m = |r: [f32; 3], v: [f32; 3]| r[0] * v[0] + r[1] * v[1] + r[2] * v[2];
    let lms = [
        m([0.41222146, 0.53633255, 0.051445995], l).cbrt(),
        m([0.2119035, 0.6806995, 0.10739696], l).cbrt(),
        m([0.08830246, 0.28171885, 0.6299787], l).cbrt(),
    ];
    [
        m([0.21045426, 0.7936178, -0.004072047], lms),
        m([1.9779985, -2.4285922, 0.4505937], lms),
        m([0.025904037, 0.78277177, -0.80867577], lms),
    ]
}
/// How close `lab` is to any sample's colors: 1 near one, fading to 0. An area
/// sample's colors each select as a click on them would. `amount` is
/// Lightroom's Refine (0–1): higher selects a wider range.
pub(crate) fn color_weight(samples: &[ColorSample], amount: f32, lab: [f32; 3]) -> f32 {
    let tolerance = 0.04 + amount * 0.3;
    samples
        .iter()
        .flat_map(ColorSample::colors)
        .map(|c| 1. - smoothstep(tolerance * 0.4, tolerance, color_distance(*c, lab)))
        .fold(0., f32::max)
}
/// How far apart two Oklab colors are for a Color Range: the Euclidean distance
/// between their [`range_features`].
fn color_distance(sample: [f32; 3], lab: [f32; 3]) -> f32 {
    let (a, b) = (range_features(sample), range_features(lab));
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}
/// A color as a Color Range compares it: chromaticity (Oklab a and b relative to
/// lightness, which stay put when a color is darker) counts most, and lightness
/// a little, so a color selects in shadow and light alike.
fn range_features(p: [f32; 3]) -> [f32; 3] {
    let l = p[0].max(LIGHTNESS_FLOOR);
    [p[1] / l, p[2] / l, LIGHTNESS_WEIGHT * p[0]]
}
/// The Oklab color with `f` as its [`range_features`].
fn from_range_features(f: [f32; 3]) -> [f32; 3] {
    let lightness = f[2] / LIGHTNESS_WEIGHT;
    let l = lightness.max(LIGHTNESS_FLOOR);
    [lightness, f[0] * l, f[1] * l]
}
/// Lightness below this divides chromaticity as this, so near-black noise
/// doesn't become strong color.
const LIGHTNESS_FLOOR: f32 = 0.05;
/// How much lightness counts against chromaticity: √0.2.
const LIGHTNESS_WEIGHT: f32 = 0.447_213_6;
/// The least share of an area a color needs to be kept, 3 in 20 (15%): less is
/// taken as background a box took in beside its object.
const AREA_COLOR_SHARE: (usize, usize) = (3, 20);
/// The most pixels of an area its colors are found from.
const AREA_PIXELS: usize = 4096;
/// The golden ratio's fractional part, which steps through an area's pixels
/// without falling in step with its rows or a pattern in them.
const GOLDEN: f64 = 0.618_033_988_749_894_9;
/// The sample for an area's Oklab colors, as Lightroom's dragged box makes one:
/// its main colors, up to [`MAX_AREA_COLORS`], found by k-means in the space
/// colors are compared in, the most common first. A color with less than
/// [`AREA_COLOR_SHARE`] of the pixels it is found from is left out as
/// background. Deterministic.
/// `None` without colors.
pub fn area_sample(labs: &[[f32; 3]]) -> Option<ColorSample> {
    if labs.is_empty() {
        return None;
    }
    let points: Vec<[f32; 3]> = if labs.len() <= AREA_PIXELS {
        labs.iter().map(|p| range_features(*p)).collect()
    } else {
        (0..AREA_PIXELS)
            .map(|i| {
                let at = ((i as f64 * GOLDEN).fract() * labs.len() as f64) as usize;
                range_features(labs[at.min(labs.len() - 1)])
            })
            .collect()
    };
    let distance = |a: &[f32; 3], b: &[f32; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>();
    let nearest = |centers: &[[f32; 3]], p: &[f32; 3]| {
        (0..centers.len())
            .min_by(|i, j| distance(&centers[*i], p).total_cmp(&distance(&centers[*j], p)))
            .expect("one center at least")
    };
    // The first center is the per-axis median; each next is the point farthest
    // from those before.
    let median = |i: usize| {
        let mut v: Vec<f32> = points.iter().map(|p| p[i]).collect();
        v.sort_by(f32::total_cmp);
        v[v.len() / 2]
    };
    let mut centers = vec![[median(0), median(1), median(2)]];
    while centers.len() < MAX_AREA_COLORS {
        let far = points
            .iter()
            .max_by(|a, b| {
                let d = |p| {
                    centers
                        .iter()
                        .map(|c| distance(c, p))
                        .fold(f32::MAX, f32::min)
                };
                d(*a).total_cmp(&d(*b))
            })
            .expect("points");
        if centers.iter().any(|c| distance(c, far) < 1e-8) {
            break;
        }
        centers.push(*far);
    }
    let mut counts = vec![0usize; centers.len()];
    for _ in 0..12 {
        let mut sums = vec![[0f32; 3]; centers.len()];
        counts.iter_mut().for_each(|n| *n = 0);
        for p in &points {
            let k = nearest(&centers, p);
            counts[k] += 1;
            (0..3).for_each(|i| sums[k][i] += p[i]);
        }
        for (k, c) in centers.iter_mut().enumerate() {
            if counts[k] > 0 {
                *c = sums[k].map(|v| v / counts[k] as f32);
            }
        }
    }
    let mut kept: Vec<(usize, [f32; 3])> = counts.into_iter().zip(centers).collect();
    kept.sort_by_key(|k| std::cmp::Reverse(k.0));
    let (share, of) = AREA_COLOR_SHARE;
    let colors: Vec<[f32; 3]> = kept
        .iter()
        .enumerate()
        .filter(|(i, (n, _))| *i == 0 || n * of >= points.len() * share)
        .map(|(_, (_, c))| from_range_features(*c))
        .collect();
    Some(ColorSample::Area(colors))
}
/// The Luminance Range an area's Oklab colors make: from the lightness that one
/// in twenty of them falls below to the one that one in twenty rises above.
/// `None` without colors.
pub fn area_luminance(labs: &[[f32; 3]]) -> Option<(f32, f32)> {
    if labs.is_empty() {
        return None;
    }
    let mut l: Vec<f32> = labs.iter().map(|p| p[0].clamp(0., 1.)).collect();
    l.sort_by(f32::total_cmp);
    let at = |q: usize| l[(l.len() - 1) * q / 20];
    Some((at(1), at(19)))
}
/// The Depth Range an area's depth samples (`0` = Near, `1` = Far) make:
/// from the 5th percentile to the 95th percentile, matching [`area_luminance`].
/// `None` without samples.
pub fn area_depth(depths: &[f32]) -> Option<(f32, f32)> {
    if depths.is_empty() {
        return None;
    }
    let mut d: Vec<f32> = depths.iter().map(|v| v.clamp(0., 1.)).collect();
    d.sort_by(f32::total_cmp);
    let at = |q: usize| d[(d.len() - 1) * q / 20];
    Some((at(1), at(19)))
}
/// Scalar value in `[low, high]`, fading linearly over `falloff` outside it.
pub(crate) fn scalar_range_weight(low: f32, high: f32, falloff: [f32; 2], value: f32) -> f32 {
    let v = value.clamp(0., 1.);
    if v < low {
        if falloff[0] <= 0. {
            0.
        } else {
            (1. - (low - v) / falloff[0]).max(0.)
        }
    } else if v > high {
        if falloff[1] <= 0. {
            0.
        } else {
            (1. - (v - high) / falloff[1]).max(0.)
        }
    } else {
        1.
    }
}
/// Lightness in `[low, high]`, fading linearly over `falloff` outside it.
pub(crate) fn luminance_weight(low: f32, high: f32, falloff: [f32; 2], lab: [f32; 3]) -> f32 {
    scalar_range_weight(low, high, falloff, lab[0])
}
/// Normalized depth (`0` = Near, `1` = Far) in `[low, high]`, fading linearly
/// over `falloff` outside it.
pub(crate) fn depth_weight(low: f32, high: f32, falloff: [f32; 2], depth: f32) -> f32 {
    scalar_range_weight(low, high, falloff, depth)
}
/// Normalized (`0..=1`) histogram of a 16-bit depth map across `bins` buckets,
/// for drawing the depth distribution behind the range bar.
pub fn depth_histogram(
    bitmap: &rawmakase_model::storage::bitmaps::Bitmap,
    bins: usize,
) -> Vec<f32> {
    if bins == 0 || bitmap.channels != 1 || bitmap.depth != 2 {
        return Vec::new();
    }
    let mut counts = vec![0u32; bins];
    for chunk in bitmap.data.as_chunks::<2>().0 {
        let v = u16::from_le_bytes(*chunk) as f32 / 65_535.;
        let b = ((v * bins as f32).floor() as usize).min(bins - 1);
        counts[b] += 1;
    }
    let max = counts.iter().copied().max().unwrap_or(0);
    if max == 0 {
        return vec![0.; bins];
    }
    let inv = 1. / max as f32;
    counts.into_iter().map(|c| c as f32 * inv).collect()
}
fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_select_near_colors_and_lightness() {
        let red = oklab([0.8, 0.2, 0.2]);
        let blue = oklab([0.2, 0.3, 0.8]);
        let at = |c| [ColorSample::point(c)];
        assert_eq!(color_weight(&at(red), 0.5, red), 1.);
        assert_eq!(color_weight(&at(red), 0.5, blue), 0.);
        // A darker red still counts; a wider Refine selects more.
        let dark = oklab([0.5, 0.12, 0.12]);
        assert!(color_weight(&at(red), 0.5, dark) > color_weight(&at(red), 0.1, dark));
        let gray = oklab([0.5; 3]);
        assert_eq!(luminance_weight(0.4, 0.8, [0., 0.], gray), 1.);
        assert_eq!(luminance_weight(0.7, 0.8, [0., 0.], gray), 0.);
        let w = luminance_weight(0.7, 0.8, [0.2, 0.], gray);
        assert!(w > 0. && w < 1.);
    }
    /// A box over an object of varied shades selects every shade in it, where a
    /// click on one of them leaves the others out; colors outside it stay out.
    #[test]
    fn an_area_sample_selects_the_colors_in_its_box() {
        let shades: Vec<[f32; 3]> = (0..200)
            .map(|i| {
                let t = i as f32 / 199.;
                oklab([0.9 - 0.3 * t, 0.15 + 0.35 * t, 0.1])
            })
            .collect();
        let area = [area_sample(&shades).unwrap()];
        assert!(area[0].is_area() && area[0].colors().len() > 1, "{area:?}");
        let (first, last) = (shades[0], shades[199]);
        let click = [ColorSample::point(first)];
        assert!(color_weight(&click, 0.5, last) < 0.5);
        for s in &shades {
            assert!(color_weight(&area, 0.5, *s) > 0.99, "{s:?}");
        }
        let blue = oklab([0.2, 0.3, 0.8]);
        assert_eq!(color_weight(&area, 0.5, blue), 0.);
        assert!(area_sample(&[]).is_none());
        // One color's box is an area of that one color.
        let one = area_sample(&[first; 4]).unwrap();
        assert!(one.is_area() && one.colors().len() == 1);
        assert!(
            (0..3).all(|i| (one.colors()[0][i] - first[i]).abs() < 1e-5),
            "{one:?}"
        );
    }
    /// A box over two colors selects both, as a click on each would.
    #[test]
    fn an_area_sample_of_two_colors_selects_both() {
        let (red, green) = (oklab([0.8, 0.2, 0.15]), oklab([0.2, 0.7, 0.15]));
        let labs: Vec<[f32; 3]> = (0..100)
            .map(|i| if i % 2 == 0 { red } else { green })
            .collect();
        let area = [area_sample(&labs).unwrap()];
        assert_eq!(color_weight(&area, 0.5, red), 1.);
        assert_eq!(color_weight(&area, 0.5, green), 1.);
        assert_eq!(color_weight(&area, 0.5, oklab([0.2, 0.3, 0.8])), 0.);
    }
    /// A box's tones set the Luminance Range, leaving out the darkest and
    /// brightest twentieth.
    #[test]
    fn an_area_sets_the_luminance_range() {
        let mut labs: Vec<[f32; 3]> = (0..=100)
            .map(|i| [0.3 + 0.004 * i as f32, 0., 0.])
            .collect();
        labs.push([1., 0., 0.]);
        let (low, high) = area_luminance(&labs).unwrap();
        assert!(
            (low - 0.32).abs() < 0.01 && (high - 0.68).abs() < 0.01,
            "{low} {high}"
        );
        assert!(area_luminance(&[]).is_none());
    }
    /// A box that takes in a little background beside its object (a tenth of
    /// it here) still selects the object's shades and not the background.
    #[test]
    fn an_area_sample_leaves_out_the_background_a_box_takes_in() {
        let mut labs: Vec<[f32; 3]> = (0..90)
            .map(|i| {
                let t = i as f32 / 89.;
                oklab([0.9 - 0.3 * t, 0.15 + 0.2 * t, 0.1])
            })
            .collect();
        let wall = oklab([0.55, 0.5, 0.42]);
        labs.extend([wall; 10]);
        let area = [area_sample(&labs).unwrap()];
        assert_eq!(color_weight(&area, 0.5, wall), 0., "{area:?}");
        for s in &labs[..90] {
            assert!(color_weight(&area, 0.5, *s) > 0.99, "{s:?}");
        }
    }
    /// A large box is thinned to the pixels its colors are found from without
    /// falling in step with a pattern in it: in a 512 × 512 box of 32-pixel red
    /// and green stripes both are kept.
    #[test]
    fn a_large_box_keeps_colors_in_step_with_its_rows() {
        let (red, green) = (oklab([0.8, 0.2, 0.15]), oklab([0.2, 0.7, 0.15]));
        let labs: Vec<[f32; 3]> = (0..512 * 512)
            .map(|i| if (i % 512) / 32 % 2 == 0 { red } else { green })
            .collect();
        let area = [area_sample(&labs).unwrap()];
        assert_eq!(color_weight(&area, 0.5, red), 1., "{area:?}");
        assert_eq!(color_weight(&area, 0.5, green), 1., "{area:?}");
    }
    /// A color with exactly 15% of the box is kept: only less is background.
    #[test]
    fn a_color_with_exactly_the_least_share_is_kept() {
        let (red, green) = (oklab([0.8, 0.2, 0.15]), oklab([0.2, 0.7, 0.15]));
        let mut labs = vec![red; 85];
        labs.extend([green; 15]);
        let area = [area_sample(&labs).unwrap()];
        assert_eq!(color_weight(&area, 0.5, green), 1., "{area:?}");
    }
}
