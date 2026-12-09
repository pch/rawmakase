//! Linear transmission intensity (1-channel) and planar RGB (3-channel), the dust
//! model's inputs:
//! - For a SilverFast scanner file ([`from_samples`], [`rgb_from_samples`]): exact
//!   linear `u16 / 65535` samples with no per-tile or per-frame levels (grayscale
//!   replicated to `[I, I, I]` for the 3-channel contract).
//! - For a camera-digitized negative RAW ([`from_camera_rgb`], [`rgb_from_camera_rgb`]):
//!   white-balance-divided linear RGB scaled by one frame-wide gain so its mean's
//!   99.5th percentile lands at [`CAMERA_LEVEL`] (`0.85`), matching the camera-negative
//!   evaluation path.
//! - For any other linear RGB buffer ([`from_linear_rgb`], [`rgb_from_linear_rgb`]):
//!   clamped to `0..=1` (channel mean for 1-channel, planar `[R, G, B]` for 3-channel).

/// Target intensity for the 99.5th percentile of a camera-digitized negative RAW.
pub const CAMERA_LEVEL: f32 = 0.85;

/// The scanner intensity of `samples`, `channels` (1 or 3) interleaved per pixel:
/// `(r + g + b) / (3 × 65535)` or `v / 65535`, computed in `f32` in that order.
/// `None` for another channel count or a length that isn't whole pixels.
pub fn from_samples(samples: &[u16], channels: usize) -> Option<Vec<f32>> {
    if !matches!(channels, 1 | 3) || !samples.len().is_multiple_of(channels) {
        return None;
    }
    Some(match channels {
        1 => samples.iter().map(|v| *v as f32 / 65535.).collect(),
        _ => samples
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| (p[0] as f32 + p[1] as f32 + p[2] as f32) / (3. * 65535.))
            .collect(),
    })
}

/// Three planar channels (`[R, G, B]`, each `width × height` row by row) normalized
/// by `65535` in `f32`. Grayscale scans (`channels == 1`) are replicated to `[I, I, I]`.
/// `None` for another channel count or a length that isn't whole pixels.
pub fn rgb_from_samples(samples: &[u16], channels: usize) -> Option<Vec<f32>> {
    if !matches!(channels, 1 | 3) || !samples.len().is_multiple_of(channels) {
        return None;
    }
    let pixels = samples.len() / channels;
    let mut out = vec![0f32; pixels * 3];
    let (r, gb) = out.split_at_mut(pixels);
    let (g, b) = gb.split_at_mut(pixels);
    match channels {
        1 => {
            for (i, v) in samples.iter().enumerate() {
                let f = *v as f32 / 65535.;
                r[i] = f;
                g[i] = f;
                b[i] = f;
            }
        }
        _ => {
            for (i, p) in samples.as_chunks::<3>().0.iter().enumerate() {
                r[i] = p[0] as f32 / 65535.;
                g[i] = p[1] as f32 / 65535.;
                b[i] = p[2] as f32 / 65535.;
            }
        }
    }
    Some(out)
}

fn inv_wb(wb: [f32; 3]) -> [f32; 3] {
    [
        if wb[0].is_finite() && wb[0] > 0. {
            1. / wb[0]
        } else {
            1.
        },
        if wb[1].is_finite() && wb[1] > 0. {
            1. / wb[1]
        } else {
            1.
        },
        if wb[2].is_finite() && wb[2] > 0. {
            1. / wb[2]
        } else {
            1.
        },
    ]
}

fn camera_gain(means: &[f32]) -> f32 {
    if means.is_empty() {
        return 1.;
    }
    // Every pixel counts: a fixed stride lands on the same columns in each row
    // whenever it divides the frame's width, and measures those columns alone.
    let mut all = means.to_vec();
    let idx = ((all.len() - 1) as u64 * 995 / 1000) as usize;
    let p995 = *all.select_nth_unstable_by(idx, f32::total_cmp).1;
    if p995 > 1e-6 { CAMERA_LEVEL / p995 } else { 1. }
}

