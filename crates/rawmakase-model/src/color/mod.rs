//! Color arithmetic and tone-curve primitives shared by camera profiles, the
//! develop pipeline, XMP and the interface. Depends on nothing else in the crate.
pub mod curve;
pub mod hdr_curve;
pub mod hdr_output;
pub mod hsv;
pub mod output;
pub mod rec2020;
pub use output::OutputSpace;

/// Relative luminance with the Rec. 709 / sRGB weights, in the units of `p`.
pub fn luminance(p: [f32; 3]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}
pub fn mul(m: [[f32; 3]; 3], p: [f32; 3]) -> [f32; 3] {
    m.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2])
}
/// The matrix product `a · b`.
pub fn mul_matrix(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}
pub fn inverse(m: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let [a, b, c] = m;
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let x = cross(b, c);
    let y = cross(c, a);
    let z = cross(a, b);
    let d = a[0] * x[0] + a[1] * x[1] + a[2] * x[2];
    if d.abs() < 1e-8 {
        return [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    }
    std::array::from_fn(|r| [x[r] / d, y[r] / d, z[r] / d])
}
pub fn srgb_decode(v: f32) -> f32 {
    if v <= 0.04045 {
        return v / 12.92;
    }
    #[cfg(target_arch = "wasm32")]
    if v <= 1.0 {
        return wasm_lut::srgb_decode_unit(v);
    }
    ((v + 0.055) / 1.055).powf(2.4)
}
pub fn srgb_encode(v: f32) -> f32 {
    if v <= 0.0031308 {
        return 12.92 * v;
    }
    #[cfg(target_arch = "wasm32")]
    if v <= 1.0 {
        return wasm_lut::srgb_encode_unit(v);
    }
    1.055 * v.max(0.).powf(1. / 2.4) - 0.055
}
/// A ROMM-encoded ProPhoto color (0–1) in Melissa RGB: the same primaries with the
/// sRGB tone curve, the space Lightroom judges its histogram and clipping in.
pub fn melissa(romm: [f32; 3]) -> [f32; 3] {
    romm.map(|v| srgb_encode(OutputSpace::ProPhoto.decode(v)))
}

#[inline]
pub(crate) fn pow_inv22(v: f32) -> f32 {
    #[cfg(target_arch = "wasm32")]
    if (0.0..=1.0).contains(&v) {
        return wasm_lut::pow_inv22_unit(v);
    }
    v.powf(1. / 2.2)
}

#[inline]
pub(crate) fn pow_22(v: f32) -> f32 {
    #[cfg(target_arch = "wasm32")]
    if (0.0..=1.0).contains(&v) {
        return wasm_lut::pow_22_unit(v);
    }
    v.powf(2.2)
}

#[inline]
pub(crate) fn pow_inv18(v: f32) -> f32 {
    #[cfg(target_arch = "wasm32")]
    if (0.0..=1.0).contains(&v) {
        return wasm_lut::pow_inv18_unit(v);
    }
    v.powf(1. / 1.8)
}

#[inline]
pub(crate) fn pow_18(v: f32) -> f32 {
    #[cfg(target_arch = "wasm32")]
    if (0.0..=1.0).contains(&v) {
        return wasm_lut::pow_18_unit(v);
    }
    v.powf(1.8)
}

/// Compact 1024-step L1-resident lookup tables for WebAssembly CPU fallback.
///
/// WebAssembly lacks a hardware `powf` instruction, so software `libm::powf`
/// accounted for >50% of single-threaded CPU develop time. Concave encode curves
/// (`v^(1/gamma)`) are indexed by `v.sqrt()` (a single native WASM `f32.sqrt`
/// instruction), keeping max interpolation error below `2e-6` across `[0, 1]`
/// (more than 1000× tighter than 8-bit display precision).
#[cfg(any(target_arch = "wasm32", test))]
mod wasm_lut {
    use std::sync::OnceLock;

    const STEPS: usize = 2048;
    const SCALE: f32 = STEPS as f32;

    #[inline]
    fn sample(table: &[f32; STEPS + 1], x: f32) -> f32 {
        let pos = x * SCALE;
        let idx = (pos as usize).min(STEPS - 1);
        let frac = pos - idx as f32;
        let a = table[idx];
        a + (table[idx + 1] - a) * frac
    }

    fn build_linear(f: impl Fn(f32) -> f32) -> Box<[f32; STEPS + 1]> {
        let mut t = Box::new([0f32; STEPS + 1]);
        for (i, slot) in t.iter_mut().enumerate() {
            *slot = f(i as f32 / SCALE);
        }
        t
    }

    fn build_sqrt(f: impl Fn(f32) -> f32) -> Box<[f32; STEPS + 1]> {
        let mut t = Box::new([0f32; STEPS + 1]);
        for (i, slot) in t.iter_mut().enumerate() {
            let x = i as f32 / SCALE;
            *slot = f(x * x);
        }
        t
    }

    #[inline]
    pub(super) fn srgb_decode_unit(v: f32) -> f32 {
        static TABLE: OnceLock<Box<[f32; STEPS + 1]>> = OnceLock::new();
        let table = TABLE.get_or_init(|| {
            build_linear(|x| {
                if x <= 0.04045 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                }
            })
        });
        sample(table, v)
    }

    #[inline]
    pub(super) fn srgb_encode_unit(v: f32) -> f32 {
        static TABLE: OnceLock<Box<[f32; STEPS + 1]>> = OnceLock::new();
        let table = TABLE.get_or_init(|| {
            build_sqrt(|x| {
                if x <= 0.0031308 {
                    12.92 * x
                } else {
                    1.055 * x.powf(1. / 2.4) - 0.055
                }
            })
        });
        sample(table, v.sqrt())
    }

    #[inline]
    pub(super) fn pow_inv22_unit(v: f32) -> f32 {
        static TABLE: OnceLock<Box<[f32; STEPS + 1]>> = OnceLock::new();
        let table = TABLE.get_or_init(|| build_sqrt(|x| x.powf(1. / 2.2)));
        sample(table, v.sqrt())
    }

    #[inline]
    pub(super) fn pow_22_unit(v: f32) -> f32 {
        static TABLE: OnceLock<Box<[f32; STEPS + 1]>> = OnceLock::new();
        let table = TABLE.get_or_init(|| build_linear(|x| x.powf(2.2)));
        sample(table, v)
    }

    #[inline]
    pub(super) fn pow_inv18_unit(v: f32) -> f32 {
        static TABLE: OnceLock<Box<[f32; STEPS + 1]>> = OnceLock::new();
        let table = TABLE.get_or_init(|| build_sqrt(|x| x.powf(1. / 1.8)));
        sample(table, v.sqrt())
    }

    #[inline]
    pub(super) fn pow_18_unit(v: f32) -> f32 {
        static TABLE: OnceLock<Box<[f32; STEPS + 1]>> = OnceLock::new();
        let table = TABLE.get_or_init(|| build_linear(|x| x.powf(1.8)));
        sample(table, v)
    }
}

