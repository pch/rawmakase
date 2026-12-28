//! Manual luminance noise reduction on the full camera image, before the preview
//! pyramid and tone stage. A square-root luminance pyramid separates grain from
//! multi-pixel blotches. Each band's smooth blocks estimate its noise; soft
//! thresholding retains detail above that noise. This is not Adobe's algorithm.
//!
//! The bands are the photo's: a reduced decode ([`CameraImage::photo_scale`]) is
//! filtered with the settings of the photo's bands its own bands show, and fades out
//! where the photo stops.
use super::{
    color_noise::{Mask, Measurable},
    laplacian::{Plane, filtered_share, mirror, partial_gain, photo_level_offset},
};
use crate::camera_data::CameraImage;
use anyhow::Result;
use rawmakase_cancel::Cancel;
use rayon::prelude::*;

pub(crate) const LEVELS: usize = 5;

const BLACK: f32 = 1e-5;

/// Per-band flat-noise suppression strengths at Amount 25 and Amount 100 (finest
/// first), fitted to Camera Raw 19.0.1 across ISO 500–32,000 synthetic noise charts.
/// Suppression increases piecewise linearly with a kink at Amount 25.
const STRENGTH_25: [f32; LEVELS] = [0.49, 0.39, 0.29, 0.23, 0.16];
const STRENGTH_100: [f32; LEVELS] = [0.99, 0.97, 0.94, 0.89, 0.72];
/// Multiplier on each band's suppression strength at Contrast 100 (interpolated as
/// `CONTRAST_100[l].powf(contrast.powf(CONTRAST_POWER))`): Contrast restores coarser
/// luminance variation without altering the finest grain suppression.
const CONTRAST_100: [f32; LEVELS] = [0.97, 0.62, 0.20, 0.03, 0.01];
const CONTRAST_POWER: f32 = 0.68;
/// Base edge-protection threshold (in multiples of each band's measured noise) at
/// Detail 50, evaluated against `max(ISO_WEIGHT * iso_5x5, dir_5tap)`. Kept well
/// above Gaussian noise so flat areas attenuate uniformly without heavy-tailed
/// outlier specks while oriented edges and coherent texture stay crisp.
const DETAIL_BASE: [f32; LEVELS] = [3.5, 2.8, 2.5, 2.4, 2.4];
/// Geometric multipliers on [`DETAIL_BASE`] at Detail 0 (smoother) and Detail 100
/// (sharper texture preservation).
const DETAIL_HIGH: f32 = 2.4;
const DETAIL_LOW: f32 = 0.53;
/// Weight on the 5×5 isotropic energy when combined with the 4-direction 5-tap
/// coherent signed-average energy.
const ISO_WEIGHT: f32 = 0.7;

