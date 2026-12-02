//! Color Range and Luminance Range components: weights from the developed color of
//! each pixel, before local adjustments, as Lightroom's range masks select.
use crate::color::srgb_decode;
use crate::model::masks::ColorSample;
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
/// How close `lab` is to any sample: 1 near a sample, fading to 0. An area
/// sample selects as far as its spread, then fades as a click's does.
/// `amount` is Lightroom's Refine (0–1): higher selects a wider range.
pub(crate) fn color_weight(samples: &[ColorSample], amount: f32, lab: [f32; 3]) -> f32 {
    let tolerance = 0.04 + amount * 0.3;
    samples
        .iter()
        .map(|s| {
            let d = (color_distance(s.color, lab) - s.spread).max(0.);
            1. - smoothstep(tolerance * 0.4, tolerance, d)
        })
        .fold(0., f32::max)
}
/// How far apart two Oklab colors are for a Color Range. Chromaticity (Oklab a
/// and b relative to lightness, which stay put when a color is darker) counts
/// most and lightness a little, so a color selects in shadow and light alike.
fn color_distance(sample: [f32; 3], lab: [f32; 3]) -> f32 {
    let (c, t) = (chromaticity(lab), chromaticity(sample));
    ((c[0] - t[0]).powi(2) + (c[1] - t[1]).powi(2) + 0.2 * (lab[0] - sample[0]).powi(2)).sqrt()
}
fn chromaticity(p: [f32; 3]) -> [f32; 2] {
    let l = p[0].max(0.05);
    [p[1] / l, p[2] / l]
}
/// The sample for an area's Oklab colors, as Lightroom's dragged box makes one:
/// their typical color (the median chromaticity and lightness, which an outlier at
/// the box's edge doesn't pull), and as spread the distance that takes in nine
/// in ten of them. `None` without colors.
pub fn area_sample(labs: &[[f32; 3]]) -> Option<ColorSample> {
    if labs.is_empty() {
        return None;
    }
    let median = |f: &dyn Fn(&[f32; 3]) -> f32| {
        let mut v: Vec<f32> = labs.iter().map(f).collect();
        v.sort_by(f32::total_cmp);
        v[v.len() / 2]
    };
    let l = median(&|p| p[0]);
    let a = median(&|p| chromaticity(*p)[0]);
    let b = median(&|p| chromaticity(*p)[1]);
    let color = [l, a * l.max(0.05), b * l.max(0.05)];
    let mut d: Vec<f32> = labs.iter().map(|p| color_distance(color, *p)).collect();
    d.sort_by(f32::total_cmp);
    let spread = d[(d.len() - 1) * 9 / 10].clamp(0., 1.);
    // A box of one color is still an area sample, so it saves as one.
    Some(ColorSample {
        color,
        spread: spread.max(1e-4),
    })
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
/// Lightness in `[low, high]`, fading linearly over `falloff` outside it.
pub(crate) fn luminance_weight(low: f32, high: f32, falloff: [f32; 2], lab: [f32; 3]) -> f32 {
    let l = lab[0].clamp(0., 1.);
    if l < low {
        if falloff[0] <= 0. {
            0.
        } else {
            (1. - (low - l) / falloff[0]).max(0.)
        }
    } else if l > high {
        if falloff[1] <= 0. {
            0.
        } else {
            (1. - (l - high) / falloff[1]).max(0.)
        }
    } else {
        1.
    }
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
        let shades: Vec<[f32; 3]> = (0..20)
            .map(|i| {
                let t = i as f32 / 19.;
                oklab([0.9 - 0.3 * t, 0.15 + 0.35 * t, 0.1])
            })
            .collect();
        let area = [area_sample(&shades).unwrap()];
        assert!(area[0].is_area());
        let (first, last) = (shades[0], shades[19]);
        let click = [ColorSample::point(first)];
        assert!(color_weight(&click, 0.1, last) < 0.5);
        for s in &shades[1..19] {
            assert_eq!(color_weight(&area, 0.1, *s), 1.);
        }
        let blue = oklab([0.2, 0.3, 0.8]);
        assert_eq!(color_weight(&area, 0.5, blue), 0.);
        assert!(area_sample(&[]).is_none());
        // One color's box is still an area, close to a click on that color.
        let one = area_sample(&[first; 4]).unwrap();
        assert!(one.is_area() && one.spread < 1e-3);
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
}
