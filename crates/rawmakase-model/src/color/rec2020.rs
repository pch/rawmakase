//! Authoritative linear Rec. 2020 (ITU-R BT.2020, D65 white) conversion
//! matrices shared by extension filters on CPU and GPU.
//!
//! Matrices are derived from the published chromaticities of ITU-R BT.2020
//! (`R = (0.708, 0.292)`, `G = (0.170, 0.797)`, `B = (0.131, 0.046)`,
//! `D65 = (0.3127, 0.3290)`), sRGB, Adobe RGB (1998), and ROMM / ProPhoto RGB
//! (D50 with Bradford D65↔D50 chromatic adaptation), consistent with
//! [`super::output::OutputSpace`] and [`super::hdr_output::HdrGamut::Rec2020`].
#![allow(clippy::excessive_precision)]

use super::{OutputSpace, mul};

/// Linear sRGB (D65) to linear Rec. 2020 (D65).
pub const SRGB_TO_REC2020: [[f32; 3]; 3] = [
    [0.627_403_896, 0.329_283_038, 0.043_313_066],
    [0.069_097_289, 0.919_540_395, 0.011_362_316],
    [0.016_391_439, 0.088_013_308, 0.895_595_253],
];

/// Linear Rec. 2020 (D65) to linear sRGB (D65).
pub const REC2020_TO_SRGB: [[f32; 3]; 3] = [
    [1.660_491_002, -0.587_641_139, -0.072_849_863],
    [-0.124_550_475, 1.132_899_897, -0.008_349_423],
    [-0.018_150_763, -0.100_578_898, 1.118_729_661],
];

/// Linear Adobe RGB (1998, D65) to linear Rec. 2020 (D65).
pub const ADOBE_TO_REC2020: [[f32; 3]; 3] = [
    [0.877_333_842, 0.077_493_707, 0.045_172_452],
    [0.096_622_591, 0.891_527_320, 0.011_850_088],
    [0.022_921_063, 0.043_036_685, 0.934_042_252],
];

/// Linear Rec. 2020 (D65) to linear Adobe RGB (1998, D65).
pub const REC2020_TO_ADOBE: [[f32; 3]; 3] = [
    [1.151_978_395, -0.097_503_055, -0.054_475_339],
    [-0.124_550_475, 1.132_899_897, -0.008_349_423],
    [-0.022_530_383, -0.049_806_507, 1.072_336_890],
];

/// Linear ProPhoto RGB (D50) to linear Rec. 2020 (D65), matching
/// [`super::hdr_output::HdrGamut::Rec2020::prophoto_to_rgb`].
pub const PROPHOTO_TO_REC2020: [[f32; 3]; 3] = [
    [1.200_676_491, -0.057_464_141, -0.143_130_578],
    [-0.069_923_905, 1.080_593_300, -0.010_682_293],
    [0.005_535_414, -0.040_767_647, 1.035_017_928],
];

/// Linear Rec. 2020 (D65) to linear ProPhoto RGB (D50), exact inverse of
/// [`PROPHOTO_TO_REC2020`].
pub const REC2020_TO_PROPHOTO: [[f32; 3]; 3] = [
    [0.835_170_377, 0.048_789_214, 0.115_997_604],
    [0.054_019_759, 0.928_933_764, 0.017_057_697],
    [-0.002_338_854, 0.036_328_236, 0.966_218_343],
];

/// Relative luminance weights of linear Rec. 2020 (ITU-R BT.2020 Y row).
pub const REC2020_Y: [f32; 3] = [0.262_700_212, 0.677_998_072, 0.059_301_716];

/// Relative luminance of a linear Rec. 2020 color.
#[inline]
pub fn luminance(rgb: [f32; 3]) -> f32 {
    REC2020_Y[0] * rgb[0] + REC2020_Y[1] * rgb[1] + REC2020_Y[2] * rgb[2]
}

