//! Linear transmission intensity, the dust model's one input channel:
//! - For a SilverFast scanner file ([`from_samples`]): exact `(r + g + b) / (3 × 65535)`
//!   for RGB or `v / 65535` for grayscale, with no per-tile or per-frame levels.
//! - For a camera-digitized negative RAW ([`from_camera_rgb`]): white-balance-divided
//!   linear RGB scaled by one frame-wide gain so its 99.5th percentile lands at
//!   [`CAMERA_LEVEL`] (`0.85`), matching the camera-negative evaluation path.
//! - For any other linear RGB buffer ([`from_linear_rgb`]): arithmetic mean of the
//!   three channels clamped to `0..=1`.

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

/// Intensity of a camera-digitized negative from linear camera RGB (`pixels`) and
/// the camera's white balance multipliers (`wb`, divided out before averaging).
/// Scales the whole frame by one gain so the 99.5th percentile lands at
/// [`CAMERA_LEVEL`], clamped to `0..=1`, returning `(intensity, gain)`.
pub fn from_camera_rgb(pixels: &[[f32; 3]], wb: [f32; 3]) -> (Vec<f32>, f32) {
    let inv = [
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
    ];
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
    if raw.is_empty() {
        return (raw, 1.);
    }
    let step = (raw.len() / 200_000).max(1);
    let mut sample: Vec<f32> = raw.iter().step_by(step).copied().collect();
    let idx = (sample.len().saturating_sub(1)) * 995 / 1000;
    let p995 = *sample.select_nth_unstable_by(idx, f32::total_cmp).1;
    let gain = if p995 > 1e-6 { CAMERA_LEVEL / p995 } else { 1. };
    let scaled = raw.into_iter().map(|v| (v * gain).clamp(0., 1.)).collect();
    (scaled, gain)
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
}