/// Intensity of a camera-digitized negative from linear camera RGB (`pixels`) and
/// the camera's white balance multipliers (`wb`, divided out before averaging).
/// Scales the whole frame by one gain so the 99.5th percentile lands at
/// [`CAMERA_LEVEL`], clamped to `0..=1`, returning `(intensity, gain)`.
pub fn from_camera_rgb(pixels: &[[f32; 3]], wb: [f32; 3]) -> (Vec<f32>, f32) {
    let inv = inv_wb(wb);
    let raw: Vec<f32> = pixels
        .iter()
        .map(|p| {
            let r = (p[0] * inv[0]).max(0.);
            let g = (p[1] * inv[1]).max(0.);
            let b = (p[2] * inv[2]).max(0.);
            let mean = (r + g + b) / 3.;
            if mean.is_finite() { mean } else { 0. }
        })
        .collect();
    let gain = camera_gain(&raw);
    let scaled = raw.into_iter().map(|v| (v * gain).clamp(0., 1.)).collect();
    (scaled, gain)
}

/// Planar 3-channel RGB (`[3, H, W]`) and 1-channel intensity (`[H, W]`) of a
/// camera-digitized negative from linear camera RGB (`pixels`) and white balance
/// multipliers (`wb`, divided out before scaling). Scales all three channels by
/// the same frame-wide gain so the channel mean's 99.5th percentile lands at
/// [`CAMERA_LEVEL`], preserving relative log-chroma ratios.
pub fn rgb_from_camera_rgb(pixels: &[[f32; 3]], wb: [f32; 3]) -> (Vec<f32>, Vec<f32>, f32) {
    let inv = inv_wb(wb);
    let n = pixels.len();
    let means: Vec<f32> = pixels
        .iter()
        .map(|p| {
            let r = (p[0] * inv[0]).max(0.);
            let g = (p[1] * inv[1]).max(0.);
            let b = (p[2] * inv[2]).max(0.);
            let mean = (r + g + b) / 3.;
            if mean.is_finite() { mean } else { 0. }
        })
        .collect();
    let gain = camera_gain(&means);
    let intensity: Vec<f32> = means
        .into_iter()
        .map(|v| (v * gain).clamp(0., 1.))
        .collect();
    let mut rgb = vec![0f32; n * 3];
    let (rp, gb) = rgb.split_at_mut(n);
    let (gp, bp) = gb.split_at_mut(n);
    for (i, p) in pixels.iter().enumerate() {
        let r = p[0] * inv[0] * gain;
        let g = p[1] * inv[1] * gain;
        let b = p[2] * inv[2] * gain;
        rp[i] = if r.is_finite() { r.clamp(0., 1.) } else { 0. };
        gp[i] = if g.is_finite() { g.clamp(0., 1.) } else { 0. };
        bp[i] = if b.is_finite() { b.clamp(0., 1.) } else { 0. };
    }
    (rgb, intensity, gain)
}

/// Intensity of generic linear RGB pixels (mean of channels, clamped to `0..=1`).
pub fn from_linear_rgb(pixels: &[[f32; 3]]) -> Vec<f32> {
    pixels
        .iter()
        .map(|p| {
            let mean = (p[0] + p[1] + p[2]) / 3.;
            if mean.is_finite() {
                mean.clamp(0., 1.)
            } else {
                0.
            }
        })
        .collect()
}