/// Converts linear sRGB (D65) to linear Rec. 2020 (D65), unclipped.
#[inline]
pub fn srgb_to_rec2020(rgb: [f32; 3]) -> [f32; 3] {
    mul(SRGB_TO_REC2020, rgb)
}

/// Converts linear Rec. 2020 (D65) to linear sRGB (D65), unclipped.
#[inline]
pub fn rec2020_to_srgb(rgb: [f32; 3]) -> [f32; 3] {
    mul(REC2020_TO_SRGB, rgb)
}

/// Converts linear Adobe RGB (1998, D65) to linear Rec. 2020 (D65), unclipped.
#[inline]
pub fn adobe_to_rec2020(rgb: [f32; 3]) -> [f32; 3] {
    mul(ADOBE_TO_REC2020, rgb)
}

/// Converts linear Rec. 2020 (D65) to linear Adobe RGB (1998, D65), unclipped.
#[inline]
pub fn rec2020_to_adobe(rgb: [f32; 3]) -> [f32; 3] {
    mul(REC2020_TO_ADOBE, rgb)
}

/// Converts linear ProPhoto RGB (D50) to linear Rec. 2020 (D65), unclipped.
#[inline]
pub fn prophoto_to_rec2020(rgb: [f32; 3]) -> [f32; 3] {
    mul(PROPHOTO_TO_REC2020, rgb)
}

/// Converts linear Rec. 2020 (D65) to linear ProPhoto RGB (D50), unclipped.
#[inline]
pub fn rec2020_to_prophoto(rgb: [f32; 3]) -> [f32; 3] {
    mul(REC2020_TO_PROPHOTO, rgb)
}

/// Converts linear RGB in `space` to unclipped linear Rec. 2020 (D65).
#[inline]
pub fn output_space_to_rec2020(space: OutputSpace, linear: [f32; 3]) -> [f32; 3] {
    match space {
        OutputSpace::Srgb => srgb_to_rec2020(linear),
        OutputSpace::AdobeRgb => adobe_to_rec2020(linear),
        OutputSpace::ProPhoto => prophoto_to_rec2020(linear),
    }
}

