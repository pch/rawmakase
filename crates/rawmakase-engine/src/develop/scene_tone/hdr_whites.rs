//! Whites in an HDR render, measured on Camera Raw 18.7's renders of gray ramps through
//! a linear profile at HDR limit 8, as gains over the scene value.
//!
//! Negative Whites is the same gain at sensor whites of 4, 16 and 64 and at limits 2.3
//! and 8 (below the limit), whatever the photo: −100 darkens scene 1 by 0.7 stop and
//! scene 10 by 1.16. Between the measured positions (−100, −50, −25) the gain is
//! interpolated; beyond the ramp (scene 12) it stays at its last value.
//!
//! Positive Whites follows the photo's level ([`super::PhotoMeasures::hdr_whites_level`],
//! with Exposure): Camera Raw 19.0.1 scales linear ProPhoto RGB by
//! `1 + A(w, L) * S / (S + 1)` keyed on `S = L255(rgb) = 0.25 R + 0.50 G + 0.25 B`
//! before the default black toe, with `A_100(L) = (4 / min(L, 2))^2 - 1` (plateaus at
//! `A_100 = 3` from `L = 2` up, i.e. `level >= 1`) and
//! `1 + A(w, L) = (1 + A_100(L))^(w^1.385)`. It does not follow the sensor's white or
//! the HDR limit, and is sampled onto the shared 85-knot log2 grid so CPU and GPU
//! (`develop.wgsl`) share one lookup.
#[rustfmt::skip]
#[allow(clippy::excessive_precision)]
mod data {
    include!("hdr_whites_data.rs");
}
use data::{WHITES, WHITES_FIRST, WHITES_STEP, WHITES_VALUES};

/// The gains' samples, over log2 scene values from [`FIRST`] in steps of [`STEP`]: 85
/// quarter-stop knots from −14 to +7 stops, extending the negative table's 73 knots.
pub(crate) const SAMPLES: usize = 85;
const FIRST: f32 = WHITES_FIRST;
const STEP: f32 = WHITES_STEP;
/// The gains' grid over log2 scene value: the first sample and the step, for the GPU
/// port, which reads [`gain`]'s samples as they are.
pub(crate) const GRID: [f32; 2] = [FIRST, STEP];
/// Scene values from here up render as themselves in HDR at Whites 0; below, the
/// default black point's toe applies as in SDR.
pub(crate) const IDENTITY_FROM: f32 = 0.5;

/// The gains (log2) at Whites `whites` (−1 to 1) on a photo whose level is `level`
/// (log2, at the render's Exposure; only positive Whites reads it), over log2 scene values.
pub(crate) fn gains(whites: f32, level: f32) -> [f32; SAMPLES] {
    let whites = whites.clamp(-1., 1.);
    if whites > 0. {
        return positive(whites, level);
    }
    // The measured positions with 0 (no gain) after −0.25.
    let positions = [-1., -0.5, -0.25, 0.];
    let row = |i: usize, k: usize| match i {
        0..=2 => WHITES[i][k.min(WHITES[i].len() - 1)],
        _ => 0.,
    };
    debug_assert_eq!(WHITES_VALUES[..], positions[..3]);
    let i = positions
        .windows(2)
        .position(|w| whites <= w[1])
        .unwrap_or(positions.len() - 2);
    let t = (whites - positions[i]) / (positions[i + 1] - positions[i]);
    std::array::from_fn(|k| row(i, k) * (1. - t) + row(i + 1, k) * t)
}

/// Positive Whites' gains (log2) at `whites` (0 to 1) and `level` (log2 photo level).
///
/// Camera Raw 19.0.1 applies `rgb * (1 + A * S / (S + 1))` keyed on `S = L255(rgb)`
/// before the default black toe, with:
/// - `A_100(L) = (4 / min(L, 2))^2 - 1` (plateaus at `A_100 = 3` for `L >= 2`, i.e. `level >= 1`),
/// - `1 + A(w, L) = (1 + A_100(L))^(w^1.385)`.
///
/// Sampled onto the shared log2 grid so CPU and GPU (`develop.wgsl`) share one lookup.
fn positive(whites: f32, level: f32) -> [f32; SAMPLES] {
    let l = level.clamp(-5., 1.).exp2();
    let ratio = 4. / l;
    let base = ratio * ratio; // 1 + A_100(L)
    let a = base.powf(whites.powf(1.385)) - 1.;
    std::array::from_fn(|k| {
        let x = (FIRST + k as f32 * STEP).exp2();
        (1. + a * x / (x + 1.)).log2()
    })
}