#[cfg(test)]
mod lut_tests {
    use super::wasm_lut;

    #[test]
    fn wasm_gamma_luts_match_exact_powf_within_two_millionths() {
        let mut max_srgb_enc = 0f32;
        let mut max_srgb_dec = 0f32;
        let mut max_inv22 = 0f32;
        let mut max_22 = 0f32;
        let mut max_inv18 = 0f32;
        let mut max_18 = 0f32;
        for i in 0..=10_000 {
            let v = i as f32 / 10_000.;
            let exact_enc = if v <= 0.0031308 {
                12.92 * v
            } else {
                1.055 * v.powf(1. / 2.4) - 0.055
            };
            let exact_dec = if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            };
            max_srgb_enc = max_srgb_enc.max((wasm_lut::srgb_encode_unit(v) - exact_enc).abs());
            max_srgb_dec = max_srgb_dec.max((wasm_lut::srgb_decode_unit(v) - exact_dec).abs());
            max_inv22 = max_inv22.max((wasm_lut::pow_inv22_unit(v) - v.powf(1. / 2.2)).abs());
            max_22 = max_22.max((wasm_lut::pow_22_unit(v) - v.powf(2.2)).abs());
            max_inv18 = max_inv18.max((wasm_lut::pow_inv18_unit(v) - v.powf(1. / 1.8)).abs());
            max_18 = max_18.max((wasm_lut::pow_18_unit(v) - v.powf(1.8)).abs());
        }
        assert!(max_srgb_enc < 2e-6, "srgb_encode max err {max_srgb_enc}");
        assert!(max_srgb_dec < 2e-6, "srgb_decode max err {max_srgb_dec}");
        assert!(max_inv22 < 2e-6, "pow_inv22 max err {max_inv22}");
        assert!(max_22 < 2e-6, "pow_22 max err {max_22}");
        assert!(max_inv18 < 2e-6, "pow_inv18 max err {max_inv18}");
        assert!(max_18 < 2e-6, "pow_18 max err {max_18}");
    }
}