/// Converts unclipped linear Rec. 2020 (D65) to linear RGB in `space`.
#[inline]
pub fn rec2020_to_output_space(space: OutputSpace, linear: [f32; 3]) -> [f32; 3] {
    match space {
        OutputSpace::Srgb => rec2020_to_srgb(linear),
        OutputSpace::AdobeRgb => rec2020_to_adobe(linear),
        OutputSpace::ProPhoto => rec2020_to_prophoto(linear),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::hdr_output::HdrGamut;

    type M = [[f64; 3]; 3];
    fn mul64(a: M, b: M) -> M {
        std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
    }
    fn inv64(m: M) -> M {
        let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
        std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let (r0, r1) = ((j + 1) % 3, (j + 2) % 3);
                let (c0, c1) = ((i + 1) % 3, (i + 2) % 3);
                (m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0]) / det
            })
        })
    }
    fn xyz([x, y]: [f64; 2]) -> [f64; 3] {
        [x / y, 1., (1. - x - y) / y]
    }
    fn to_xyz(primaries: [[f64; 2]; 3], white: [f64; 2]) -> M {
        let p: M = std::array::from_fn(|i| std::array::from_fn(|j| xyz(primaries[j])[i]));
        let s = inv64(p);
        let w = xyz(white);
        let scale: [f64; 3] = std::array::from_fn(|i| (0..3).map(|k| s[i][k] * w[k]).sum());
        std::array::from_fn(|i| std::array::from_fn(|j| p[i][j] * scale[j]))
    }
    fn bradford(from: [f64; 2], to: [f64; 2]) -> M {
        let b: M = [
            [0.8951, 0.2664, -0.1614],
            [-0.7502, 1.7135, 0.0367],
            [0.0389, -0.0685, 1.0296],
        ];
        let cone = |w: [f64; 2]| -> [f64; 3] {
            let w = xyz(w);
            std::array::from_fn(|i| (0..3).map(|k| b[i][k] * w[k]).sum())
        };
        let (s, d) = (cone(from), cone(to));
        let scale: M =
            std::array::from_fn(|i| std::array::from_fn(|j| if i == j { d[i] / s[i] } else { 0. }));
        mul64(inv64(b), mul64(scale, b))
    }
    fn close(a: [[f32; 3]; 3], b: M) {
        for (ra, rb) in a.iter().zip(b) {
            for (x, y) in ra.iter().zip(rb) {
                assert!((f64::from(*x) - y).abs() < 1e-6, "{a:?} != {b:?}");
            }
        }
    }

    #[test]
    fn matrices_match_published_primaries_and_hdr_output() {
        const D65: [f64; 2] = [0.3127, 0.3290];
        const D50: [f64; 2] = [0.3457, 0.3585];
        const SRGB: [[f64; 2]; 3] = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];
        const ADOBE: [[f64; 2]; 3] = [[0.64, 0.33], [0.21, 0.71], [0.15, 0.06]];
        const ROMM: [[f64; 2]; 3] = [[0.7347, 0.2653], [0.1596, 0.8404], [0.0366, 0.0001]];
        const REC2020: [[f64; 2]; 3] = [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046]];

        let srgb = to_xyz(SRGB, D65);
        let adobe = to_xyz(ADOBE, D65);
        let romm = to_xyz(ROMM, D50);
        let rec2020 = to_xyz(REC2020, D65);

        let s2r = mul64(inv64(rec2020), srgb);
        let a2r = mul64(inv64(rec2020), adobe);
        let p2r = mul64(inv64(rec2020), mul64(bradford(D50, D65), romm));

        close(SRGB_TO_REC2020, s2r);
        close(REC2020_TO_SRGB, inv64(s2r));
        close(ADOBE_TO_REC2020, a2r);
        close(REC2020_TO_ADOBE, inv64(a2r));

        // Matches HdrGamut::Rec2020::prophoto_to_rgb() to float precision, and
        // stays within 3e-4 of the 4-decimal D50 chromaticity derivation.
        let hdr_p2r = HdrGamut::Rec2020.prophoto_to_rgb();
        for i in 0..3 {
            for j in 0..3 {
                assert!(
                    (PROPHOTO_TO_REC2020[i][j] - hdr_p2r[i][j]).abs() < 1e-6,
                    "PROPHOTO_TO_REC2020[{i}][{j}] = {} != hdr {}",
                    PROPHOTO_TO_REC2020[i][j],
                    hdr_p2r[i][j]
                );
                assert!(
                    (f64::from(PROPHOTO_TO_REC2020[i][j]) - p2r[i][j]).abs() < 3e-4,
                    "PROPHOTO_TO_REC2020[{i}][{j}] vs D50"
                );
            }
        }
        // Rec. 2020 luminance matches Y row.
        for i in 0..3 {
            assert!((f64::from(REC2020_Y[i]) - rec2020[1][i]).abs() < 1e-6);
        }
    }

    #[test]
    fn round_trips_preserve_white_and_wide_gamut_colors() {
        let samples = [
            [1.0, 1.0, 1.0],
            [0.0, 0.0, 0.0],
            [0.8, 0.2, 0.1],
            [-0.1, 1.5, 0.3],
            [3.2, 0.5, 2.7],
        ];
        for space in OutputSpace::ALL {
            for c in samples {
                let back = rec2020_to_output_space(space, output_space_to_rec2020(space, c));
                for ch in 0..3 {
                    assert!(
                        (back[ch] - c[ch]).abs() < 1e-5,
                        "{space:?} {c:?} -> {back:?}"
                    );
                }
            }
            let white = output_space_to_rec2020(space, [1.0; 3]);
            assert!(
                white.iter().all(|v| (v - 1.0).abs() < 3e-4),
                "{space:?}: {white:?}"
            );
        }
        assert!((luminance([1.0; 3]) - 1.0).abs() < 1e-6);
    }
}