/// The gain (log2) of `gains` at scene value `x`.
pub(crate) fn gain(gains: &[f32; SAMPLES], x: f32) -> f32 {
    if x.is_nan() || x <= 0. {
        return gains[0];
    }
    let f = ((x.log2() - FIRST) / STEP).clamp(0., (SAMPLES - 1) as f32);
    let i = (f as usize).min(SAMPLES - 2);
    let t = f - i as f32;
    gains[i] * (1. - t) + gains[i + 1] * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whites_zero_is_no_gain_and_negative_whites_is_as_measured() {
        assert!(gains(0., 0.).iter().all(|g| *g == 0.));
        // Camera Raw 18.7, gray ramp, HDR limit 8: log2 gain at scene 1.2006, the same at
        // every level.
        for level in [-3., 0., 4.] {
            assert!((gain(&gains(-1., level), 1.2006) + 0.712).abs() < 0.01);
        }
    }

    /// Camera Raw 19.0.1, gray and color ramps through a linear profile at HDR limit 8:
    /// positive Whites follows `1 + A * x / (x + 1)` with `A_100(L) = (4 / min(L, 2))^2 - 1`,
    /// plateauing from `L = 2` (`level = 1`) up.
    #[test]
    fn positive_whites_follows_the_photo_level() {
        // Plateau (level >= 1, L >= 2): A_100 = 3, +100 at scene 1 gives 1 + 3/2 = 2.5 (1.322 EV),
        // at scene 8 gives 1 + 24/9 = 3.667 (1.874 EV).
        assert!((gain(&gains(1., 4.), 1.) - 1.322).abs() < 0.005);
        assert!((gain(&gains(1., 4.), 8.) - 1.874).abs() < 0.005);
        assert!((gain(&gains(0.5, 4.), 1.) - 0.433).abs() < 0.005);
        assert_eq!(gains(1., 1.), gains(1., 6.));
        // A darker photo (L = 0.5, level = −1): A_100 = 63, +100 at scene 0.3 gives
        // 1 + 63 * 0.3 / 1.3 = 15.538 (3.958 EV).
        assert!((gain(&gains(0.5, -1.), 0.3) - 0.930).abs() < 0.01);
        assert!((gain(&gains(1., -1.), 0.3) - 3.958).abs() < 0.01);
        // L = 1 (level = 0), at +25: A = 16^(0.25^1.385) - 1 = 0.501, at x=1 -> 1.250 (0.322 EV).
        assert!((gain(&gains(0.25, 0.), 1.) - 0.322).abs() < 0.01);
        // Monotonic in Whites, and from no gain at 0.
        for level in [-3., -1.3, 0., 1.7, 4.] {
            let mut last = 0.;
            for w in 1..=20 {
                let g = gain(&gains(w as f32 / 20., level), 0.4);
                assert!(g >= last, "{level} {w}");
                last = g;
            }
            assert!(gain(&gains(0.01, level), 0.4) < 0.05);
        }
    }

    /// The output never decreases with the scene value, at any level and Whites.
    #[test]
    fn positive_whites_keeps_the_order_of_values() {
        for level in [-3., -2.1, -1., 0., 0.6, 2.] {
            for w in [0.1, 0.25, 0.6, 1.] {
                let g = gains(w, level);
                let mut last = 0f32;
                for k in 0..400 {
                    let x = (-14. + k as f32 * 0.05f32).exp2();
                    let y = x * gain(&g, x).exp2();
                    assert!(y >= last * 0.9999, "{level} {w} {x}");
                    last = y;
                }
            }
        }
    }
}
