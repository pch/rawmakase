//! Basic > Clarity (negative), following Camera Raw 19.0.1 in the scene tone stage:
//! a single linear-light Gaussian blur of fast ProPhoto luminance
//! (`L255 = 0.25 R + 0.50 G + 0.25 B`, σ = 0.01416 × long edge), blended with the
//! pixel's own `sqrt(L255)` via a shadow taper `w(L255)` and squared back to linear
//! luminance:
//!
//! `L_out = ((1 − a_eff) · sqrt(L) + a_eff · sqrt(G_σ(L)))²`, applied as a scalar gain
//! `L_out / L` to all three channels.
//!
//! Positive Clarity runs in `clarity_rule.rs`.
//! See docs/scene-tone-stage.md and docs/tone-controls.md#clarity.
use crate::model::recipe::Recipe;
use rayon::prelude::*;

/// The Clarity this recipe renders in the scene tone stage.
pub(crate) fn measured(r: &Recipe) -> f32 {
    r.effects.clarity
}

/// Fast ProPhoto luminance used by Camera Raw 19.0.1's negative Clarity
/// (`0.25 R + 0.50 G + 0.25 B`, measured to within 0.005 EV on iso-luminant color edges).
#[inline]
pub(crate) fn l255(p: [f32; 3]) -> f32 {
    (0.25 * p[0] + 0.50 * p[1] + 0.25 * p[2]).max(0.)
}

/// Gaussian spatial σ as a fraction of the image's long edge (`sqrt(2) / 100`, verified
/// across 512×384, 1024×768 and 512×512 step-edge probes in Camera Raw 19.0.1).
const NEG_SIGMA: f32 = 0.01416;

/// Shadow taper bounds in `L^(1/4)` (`sqrt(sqrt(L255))`), matching Camera Raw 19.0.1's
/// post-Exposure shadow rolloff from `L = 0.0051` (0) to `L = 0.2221` (1).
const TAPER_LO: f32 = 0.26730;
const TAPER_HI: f32 = 0.68648;
/// SDR highlight protection rolloff (`smoothstep` from `1` at `0.40` to `0` at `0.953`),
/// matching Camera Raw 19.0.1's SDR negative Clarity so bright speculars stay white.
const SDR_HI_LO: f32 = 0.400;
const SDR_HI_HI: f32 = 0.953;
/// SDR maximum lift (+1.0 EV = 2.0×), matching Camera Raw 19.0.1's SDR gain clamp.
const SDR_MAX_EV: f32 = 1.0;

/// Mask negative Clarity attenuation factor relative to the global slider (measured at
/// `0.75` across `-50`, `-100`, `-50 @ Amount 150%`, and `global -30 + mask -30`).
pub(crate) const MASK_NEG_SCALE: f32 = 0.75;

/// Blend weight `a(|s|)` for negative Clarity magnitude `s = |clarity| ∈ [0, 1]`,
/// fitted to Camera Raw 19.0.1 at `-25` (0.2310), `-50` (0.4258), `-75` (0.5874) and
/// `-100` (0.7186) to within `4e-5`.
#[inline]
pub(crate) fn neg_alpha(mag: f32) -> f32 {
    let s = mag.clamp(0., 1.);
    s * (1.0003388 + s * (-0.3132731 + s * 0.0315573))
}

/// Combined negative Clarity blend weight for global `global` and mask delta `mask`
/// (each in `[-1, 1]`, where the net Clarity `global + mask < 0`).
///
/// Global and mask negative Clarity compose multiplicatively as
/// `1 − (1 − a_global) · (1 − 0.75 · a_mask)`, matching Camera Raw 19.0.1 on both
/// pure-mask and combined global+mask probes. When global is positive and a stronger
/// negative mask pulls the net slider negative, the net negative magnitude uses the
/// mask scale.
#[inline]
pub(crate) fn combined_neg_alpha(global: f32, mask: f32) -> f32 {
    let net = global + mask;
    if net >= 0. {
        return 0.;
    }
    if global < 0. && mask < 0. {
        let ag = neg_alpha(-global);
        let am = MASK_NEG_SCALE * neg_alpha(-mask);
        1. - (1. - ag) * (1. - am)
    } else if global >= 0. {
        MASK_NEG_SCALE * neg_alpha(-net)
    } else {
        neg_alpha(-net)
    }
}