fn at_level(table: &[f32; LEVELS], photo_level: f32) -> f32 {
    let level = photo_level.clamp(0., (LEVELS - 1) as f32);
    let i = level as usize;
    let f = level - i as f32;
    if f == 0. {
        return table[i];
    }
    table[i] + (table[i + 1] - table[i]) * f
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LuminanceDenoise {
    amount: f32,
    detail: f32,
    contrast: f32,
}
impl LuminanceDenoise {
    pub(crate) fn new(amount: f32, detail: f32, contrast: f32) -> Option<Self> {
        (amount > 0.).then_some(Self {
            amount,
            detail,
            contrast,
        })
    }

    pub(crate) fn apply(&self, im: &CameraImage, cancel: Cancel<'_>) -> Result<CameraImage> {
        check(cancel)?;
        let plane = Plane {
            w: im.width as usize,
            h: im.height as usize,
            data: im.pixels.par_iter().map(|p| luma(*p)).collect(),
        };
        let offset = photo_level_offset(im);
        let filtered = self.filter(
            &plane,
            0,
            offset,
            None,
            white_threshold(im.metadata.wb),
            Measurable::Photo(im, None),
            cancel,
        )?;
        let mut out = im.clone();
        out.recovered = Default::default();
        out.pixels
            .par_chunks_mut(1024)
            .enumerate()
            .for_each(|(chunk, pixels)| {
                if cancel.is_cancelled() {
                    return;
                }
                for (j, p) in pixels.iter_mut().enumerate() {
                    let i = chunk * 1024 + j;
                    let delta = filtered.data[i] - plane.data[i];
                    // Preserve square-root chroma, as the color denoiser preserves this
                    // luminance. Clip signed below-black noise with `clip_at_black`
                    // rather than per-channel clamping so Luminance NR at Color NR 0
                    // does not reintroduce the #802 magenta shadow cast.
                    if delta != 0. {
                        *p = crate::develop::color_noise::clip_at_black(*p)
                            .map(|v| (v.max(0.).sqrt() + delta).max(0.).powi(2));
                    }
                }
            });
        check(cancel)?;
        Ok(out)
    }

    /// Flat-noise suppression strength for band `photo_level` (`0..=1`), fitted to
    /// Camera Raw 19.0.1's piecewise-linear Amount curve and coarser-band Contrast
    /// restoration.
    pub(crate) fn strength_at(&self, photo_level: f32) -> f32 {
        let a = self.amount.clamp(0., 1.);
        let s25 = at_level(&STRENGTH_25, photo_level);
        let s100 = at_level(&STRENGTH_100, photo_level);
        let base = if a <= 0.25 {
            s25 * (a / 0.25)
        } else {
            s25 + (s100 - s25) * ((a - 0.25) / 0.75)
        };
        let contrast = at_level(&CONTRAST_100, photo_level)
            .powf(self.contrast.clamp(0., 1.).powf(CONTRAST_POWER));
        (base * contrast).clamp(0., 1.)
    }

    /// Edge-protection threshold for band `photo_level` given its measured `noise`.
    /// Independent of Amount and Contrast so flat areas keep uniform Gaussian grain
    /// while Detail moves the boundary between preserved structure and smoothed noise.
    pub(crate) fn threshold_at(&self, photo_level: f32, noise: f32) -> f32 {
        let d = self.detail.clamp(0., 1.);
        let detail_mult = if d <= 0.5 {
            DETAIL_HIGH.powf(1. - 2. * d)
        } else {
            DETAIL_LOW.powf(2. * d - 1.)
        };
        noise * at_level(&DETAIL_BASE, photo_level) * detail_mult
    }

    /// Filters the current band and recurses to the coarser ones. The finest band
    /// has no finer estimate, so it may fall back to the luminance-only white gate.
    #[allow(clippy::too_many_arguments)]
    fn filter(
        &self,
        plane: &Plane,
        level: usize,
        offset: f32,
        finer_noise: Option<f32>,
        white: f32,
        measurable: Measurable<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Plane> {
        check(cancel)?;
        // The photo's band this one shows. A band that straddles the start of the
        // photo's unfiltered residual is filtered with the last band's settings, in
        // proportion to its part before the residual; one that starts at the
        // residual, or past it, is left alone, as the photo leaves it.
        let photo_level = level as f32 + offset;
        let share = filtered_share(photo_level, LEVELS);
        if share <= 0. || plane.w < 4 || plane.h < 4 {
            return Ok(Plane {
                w: plane.w,
                h: plane.h,
                data: plane.data.clone(),
            });
        }
        let coarse = down(plane, cancel)?;
        let mut band = up(&coarse, plane.w, plane.h, cancel)?;
        band.data
            .par_iter_mut()
            .zip(&plane.data)
            .for_each(|(b, p)| *b = p - *b);
        let measurable = measurable.mask();
        let mut measured = band_noise(plane, &band, Some(&measurable), white, cancel)?;
        if finer_noise.is_none() && measured.is_none() {
            measured = band_noise(plane, &band, None, white, cancel)?;
        }
        let noise = chain_level_noise(measured, finer_noise);
        let next_level = level + 1;
        let coarse = if filtered_share(next_level as f32 + offset, LEVELS) > 0.
            && coarse.w >= 4
            && coarse.h >= 4
        {
            let next_mask = measurable.down();
            drop(measurable);
            self.filter(
                &coarse,
                next_level,
                offset,
                Some(noise),
                white,
                Measurable::Level(next_mask),
                cancel,
            )?
        } else {
            drop(measurable);
            coarse
        };
        let mut out = up(&coarse, plane.w, plane.h, cancel)?;
        let threshold = self.threshold_at(photo_level, noise);
        let strength = self.strength_at(photo_level);
        let w = plane.w;
        let h = plane.h;
        out.data
            .par_chunks_mut(1024)
            .enumerate()
            .for_each(|(chunk, pixels)| {
                if cancel.is_cancelled() {
                    return;
                }
                for (j, p) in pixels.iter_mut().enumerate() {
                    let i = chunk * 1024 + j;
                    let d = band.data[i];
                    // Judge coherent structure by combining isotropic 5×5 energy (for
                    // 2D texture) with the strongest 4-direction 5-tap signed average
                    // (for 1D edges and gratings, where isotropic boxes dilute edge
                    // energy by ~2.5× while random noise averages down ~5× along a line).
                    let (x, y) = (i % w, i / w);
                    let mut iso = 0.;
                    let (mh, mv, md1, md2);
                    if x >= 2 && x + 2 < w && y >= 2 && y + 2 < h {
                        for dy in 0..5 {
                            let row = &band.data[(y + dy - 2) * w + (x - 2)..][..5];
                            for &v in row {
                                iso += v * v;
                            }
                        }
                        let r0 = (y - 2) * w;
                        let r1 = (y - 1) * w;
                        let r2 = y * w;
                        let r3 = (y + 1) * w;
                        let r4 = (y + 2) * w;
                        mh = (band.data[r2 + x - 2]
                            + band.data[r2 + x - 1]
                            + d
                            + band.data[r2 + x + 1]
                            + band.data[r2 + x + 2])
                            * 0.2;
                        mv = (band.data[r0 + x]
                            + band.data[r1 + x]
                            + d
                            + band.data[r3 + x]
                            + band.data[r4 + x])
                            * 0.2;
                        md1 = (band.data[r0 + x - 2]
                            + band.data[r1 + x - 1]
                            + d
                            + band.data[r3 + x + 1]
                            + band.data[r4 + x + 2])
                            * 0.2;
                        md2 = (band.data[r0 + x + 2]
                            + band.data[r1 + x + 1]
                            + d
                            + band.data[r3 + x - 1]
                            + band.data[r4 + x - 2])
                            * 0.2;
                    } else {
                        let (ix, iy) = (x as isize, y as isize);
                        let at = |dx: isize, dy: isize| {
                            band.data[mirror(iy + dy, h) * w + mirror(ix + dx, w)]
                        };
                        for dy in -2..=2 {
                            let r = mirror(iy + dy, h) * w;
                            for dx in -2..=2 {
                                let v = band.data[r + mirror(ix + dx, w)];
                                iso += v * v;
                            }
                        }
                        mh = (at(-2, 0) + at(-1, 0) + d + at(1, 0) + at(2, 0)) * 0.2;
                        mv = (at(0, -2) + at(0, -1) + d + at(0, 1) + at(0, 2)) * 0.2;
                        md1 = (at(-2, -2) + at(-1, -1) + d + at(1, 1) + at(2, 2)) * 0.2;
                        md2 = (at(2, -2) + at(1, -1) + d + at(-1, 1) + at(-2, 2)) * 0.2;
                    }
                    iso /= 25.;
                    let dir = (mh * mh).max(mv * mv).max(md1 * md1).max(md2 * md2);
                    let energy = (ISO_WEIGHT * iso).max(dir);
                    let g_edge = if threshold <= 0. {
                        1.
                    } else {
                        let ratio = (threshold * threshold) / energy.max(1e-20);
                        if ratio > 1e12 {
                            0.
                        } else {
                            1. / (1. + ratio * ratio * ratio)
                        }
                    };
                    let gain = 1. - strength * (1. - g_edge);
                    *p += d * partial_gain(gain, share);
                }
            });
        check(cancel)?;
        Ok(out)
    }
}

fn luma(p: [f32; 3]) -> f32 {
    let [r, g, b] = crate::develop::color_noise::clip_at_black(p).map(|v| v.max(0.).sqrt());
    (r + 2. * g + b) * 0.25
}
/// Near-clipped square-root luminance used when the finest band has too few
/// blocks free of clipped camera channels.
pub(crate) fn white_threshold(wb: [f32; 3]) -> f32 {
    luma(wb.map(|v| v.max(0.001))) * 0.97
}

fn check(cancel: Cancel<'_>) -> Result<()> {
    cancel.check("Render superseded")?;
    Ok(())
}
/// `plane` blurred and halved; an error once `cancel` is set.
fn down(plane: &Plane, cancel: Cancel<'_>) -> Result<Plane> {
    check(cancel)?;
    let out = plane.down(cancel);
    check(cancel)?;
    Ok(out)
}
/// `plane` doubled to `w` × `h` and blurred; an error once `cancel` is set.
fn up(plane: &Plane, w: usize, h: usize, cancel: Cancel<'_>) -> Result<Plane> {
    check(cancel)?;
    let out = plane.up(w, h, cancel);
    check(cancel)?;
    Ok(out)
}

/// The tenth percentile of 8×8 block RMS energies rejects most scene structure.
/// Fewer than sixteen measurable blocks fall back to the finer level's estimate.
/// A scene without smooth regions can still overestimate noise; Detail protects
/// structure but this estimator is not a substitute for a calibrated noise profile.
fn band_noise(
    plane: &Plane,
    band: &Plane,
    measurable: Option<&Mask>,
    white: f32,
    cancel: Cancel<'_>,
) -> Result<Option<f32>> {
    let (bw, bh) = (band.w / 8, band.h / 8);
    let blocks: Vec<(f32, bool)> = (0..bw * bh)
        .into_par_iter()
        .filter_map(|i| {
            if cancel.is_cancelled() {
                return None;
            }
            let (x, y) = (i % bw * 8, i / bw * 8);
            let mut energy = 0.;
            let mut valid = 0;
            for yy in y..y + 8 {
                for xx in x..x + 8 {
                    let i = yy * band.w + xx;
                    let lum = plane.data[i];
                    if measurable.map_or(lum >= white, |mask| mask.data[i] < 0.) {
                        return None;
                    }
                    valid += usize::from(lum > BLACK);
                    energy += band.data[i].powi(2);
                }
            }
            (valid >= 8).then_some((energy / 64., valid == 64))
        })
        .collect();
    check(cancel)?;
    Ok(band_noise_from_blocks(&blocks))
}

/// Chains a band's measured `noise` with `finer_noise`, clamping coarser bands to the
/// finer band's estimate and falling back to 0.6× when unmeasurable.
pub(crate) fn chain_level_noise(measured: Option<f32>, finer_noise: Option<f32>) -> f32 {
    match finer_noise {
        Some(finer) => measured.map_or(finer * 0.6, |n| n.min(finer)),
        None => measured.unwrap_or(0.),
    }
}

/// Tenth-percentile RMS noise from valid 8×8 block `(energy, all_above_black)` pairs.
/// Prefers blocks completely free of black-clipped pixels so high-ISO shadows clipped
/// at black do not bias the noise estimate low; falls back to all valid blocks when
/// fewer than sixteen black-free blocks exist.
pub(crate) fn band_noise_from_blocks(blocks: &[(f32, bool)]) -> Option<f32> {
    let mut energies: Vec<f32> = blocks
        .iter()
        .filter(|(_, clean)| *clean)
        .map(|(e, _)| *e)
        .collect();
    if energies.len() < 16 {
        energies = blocks.iter().map(|(e, _)| *e).collect();
    }
    if energies.len() < 16 {
        return None;
    }
    let k = energies.len() / 10;
    let (_, e, _) = energies.select_nth_unstable_by(k, f32::total_cmp);
    Some(e.sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> [f32; 3]) -> CameraImage {
        CameraImage {
            width: w,
            height: h,
            pixels: (0..w * h).map(|i| f(i % w, i / w)).collect(),
            metadata: crate::camera_data::Metadata {
                wb: [1.; 3],
                ..Default::default()
            },
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }
    }
    fn hash(x: u32, y: u32) -> f32 {
        let mut v = x.wrapping_mul(0x9e3779b9) ^ y.wrapping_mul(0x85ebca6b);
        v ^= v >> 15;
        v = v.wrapping_mul(0x2c1b3c6d);
        v ^= v >> 12;
        v as f32 / u32::MAX as f32 - 0.5
    }
    fn energy(im: &CameraImage, base: f32) -> f32 {
        im.pixels
            .iter()
            .map(|p| (luma(*p) - base).powi(2))
            .sum::<f32>()
            / im.pixels.len() as f32
    }
    #[test]
    fn flat_colors_black_and_small_odd_images_remain_finite() {
        let cancel = AtomicBool::new(false);
        assert!(LuminanceDenoise::new(0., 0.5, 0.).is_none());
        for (w, h) in [(1, 1), (3, 5), (67, 65)] {
            for color in [[0.; 3], [0.01, 0.04, 0.02], [1.; 3]] {
                let im = image(w, h, |_, _| color);
                let out = LuminanceDenoise::new(1., 0.5, 0.)
                    .unwrap()
                    .apply(&im, Cancel::new(&cancel))
                    .unwrap();
                for p in out.pixels {
                    for (v, expected) in p.into_iter().zip(color) {
                        assert!(
                            v.is_finite() && (v - expected).abs() < 1e-6,
                            "{v} != {expected}"
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn strength_and_detail_follow_noise_across_brightness_and_amplitude() {
        let cancel = AtomicBool::new(false);
        for base in [0.1, 0.4, 0.7] {
            for amplitude in [0.002, 0.02, 0.06] {
                let im = image(128, 128, |x, y| {
                    [(base + amplitude * hash(x, y)).powi(2); 3]
                });
                let run = |amount, detail| {
                    let out = LuminanceDenoise::new(amount, detail, 0.)
                        .unwrap()
                        .apply(&im, Cancel::new(&cancel))
                        .unwrap();
                    energy(&out, base)
                };
                let original = energy(&im, base);
                let half = run(0.5, 0.5);
                let full = run(1., 0.5);
                assert!(half < original * 0.4, "retained {}", half / original);
                assert!(full < half);
                assert!(run(0.5, 1.) > half);
                assert!(run(0.5, 0.) < half);
            }
        }
    }

    #[test]
    fn individual_clipped_channels_do_not_hide_luminance_noise() {
        let im = image(256, 128, |x, y| {
            if x < 128 {
                [(0.4 + 0.06 * hash(x, y)).powi(2); 3]
            } else {
                // A clipped color can have moderate luminance, even when its
                // flat region contains no valid measurement of capture noise.
                [1., 0.07, 0.06]
            }
        });
        let out = LuminanceDenoise::new(0.5, 0.5, 0.)
            .unwrap()
            .apply(&im, Cancel::NEVER)
            .unwrap();
        let noise = |im: &CameraImage| {
            im.pixels
                .as_chunks::<256>()
                .0
                .iter()
                .flat_map(|row| &row[16..96])
                .map(|&p| (luma(p) - 0.4).powi(2))
                .sum::<f32>()
        };
        let retained = noise(&out) / noise(&im);
        assert!(retained < 0.4, "retained {retained}");
    }

    #[test]
    fn luminance_noise_is_measurable_with_zero_or_clipped_channels() {
        for red in [0., 1.] {
            let im = image(128, 128, |x, y| {
                [red, (0.4 + 0.06 * hash(x, y)).powi(2), 0.]
            });
            let out = LuminanceDenoise::new(0.5, 0.5, 0.)
                .unwrap()
                .apply(&im, Cancel::NEVER)
                .unwrap();
            let base = luma([red, 0.16, 0.]);
            let retained = energy(&out, base) / energy(&im, base);
            assert!(retained < 0.5, "red {red}: retained {retained}");
        }
    }

    #[test]
    fn noisy_edges_and_color_differences_survive() {
        let im = image(256, 128, |x, y| {
            let y = if x < 128 { 0.25 } else { 0.65 } + 0.025 * hash(x, y);
            [(y + 0.04).powi(2), y * y, (y - 0.04).powi(2)]
        });
        let out = LuminanceDenoise::new(0.5, 0.5, 0.)
            .unwrap()
            .apply(&im, Cancel::NEVER)
            .unwrap();
        for row in 16..112 {
            let a = luma(out.pixels[row * 256 + 127]);
            let b = luma(out.pixels[row * 256 + 128]);
            assert!(b - a > 0.35, "edge lost: {a} {b}");
        }
        for p in out.pixels {
            let [r, g, b] = p.map(f32::sqrt);
            assert!((r - g - 0.04).abs() < 1e-6 && (g - b - 0.04).abs() < 1e-6);
        }
    }
    /// A coefficient-only threshold can turn ordinary grain into sparse specks.
    /// On approximately Gaussian capture noise, the residual must not acquire a
    /// very heavy tail (Gaussian kurtosis is 3).
    #[test]
    fn smoothing_does_not_leave_sparse_noise_outliers() {
        let im = image(128, 128, |x, y| {
            let noise: f32 = (0..6).map(|k| hash(x + 131 * k, y + 73 * k)).sum();
            [(0.4 + 0.02 * noise).powi(2); 3]
        });
        let out = LuminanceDenoise::new(0.5, 0.5, 0.)
            .unwrap()
            .apply(&im, Cancel::NEVER)
            .unwrap();
        let values: Vec<f32> = out.pixels.iter().map(|p| luma(*p)).collect();
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32;
        let fourth = values.iter().map(|v| (v - mean).powi(4)).sum::<f32>() / values.len() as f32;
        let kurtosis = fourth / variance.powi(2);
        assert!(
            kurtosis < 8.,
            "residual became sparse specks: kurtosis {kurtosis}"
        );
    }

    #[test]
    fn cancellation_does_not_publish_partial_pixels() {
        let im = image(65, 67, |x, y| [0.1 + 0.01 * hash(x, y); 3]);
        let cancel = AtomicBool::new(true);
        let d = LuminanceDenoise::new(0.5, 0.5, 0.).unwrap();
        assert!(d.apply(&im, Cancel::new(&cancel)).is_err());
        cancel.store(false, Ordering::Relaxed);
        assert!(d.apply(&im, Cancel::new(&cancel)).is_ok());
    }

    #[test]
    fn signed_high_iso_shadows_do_not_turn_magenta() {
        // High-ISO grey patch with white-balanced noise (R ×2, B ×1.5) reaching
        // below black, processed with Luminance NR alone (Color NR = 0).
        let im = image(128, 128, |x, y| {
            let g = |salt: u32| {
                let mut sum = 0f32;
                for k in 0..6u32 {
                    sum += hash(x + 131 * k + salt, y + 73 * k + 17 * salt);
                }
                sum * 0.5
            };
            [
                0.0025 + 0.02 * 2.0 * g(1),
                0.0025 + 0.02 * g(2),
                0.0025 + 0.02 * 1.5 * g(3),
            ]
        });
        let out = LuminanceDenoise::new(0.5, 0.5, 0.)
            .unwrap()
            .apply(&im, Cancel::NEVER)
            .unwrap();
        let (mut pulled, mut per_channel) = ([0f64; 3], [0f64; 3]);
        for (o, raw) in out.pixels.iter().zip(&im.pixels) {
            for c in 0..3 {
                pulled[c] += f64::from(o[c].max(0.).sqrt());
                per_channel[c] += f64::from(raw[c].max(0.).sqrt());
            }
        }
        let ratio = |s: [f64; 3]| [(s[0] / s[1]).powi(2), (s[2] / s[1]).powi(2)];
        let [r_out, b_out] = ratio(pulled);
        let [r_clip, b_clip] = ratio(per_channel);
        assert!(
            r_out < r_clip - 0.1 && b_out < b_clip - 0.1,
            "luminance NR cast=({r_out:.3}, {b_out:.3}) vs per-channel=({r_clip:.3}, {b_clip:.3})"
        );

        let mut pre_clipped = im.clone();
        pre_clipped.pixels = im
            .pixels
            .iter()
            .map(|p| crate::develop::color_noise::clip_at_black(*p))
            .collect();
        let expected = LuminanceDenoise::new(0.5, 0.5, 0.)
            .unwrap()
            .apply(&pre_clipped, Cancel::NEVER)
            .unwrap();
        assert_eq!(out.pixels, expected.pixels);
    }

    #[test]
    fn moderate_amount_suppresses_noise_and_keeps_gaussian_tail() {
        let im = image(128, 128, |x, y| {
            let noise: f32 = (0..6).map(|k| hash(x + 131 * k, y + 73 * k)).sum();
            [(0.4 + 0.025 * noise).powi(2); 3]
        });
        let base_energy = energy(&im, 0.4);
        for (amount, max_retained) in [(0.25, 0.50), (0.40, 0.35), (0.75, 0.12)] {
            let out = LuminanceDenoise::new(amount, 0.5, 0.)
                .unwrap()
                .apply(&im, Cancel::NEVER)
                .unwrap();
            let retained = energy(&out, 0.4) / base_energy;
            assert!(
                retained < max_retained,
                "amount {amount}: retained energy {retained:.3} >= {max_retained}"
            );
            let values: Vec<f32> = out.pixels.iter().map(|p| luma(*p)).collect();
            let mean = values.iter().sum::<f32>() / values.len() as f32;
            let variance =
                values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32;
            let fourth =
                values.iter().map(|v| (v - mean).powi(4)).sum::<f32>() / values.len() as f32;
            let kurtosis = fourth / variance.powi(2);
            assert!(
                kurtosis < 5.,
                "amount {amount}: heavy-tailed speckliness, kurtosis {kurtosis:.2}"
            );
        }
    }

    #[test]
    fn black_clipped_shadow_blocks_do_not_bias_noise_estimate_low() {
        // 32 clean blocks with RMS noise 0.05 (energy 0.0025) plus 100 partially-black
        // shadow blocks with artificially tiny energy (1e-6). Clean blocks must win.
        let mut blocks = vec![(0.0025, true); 32];
        blocks.extend(std::iter::repeat_n((1e-6, false), 100));
        let est = band_noise_from_blocks(&blocks).unwrap();
        assert!((est - 0.05).abs() < 1e-6, "clean blocks ignored: {est}");

        // With fewer than 16 clean blocks, fall back to all valid blocks.
        let mut sparse = vec![(0.0025, true); 8];
        sparse.extend(std::iter::repeat_n((0.0004, false), 20));
        let fallback = band_noise_from_blocks(&sparse).unwrap();
        assert!(
            (fallback - 0.02).abs() < 1e-6,
            "fallback estimate wrong: {fallback}"
        );
    }

    #[test]
    fn contrast_restores_coarser_bands_while_keeping_fine_grain_suppressed() {
        let low_c = LuminanceDenoise::new(0.5, 0.5, 0.).unwrap();
        let high_c = LuminanceDenoise::new(0.5, 0.5, 1.).unwrap();
        assert!(
            high_c.strength_at(0.) > low_c.strength_at(0.) * 0.95,
            "Contrast should leave fine-grain suppression intact"
        );
        assert!(
            high_c.strength_at(3.) < low_c.strength_at(3.) * 0.25
                && high_c.strength_at(4.) < low_c.strength_at(4.) * 0.15,
            "Contrast should reduce coarser-band suppression"
        );
    }

    #[test]
    fn oriented_edges_stay_sharp_while_flat_noise_stays_gaussian() {
        let im = image(256, 128, |x, y| {
            let noise: f32 = (0..6).map(|k| hash(x + 131 * k, y + 73 * k)).sum();
            let base = if x < 160 { 0.30 } else { 0.52 };
            [(base + 0.015 * noise).powi(2); 3]
        });
        let out = LuminanceDenoise::new(0.5, 0.5, 0.)
            .unwrap()
            .apply(&im, Cancel::NEVER)
            .unwrap();
        // Sharp step edge at x = 159 -> 160 keeps > 85% of its contrast.
        let orig_step: f32 = (20..108)
            .map(|y| luma(im.pixels[y * 256 + 160]) - luma(im.pixels[y * 256 + 159]))
            .sum::<f32>()
            / 88.;
        let out_step: f32 = (20..108)
            .map(|y| luma(out.pixels[y * 256 + 160]) - luma(out.pixels[y * 256 + 159]))
            .sum::<f32>()
            / 88.;
        assert!(
            out_step / orig_step > 0.85,
            "edge softened too much: {:.3}",
            out_step / orig_step
        );
        // Flat patch on the left stays smooth and Gaussian.
        let pixels = &out.pixels;
        let flat: Vec<f32> = (16..112)
            .flat_map(|y| (16..128).map(move |x| luma(pixels[y * 256 + x])))
            .collect();
        let mean = flat.iter().sum::<f32>() / flat.len() as f32;
        let var = flat.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / flat.len() as f32;
        let fourth = flat.iter().map(|v| (v - mean).powi(4)).sum::<f32>() / flat.len() as f32;
        let kurtosis = fourth / var.powi(2);
        assert!(
            kurtosis < 4.5,
            "flat patch kurtosis too high: {kurtosis:.2}"
        );
    }
}