/// Planar 3-channel RGB (`[3, H, W]`) of generic linear RGB pixels, clamped to `0..=1`.
pub fn rgb_from_linear_rgb(pixels: &[[f32; 3]]) -> Vec<f32> {
    let n = pixels.len();
    let mut rgb = vec![0f32; n * 3];
    let (rp, gb) = rgb.split_at_mut(n);
    let (gp, bp) = gb.split_at_mut(n);
    for (i, p) in pixels.iter().enumerate() {
        rp[i] = if p[0].is_finite() {
            p[0].clamp(0., 1.)
        } else {
            0.
        };
        gp[i] = if p[1].is_finite() {
            p[1].clamp(0., 1.)
        } else {
            0.
        };
        bp[i] = if p[2].is_finite() {
            p[2].clamp(0., 1.)
        } else {
            0.
        };
    }
    rgb
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_is_the_mean_and_grey_the_value() {
        let rgb = from_samples(&[0, 65535, 32768, 65535, 65535, 65535], 3).unwrap();
        assert_eq!(rgb.len(), 2);
        assert!((rgb[0] - (65535. + 32768.) / (3. * 65535.)).abs() < 1e-7);
        assert_eq!(rgb[1], 1.);
        assert_eq!(from_samples(&[0, 65535], 1).unwrap(), [0., 1.]);
        assert!(from_samples(&[1, 2, 3, 4], 3).is_none());
        assert!(from_samples(&[1, 2, 3, 4], 4).is_none());
    }

    #[test]
    fn camera_rgb_scales_high_percentile_to_camera_level() {
        let pixels = vec![[0.2, 0.4, 0.2]; 1000];
        let (out, gain) = from_camera_rgb(&pixels, [1., 2., 1.]);
        assert!((gain - CAMERA_LEVEL / 0.2).abs() < 1e-4, "{gain}");
        assert!((out[0] - CAMERA_LEVEL).abs() < 1e-5, "{}", out[0]);
    }

    #[test]
    fn camera_gain_measures_every_column() {
        // 1000 × 400: a stride of 2 (400 000 / 200 000) would read the dark even
        // columns only and scale them to `CAMERA_LEVEL`, clipping the bright ones.
        let pixels: Vec<[f32; 3]> = (0..400_000)
            .map(|i| {
                if i % 1000 % 2 == 0 {
                    [0.1; 3]
                } else {
                    [0.5; 3]
                }
            })
            .collect();
        let (out, gain) = from_camera_rgb(&pixels, [1.; 3]);
        assert!((gain - CAMERA_LEVEL / 0.5).abs() < 1e-4, "{gain}");
        assert!((out[1] - CAMERA_LEVEL).abs() < 1e-5, "{}", out[1]);
        let (_, _, rgb_gain) = rgb_from_camera_rgb(&pixels, [1.; 3]);
        assert_eq!(rgb_gain, gain);
    }

    #[test]
    fn planar_rgb_splits_channels_and_replicates_grey() {
        let rgb = rgb_from_samples(&[0, 65535, 32768, 65535, 0, 65535], 3).unwrap();
        assert_eq!(rgb.len(), 6);
        assert_eq!(rgb[0], 0.);
        assert_eq!(rgb[1], 1.);
        assert_eq!(rgb[2], 1.);
        assert_eq!(rgb[3], 0.);
        assert!((rgb[4] - 32768. / 65535.).abs() < 1e-7);
        assert_eq!(rgb[5], 1.);
        assert_eq!(
            rgb_from_samples(&[0, 65535], 1).unwrap(),
            [0., 1., 0., 1., 0., 1.]
        );
        assert!(rgb_from_samples(&[1, 2, 3, 4], 3).is_none());
        assert!(rgb_from_samples(&[1, 2, 3, 4], 4).is_none());
    }

    #[test]
    fn camera_rgb_planar_preserves_channel_ratios_and_matches_intensity() {
        let pixels = vec![[0.3, 0.4, 0.1]; 1000];
        let (rgb, intensity, gain) = rgb_from_camera_rgb(&pixels, [1., 2., 1.]);
        let (expected_i, expected_gain) = from_camera_rgb(&pixels, [1., 2., 1.]);
        assert_eq!(gain, expected_gain);
        assert_eq!(intensity, expected_i);
        // Raw wb-divided channels are [0.3, 0.2, 0.1], mean = 0.2 -> gain = 0.85 / 0.2 = 4.25.
        assert!((rgb[0] - 1.0).abs() < 1e-6); // 0.3 * 4.25 clamped to 1.0
        assert!((rgb[1000] - CAMERA_LEVEL).abs() < 1e-5); // 0.2 * 4.25 = 0.85
        assert!((rgb[2000] - 0.425).abs() < 1e-5); // 0.1 * 4.25 = 0.425
    }

    #[test]
    fn linear_rgb_planar_clamps_and_replaces_non_finite() {
        let rgb = rgb_from_linear_rgb(&[[0.2, 1.5, -0.1], [f32::NAN, 0.5, f32::INFINITY]]);
        assert_eq!(rgb, [0.2, 0.0, 1.0, 0.5, 0.0, 0.0]);
    }
}