/// Post-Exposure shadow taper `w(L255) ∈ [0, 1]` (quintic smootherstep in `L255^(1/4)`).
#[inline]
pub(crate) fn neg_taper(l255: f32) -> f32 {
    let q = l255.max(0.).sqrt().sqrt();
    let u = ((q - TAPER_LO) / (TAPER_HI - TAPER_LO)).clamp(0., 1.);
    u * u * u * (u * (6. * u - 15.) + 10.)
}

/// SDR highlight protection rolloff `w_hi(s) ∈ [0, 1]` on post-`GlobalTone` SDR
/// luminance `s`: `1` below `0.40`, smoothly dropping to `0` above `0.953`.
#[inline]
pub(crate) fn neg_hi_taper(s: f32) -> f32 {
    let u = ((SDR_HI_HI - s) / (SDR_HI_HI - SDR_HI_LO)).clamp(0., 1.);
    u * u * (3. - 2. * u)
}

/// Evaluates negative Clarity's log2 luminance gain for a pixel with fast luminance
/// `l255`, bilinearly sampled `sqrt_blur = sqrt(G_σ(L255))`, and blend weight `alpha`.
#[inline]
pub(crate) fn eval_neg_ev(sqrt_blur: f32, l255: f32, alpha: f32) -> f32 {
    if alpha <= 0. || l255 <= 1e-9 {
        return 0.;
    }
    let sq_l = l255.sqrt();
    let a_eff = alpha * neg_taper(l255);
    let sq_out = sq_l + a_eff * (sqrt_blur - sq_l);
    if sq_out <= 1e-9 {
        0.
    } else {
        2. * (sq_out / sq_l).log2()
    }
}

/// As [`eval_neg_ev`], for SDR post-`GlobalTone` luminance `s`: applies highlight
/// protection [`neg_hi_taper`] and Camera Raw 19.0.1's `+1.0 EV` (`2×`) lift cap.
#[inline]
pub(crate) fn eval_neg_ev_sdr(sqrt_blur: f32, s: f32, alpha: f32) -> f32 {
    if alpha <= 0. || s <= 1e-9 {
        return 0.;
    }
    let sq_l = s.sqrt();
    let a_eff = alpha * neg_taper(s) * neg_hi_taper(s);
    let sq_out = sq_l + a_eff * (sqrt_blur - sq_l);
    if sq_out <= 1e-9 {
        0.
    } else {
        (2. * (sq_out / sq_l).log2()).min(SDR_MAX_EV)
    }
}

/// Precomputed `sqrt(G_σ(L255))` grid on the measurement map for negative Clarity.
#[derive(Clone)]
pub(crate) struct NegClarityMap {
    sqrt_blur: std::sync::Arc<[f32]>,
}

impl NegClarityMap {
    /// Blurs linear `l255` (`w` × `h`) with a separable Gaussian of σ =
    /// [`NEG_SIGMA`] × `max(w, h)` and stores `sqrt(B)` per cell.
    pub(crate) fn of(l255: &[f32], w: usize, h: usize) -> Self {
        if w == 0 || h == 0 || l255.is_empty() {
            return Self {
                sqrt_blur: std::sync::Arc::from([]),
            };
        }
        let sigma = NEG_SIGMA * w.max(h) as f32;
        let blurred = gaussian_blur(l255, w, h, sigma);
        let sqrt_blur: Vec<f32> = blurred.into_iter().map(|b| b.max(0.).sqrt()).collect();
        Self {
            sqrt_blur: sqrt_blur.into(),
        }
    }

    /// Raw `sqrt(G_σ(L255))` slice for bilinear grid sampling (`local_tone::grid_sample`).
    #[inline]
    pub(crate) fn sqrt_blur(&self) -> &[f32] {
        &self.sqrt_blur
    }

    /// GPU layout: one float (`sqrt(G_σ(L255))`) per measurement cell.
    pub(crate) fn values(&self) -> impl Iterator<Item = f32> + '_ {
        self.sqrt_blur.iter().copied()
    }
}

/// Exact separable 1D Gaussian blur (radius `ceil(3 σ)`, edge-clamped).
fn gaussian_blur(x: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if sigma < 0.25 || w == 0 || h == 0 {
        return x.to_vec();
    }
    let r = (3. * sigma).ceil() as usize;
    let inv2s2 = 0.5 / (sigma as f64 * sigma as f64);
    let mut kernel = Vec::with_capacity(r + 1);
    let mut sum = 1.0f64;
    kernel.push(1.0f64);
    for k in 1..=r {
        let v = (-(k as f64 * k as f64) * inv2s2).exp();
        kernel.push(v);
        sum += 2. * v;
    }
    let kernel: Vec<f32> = kernel.into_iter().map(|v| (v / sum) as f32).collect();
    let r_i = r as isize;
    let w_i = w as isize;
    let h_i = h as isize;

    let mut tmp = vec![0f32; x.len()];
    tmp.par_chunks_exact_mut(w)
        .zip(x.par_chunks_exact(w))
        .for_each(|(dst, row)| {
            for (i, out) in dst.iter_mut().enumerate() {
                let mut acc = row[i] * kernel[0];
                let i_i = i as isize;
                for k in 1..=r_i {
                    let lo = (i_i - k).clamp(0, w_i - 1) as usize;
                    let hi = (i_i + k).clamp(0, w_i - 1) as usize;
                    acc += (row[lo] + row[hi]) * kernel[k as usize];
                }
                *out = acc;
            }
        });

    let mut out = vec![0f32; x.len()];
    out.par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, dst)| {
            let y_i = y as isize;
            let center = &tmp[y * w..(y + 1) * w];
            for (i, d) in dst.iter_mut().enumerate() {
                *d = center[i] * kernel[0];
            }
            for k in 1..=r_i {
                let wk = kernel[k as usize];
                let lo = (y_i - k).clamp(0, h_i - 1) as usize;
                let hi = (y_i + k).clamp(0, h_i - 1) as usize;
                let r_lo = &tmp[lo * w..(lo + 1) * w];
                let r_hi = &tmp[hi * w..(hi + 1) * w];
                for i in 0..w {
                    dst[i] += (r_lo[i] + r_hi[i]) * wk;
                }
            }
        });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_image_and_zero_clarity_are_exact_identity() {
        let (w, h) = (40, 30);
        let l = vec![0.35f32; w * h];
        let map = NegClarityMap::of(&l, w, h);
        for (&sq_b, &lv) in map.sqrt_blur().iter().zip(&l) {
            assert!(eval_neg_ev(sq_b, lv, neg_alpha(1.)).abs() < 1e-5);
            assert_eq!(eval_neg_ev(sq_b, lv, 0.), 0.);
        }
    }

    #[test]
    fn step_edge_matches_camera_raw_across_hdr_range() {
        let (w, h) = (512, 32);
        let mut l = vec![0.25f32; w * h];
        for y in 0..h {
            for x in 256..w {
                l[y * w + x] = 4.0;
            }
        }
        let map = NegClarityMap::of(&l, w, h);
        // Dark side next to a 4-stop HDR edge lifts strongly; bright side pulls down.
        let dark_ev = eval_neg_ev(map.sqrt_blur()[16 * w + 254], 0.25, neg_alpha(1.));
        let bright_ev = eval_neg_ev(map.sqrt_blur()[16 * w + 258], 4.0, neg_alpha(1.));
        assert!(dark_ev > 1.5, "expected strong HDR lift, got {dark_ev}");
        assert!(
            bright_ev < -0.2,
            "expected bright pull-down, got {bright_ev}"
        );
        // Far from the edge returns to identity.
        assert!(eval_neg_ev(map.sqrt_blur()[16 * w + 10], 0.25, neg_alpha(1.)).abs() < 1e-4);
        assert!(eval_neg_ev(map.sqrt_blur()[16 * w + 500], 4.0, neg_alpha(1.)).abs() < 1e-4);
    }

    #[test]
    fn shadow_taper_vanishes_in_deep_shadows_and_saturates_at_quarter_white() {
        assert_eq!(neg_taper(0.), 0.);
        assert_eq!(neg_taper(0.002), 0.);
        assert!(neg_taper(0.05) > 0.45 && neg_taper(0.05) < 0.55);
        assert_eq!(neg_taper(0.25), 1.);
        assert_eq!(neg_taper(4.0), 1.);
    }

    #[test]
    fn alpha_and_mask_composition_match_camera_raw() {
        assert_eq!(neg_alpha(0.), 0.);
        assert!((neg_alpha(0.25) - 0.2310).abs() < 1e-3);
        assert!((neg_alpha(0.50) - 0.4258).abs() < 1e-3);
        assert!((neg_alpha(0.75) - 0.5874).abs() < 1e-3);
        assert!((neg_alpha(1.00) - 0.7186).abs() < 1e-3);
        assert!((combined_neg_alpha(0., -0.5) - 0.3193).abs() < 2e-3);
        assert!((combined_neg_alpha(0., -1.0) - 0.5390).abs() < 2e-3);
        assert!((combined_neg_alpha(-0.3, -0.3) - 0.4215).abs() < 2e-3);
        assert_eq!(combined_neg_alpha(0.5, -0.3), 0.);
    }
}
