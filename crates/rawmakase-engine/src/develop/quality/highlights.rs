//! Highlight reconstruction: Camera Raw 18.7's rule for bright and clipped
//! samples, measured on flat patches rendered through a linear profile
//! (`docs/rendering-quality.md`, "Partially clipped highlights").
//!
//! In white-balanced camera space every channel is pulled up towards the mean
//! of the other two, never down, by a weight that rises with that channel's own
//! sensor level `s` (its fraction of the sensor's white): `((s - 0.25) / 0.75)^1.8`,
//! so a clipped channel (at the white) becomes the mean of the other two
//! outright, a channel near the white mostly follows them, and a channel in the
//! lower quarter keeps its value. The pulls are solved together: each channel's
//! target is the others' pulled values, anchored at what the sensor recorded.
//! Flat patches at every mix of clipped and unclipped channels under two white
//! balances fit this within 0.005 of the level (RMS per channel over 136 patches).
use super::*;
use rawmakase_cancel::Cancel;

/// The sensor fraction below which a channel is not pulled, and the exponent of
/// the weight's rise from there to the white.
const PULL_FLOOR: f32 = 0.25;
const PULL_POWER: f32 = 1.8;
/// Fixed-point iterations of the three pulls (the weights are at most 1 and the
/// targets are means, so the error shrinks by at least half each round).
const ROUNDS: usize = 8;

/// Camera Raw's reconstruction of one white-balanced pixel: `sensor` is each
/// channel's fraction of the sensor's white (1 and above is clipped).
fn reconstruct(p: [f32; 3], sensor: [f32; 3]) -> [f32; 3] {
    let weight = sensor.map(|s| {
        ((s - PULL_FLOOR) / (1. - PULL_FLOOR))
            .clamp(0., 1.)
            .powf(PULL_POWER)
    });
    let mut x = p;
    for _ in 0..ROUNDS {
        for c in 0..3 {
            let mean = (x[(c + 1) % 3] + x[(c + 2) % 3]) * 0.5;
            x[c] = p[c] + weight[c] * (mean - p[c]).max(0.);
        }
    }
    x
}

/// A consistent saturation plateau above the reference white shows that
/// the sensor recorded extra headroom. The channel ratios at that plateau
/// agree because the samples are already multiplied by white balance.
fn saturation_scale(pixels: &[[f32; 3]], wb: [f32; 3], cancel: Cancel<'_>) -> Option<f32> {
    const BINS: usize = 512;
    let mut histogram = [[0u32; BINS + 1]; 3];
    for (i, p) in pixels.iter().step_by(19).enumerate() {
        if i.is_multiple_of(4096) && cancel.is_cancelled() {
            return None;
        }
        if p.iter().any(|v| !v.is_finite()) {
            continue;
        }
        for c in 0..3 {
            let level = p[c] / wb[c];
            if level > 1. {
                let bin = ((level - 1.) * BINS as f32).round() as usize;
                histogram[c][bin.min(BINS)] += 1;
            }
        }
    }
    let minimum = (pixels.len() / 19_000).max(16) as u32;
    let mut above = histogram.map(|h| h[BINS]);
    for bin in (12..BINS).rev() {
        let agrees = (0..3)
            .filter(|&c| {
                let peak = histogram[c][bin] + histogram[c][bin - 1];
                peak >= minimum && peak >= 2 * above[c]
            })
            .count();
        if agrees >= 2 {
            return Some(1. + (bin as f32 - 0.5) / BINS as f32);
        }
        for c in 0..3 {
            above[c] += histogram[c][bin];
        }
    }
    None
}

fn opposed_mean(p: [f32; 3]) -> [f32; 3] {
    let roots = p.map(|v| v.max(0.).cbrt());
    std::array::from_fn(|c| ((roots[(c + 1) % 3] + roots[(c + 2) % 3]) * 0.5).powi(3))
}

fn fade(value: f32, from: f32, to: f32) -> f32 {
    let t = ((value - from) / (to - from)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// As in darktable's Inpaint Opposed, use the other channels as a guide
/// and estimate one color offset per channel from the edge of saturation.
/// Use a photo-wide estimate so a flat clipped sky does not pick up a
/// different tint as the pixels come into range of a new group of donors.
struct Opposed {
    white: [f32; 3],
    offset: [Option<f32>; 3],
}

impl Opposed {
    fn measure(
        pixels: &[[f32; 3]],
        im: &CameraImage,
        wb: [f32; 3],
        cancel: Cancel<'_>,
    ) -> Option<Self> {
        if im.metadata.is_rendered() || im.metadata.hdr_source.is_some() {
            return None;
        }
        let scale = saturation_scale(pixels, wb, cancel)?;
        let white = wb.map(|v| v * scale);
        let step = (3. * im.photo_scale()).round().max(1.) as usize;
        let width = im.width.max(1) as usize;
        let grid_w = width.div_ceil(step);
        let mask: Vec<u8> = pixels
            .chunks_exact(width)
            .step_by(step)
            .flat_map(|row| row.iter().step_by(step))
            .map(|p| {
                if p.iter().any(|v| !v.is_finite()) {
                    return 0;
                }
                (0..3).fold(0, |bits, c| {
                    bits | (u8::from(p[c] >= white[c] * 0.988) << c)
                })
            })
            .collect();
        let grid_h = mask.len() / grid_w;
        let rows: Vec<_> = (0..grid_h)
            .into_par_iter()
            .map(|y| {
                let (mut sum, mut squares, mut count) = ([0f64; 3], [0f64; 3], [0u32; 3]);
                if cancel.is_cancelled() {
                    return (sum, squares, count);
                }
                let start = y * step * width;
                let row = &pixels[start..start + width];
                for (x, p) in row.iter().step_by(step).enumerate() {
                    if mask[y * grid_w + x] != 0 || p.iter().any(|v| !v.is_finite()) {
                        continue;
                    }
                    let mut near = 0;
                    for yy in y.saturating_sub(1)..=(y + 1).min(grid_h - 1) {
                        for xx in x.saturating_sub(1)..=(x + 1).min(grid_w - 1) {
                            near |= mask[yy * grid_w + xx];
                        }
                    }
                    if near == 0 {
                        continue;
                    }
                    let mean = opposed_mean(*p);
                    for c in 0..3 {
                        if near & (1 << c) != 0 && p[c] > 0.2 * white[c] {
                            let delta = f64::from((p[c] - mean[c]) / white[c]);
                            sum[c] += delta;
                            squares[c] += delta * delta;
                            count[c] += 1;
                        }
                    }
                }
                (sum, squares, count)
            })
            .collect();
        // Keep the floating-point sums reproducible between recovery entry points.
        let (mut sum, mut squares, mut count) = ([0.; 3], [0.; 3], [0; 3]);
        for (row_sum, row_squares, row_count) in rows {
            for c in 0..3 {
                sum[c] += row_sum[c];
                squares[c] += row_squares[c];
                count[c] += row_count[c];
            }
        }
        let offset = std::array::from_fn(|c| {
            if count[c] < 100 {
                return None;
            }
            let mean = sum[c] / f64::from(count[c]);
            let variance = squares[c] / f64::from(count[c]) - mean * mean;
            let value = mean as f32 * white[c];
            (variance.is_finite() && variance <= 0.15f64.powi(2) && value.is_finite())
                .then_some(value)
        });
        offset
            .iter()
            .any(Option::is_some)
            .then_some(Self { white, offset })
    }

    fn recover(&self, p: [f32; 3], wb: [f32; 3], base: [f32; 3]) -> [f32; 3] {
        if p.iter().any(|v| !v.is_finite()) {
            return base;
        }
        let levels: [f32; 3] = std::array::from_fn(|c| p[c] / self.white[c]);
        const BLEND_FLOOR: f32 = 0.925;
        let neutral = fade(levels.into_iter().fold(f32::INFINITY, f32::min), 0.88, 0.99);
        if neutral >= 1. || levels.iter().all(|&level| level <= BLEND_FLOOR) {
            return base;
        }
        // Keep the neutral reconstruction up to the start of the transition.
        // Clamping its inputs there gives a floor that cannot fall along a
        // brightening gradient, while preserving the original sub-clip tones.
        let anchor = std::array::from_fn(|c| p[c].min(BLEND_FLOOR * self.white[c]));
        let floor = reconstruct(anchor, std::array::from_fn(|c| anchor[c] / wb[c]));
        let mean = opposed_mean(p);
        std::array::from_fn(|c| {
            let partial = self.offset[c].map_or(p[c], |offset| {
                p[c] + fade(levels[c], 0.94, 0.99) * (mean[c] + offset - p[c]).max(0.)
            });
            // The partial correction and the neutral fallback both increase as
            // the recorded channels increase. Bound the partial result so
            // fading toward neutral as all channels saturate can only lift it.
            let partial = partial.max(floor[c]).min(base[c]);
            partial + neutral * (base[c] - partial)
        })
    }
}

/// One white-balanced pixel reconstructed, or `None` for a pixel no channel of
/// which is bright enough to be pulled: `wb` are the photo's as-shot multipliers,
/// which give each channel's fraction of the sensor's white.
fn recovered_pixel(p: [f32; 3], wb: [f32; 3], opposed: Option<&Opposed>) -> Option<[f32; 3]> {
    let sensor = std::array::from_fn(|c| p[c] / wb[c]);
    (!sensor.iter().all(|s| *s <= PULL_FLOOR)).then(|| {
        let base = reconstruct(p, sensor);
        opposed.map_or(base, |opposed| opposed.recover(p, wb, base))
    })
}

/// The multipliers [`recovered_pixel`] takes, kept away from zero.
fn sensor_white(im: &CameraImage) -> [f32; 3] {
    im.metadata.wb.map(|v| v.max(0.001))
}

/// Highlight reconstruction in camera space, before color conversion. Stops with an
/// error once `cancel` is set, and only then.
pub fn recover_highlights(im: &CameraImage, cancel: Cancel<'_>) -> Result<CameraImage> {
    check_cancel(cancel)?;
    let mut out = im.clone();
    let wb = sensor_white(im);
    let opposed = Opposed::measure(&out.pixels, im, wb, cancel);
    check_cancel(cancel)?;
    out.pixels
        .par_chunks_mut(im.width.max(1) as usize)
        .for_each(|row| {
            if cancel.is_cancelled() {
                return;
            }
            for p in row {
                if let Some(recovered) = recovered_pixel(*p, wb, opposed.as_ref()) {
                    *p = recovered;
                }
            }
        });
    check_cancel(cancel)?;
    Ok(out)
}

/// [`recover_highlights`] on `pixels`, the pixels of `im`, where they are:
/// both paths measure the same offset before changing any pixels. Returns which
/// pixels it changed, one bit a pixel (64 a word, from the lowest bit), and the
/// values those had, in pixel order: what [`Pixels::pair_masked`] takes. A pixel
/// counts as changed when any bit of it is, so writing the returned values back
/// restores `pixels` exactly.
///
/// The values are 12 bytes a changed pixel: where recovery changes much of a photo
/// (28% of one measured) they are the most memory recovery takes, in place of
/// the second buffer of 12 bytes a pixel.
///
/// [`Pixels::pair_masked`]: crate::camera_data::Pixels::pair_masked
pub(super) fn recover_in_place(
    pixels: &mut [[f32; 3]],
    im: &CameraImage,
    cancel: Cancel<'_>,
) -> Result<(Vec<u64>, Vec<[f32; 3]>)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    check_cancel(cancel)?;
    let wb = sensor_white(im);
    let opposed = Opposed::measure(pixels, im, wb, cancel);
    check_cancel(cancel)?;
    let width = im.width.max(1) as usize;
    // Rows are recovered side by side, and a word of the mask can span two of
    // them: each bit is set atomically.
    let changed: Vec<AtomicU64> = (0..pixels.len().div_ceil(64))
        .map(|_| AtomicU64::new(0))
        .collect();
    let rows: Vec<Vec<[f32; 3]>> = pixels
        .par_chunks_mut(width)
        .enumerate()
        .map(|(y, row)| {
            let mut had = Vec::new();
            if cancel.is_cancelled() {
                return had;
            }
            for (x, p) in row.iter_mut().enumerate() {
                if let Some(recovered) = recovered_pixel(*p, wb, opposed.as_ref())
                    && recovered.map(f32::to_bits) != p.map(f32::to_bits)
                {
                    let i = y * width + x;
                    changed[i / 64].fetch_or(1 << (i % 64), Ordering::Relaxed);
                    had.push(*p);
                    *p = recovered;
                }
            }
            had
        })
        .collect();
    check_cancel(cancel)?;
    let mut values = Vec::with_capacity(rows.iter().map(Vec::len).sum());
    for row in rows {
        values.extend(row);
    }
    let changed = changed.into_iter().map(AtomicU64::into_inner).collect();
    Ok((changed, values))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3)
    }
    #[test]
    fn a_clipped_channel_becomes_the_mean_of_the_other_two() {
        // Red at the white, green and blue at half: red's target is their mean,
        // below it, so red keeps the recorded value; they are pulled a little
        // (weight w of a half-white channel) towards the mean of red and each
        // other. Fixed point: g = 0.5 + w * ((1 + g) / 2 - 0.5).
        let w = (0.25f32 / 0.75).powf(PULL_POWER);
        let g = 0.5 / (1. - w / 2.);
        assert!(close(
            reconstruct([1., 0.5, 0.5], [1., 0.5, 0.5]),
            [1., g, g]
        ));
        // Green clipped under red and blue above it: exactly the mean of the
        // other two as they come out (blue itself pulled up towards red and green).
        let r = reconstruct([1.4, 1., 1.2], [0.7, 1., 0.85]);
        assert!(
            close(r, [1.4, (1.4 + r[2]) / 2., r[2]]) && r[2] > 1.3,
            "{r:?}"
        );
    }
    #[test]
    fn the_pull_is_upwards_only_and_the_recorded_value_is_a_floor() {
        // Red clipped over a dark green and blue: red stays at the white (the
        // light was at least that bright); green and blue barely move.
        let r = reconstruct([1., 0.4, 0.2], [1., 0.4, 0.2]);
        assert_eq!(r[0], 1.);
        assert!(r[1] > 0.4 && r[1] < 0.43 && r[2] == 0.2, "{r:?}");
        // Fully clipped stays white; two clipped channels pull the third up.
        assert_eq!(reconstruct([1.; 3], [1.; 3]), [1.; 3]);
        let r = reconstruct([1., 1., 0.9], [1., 1., 0.9]);
        let w = (0.65f32 / 0.75).powf(PULL_POWER);
        assert!(close(r, [1., 1., 0.9 + w * 0.1]), "{r:?}");
    }
    #[test]
    fn headroom_recovery_uses_measured_color_in_both_paths() -> Result<()> {
        let mut im = crate::develop::quality::tests::fixture();
        let wb = [1.8, 1., 1.4];
        im.metadata.wb = wb;
        let width = im.width as usize;
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let levels = if (i / width) % 12 < 6 {
                if i % width < width / 2 {
                    [1.2; 3]
                } else {
                    [1.2, 0.88, 0.91]
                }
            } else {
                [1.05, 0.86, 0.94]
            };
            *p = std::array::from_fn(|c| levels[c] * wb[c]);
        }
        let recovery = recover_highlights(&im, Cancel::NEVER)?;
        let fully_clipped = im.pixels[0];
        assert_eq!(recovery.pixels[0], reconstruct(fully_clipped, [1.2; 3]));
        let i = width - 1;
        let p = im.pixels[i];
        let base = reconstruct(p, [1.2, 0.88, 0.91]);
        let result = recovery.pixels[i];
        assert!(
            result
                .iter()
                .zip(p)
                .all(|(value, recorded)| *value >= recorded)
        );
        assert_ne!(
            result, base,
            "a partially clipped pixel should use the measured offset"
        );
        let mut owned = im.pixels.clone().into_vec();
        let (changed, values) = recover_in_place(&mut owned, &im, Cancel::NEVER)?;
        let (old, new) = crate::camera_data::Pixels::pair_masked(owned, changed, values)
            .expect("record the original values of each changed pixel");
        assert_eq!(&*old, &*im.pixels);
        assert_eq!(&*new, &*recovery.pixels);
        Ok(())
    }

    #[test]
    fn measured_headroom_keeps_brightening_gradients_monotonic() {
        let wb = [1.8, 1., 1.4];
        let opposed = Opposed {
            white: wb.map(|channel| channel * 1.2),
            offset: [Some(0.2), Some(-0.3), Some(0.1)],
        };
        let below_transition = [1.5, 0.65, 1.05];
        assert_eq!(
            recovered_pixel(below_transition, wb, Some(&opposed)),
            recovered_pixel(below_transition, wb, None),
        );
        let mut previous = [0.; 3];
        for i in 0..=200 {
            let t = i as f32 / 200.;
            let pixel = [1.89 + 0.27 * t, 0.86 + 0.02 * t, 1.316 + 0.014 * t];
            let recovered = recovered_pixel(pixel, wb, Some(&opposed)).unwrap();
            assert!(
                recovered
                    .iter()
                    .zip(previous)
                    .all(|(&v, before)| v >= before - 1e-6),
                "{pixel:?}: {recovered:?} fell below {previous:?}"
            );
            previous = recovered;
        }
    }

    #[test]
    fn donor_measurement_includes_the_last_sampled_row() {
        let mut im = crate::develop::quality::tests::fixture();
        im.width = 150;
        im.height = 7;
        im.metadata.width = im.width;
        im.metadata.height = im.height;
        im.metadata.wb = [1.; 3];
        im.pixels = (0..im.width * im.height)
            .map(|i| {
                if (2..=4).contains(&(i / im.width)) {
                    [1.2; 3]
                } else {
                    [0.9; 3]
                }
            })
            .collect();

        // Rows 0 and 6 each contribute 50 donors. Row 6 starts the final
        // partial sampling block.
        assert!(Opposed::measure(&im.pixels, &im, [1.; 3], Cancel::NEVER).is_some());
    }

    #[test]
    fn two_clipped_channels_can_use_finite_unclipped_donors() {
        let mut im = crate::develop::quality::tests::fixture();
        im.width = 360;
        im.height = 21;
        im.metadata.width = im.width;
        im.metadata.height = im.height;
        im.pixels = (0..im.width * im.height)
            .map(|i| match i / im.width {
                6..=8 => [1.2, 1.2, 0.84],
                _ => [0.94, 1.06, 0.84],
            })
            .collect();
        let expected = Opposed::measure(&im.pixels, &im, [1.; 3], Cancel::NEVER).unwrap();
        assert!(expected.offset[0].is_some() && expected.offset[1].is_some());
        assert_eq!(expected.offset[2], None);

        // This pixel is sampled by both the histogram and the donor grid.
        im.pixels[3 * im.width as usize + 60] = [f32::INFINITY, f32::NAN, f32::INFINITY];
        let measured = Opposed::measure(&im.pixels, &im, [1.; 3], Cancel::NEVER).unwrap();
        assert_eq!(measured.offset, expected.offset);
    }

    #[test]
    fn reduced_preview_uses_full_source_recovery() -> Result<()> {
        let mut im = crate::develop::quality::tests::fixture();
        im.width = 288;
        im.height = 96;
        im.metadata.width = im.width;
        im.metadata.height = im.height;
        im.metadata.wb = [1.; 3];
        im.pixels = (0..im.width * im.height)
            .map(|i| match (i / im.width, i % im.width) {
                (0..=11 | 18, _) => [1.2; 3],
                (30..=71, 0..=143) => [1.2, 0.88, 0.91],
                _ => [1.05, 0.86, 0.94],
            })
            .collect();

        let small = crate::develop::preview(&im, 96);
        assert!(Opposed::measure(&im.pixels, &im, [1.; 3], Cancel::NEVER).is_some());
        assert!(Opposed::measure(&small.pixels, &small, [1.; 3], Cancel::NEVER).is_none());
        let expected = crate::develop::preview(&recover_highlights(&im, Cancel::NEVER)?, 96);
        let reduced = super::super::healed_preview(
            &im,
            &crate::model::recipe::Recipe::default(),
            96,
            Cancel::NEVER,
        )?;
        assert!(
            im.recovered.get().is_none(),
            "do not retain full-size recovery"
        );
        let actual = super::super::recovered(&reduced, Cancel::NEVER)?;
        let i = 16 * 96 + 16;
        let recovered_after_reduction = recover_highlights(&small, Cancel::NEVER)?;
        assert!(!close(
            recovered_after_reduction.pixels[i],
            expected.pixels[i]
        ));
        assert!(
            close(actual.pixels[i], expected.pixels[i]),
            "{:?} != {:?}",
            actual.pixels[i],
            expected.pixels[i]
        );
        Ok(())
    }

    #[test]
    fn one_bright_channel_does_not_identify_extra_headroom() {
        let wb = [1.8, 1., 1.4];
        let pixels = vec![[2.16, 0.8, 0.67]; 4096];
        assert_eq!(saturation_scale(&pixels, wb, Cancel::NEVER), None);
    }

    #[test]
    fn dark_pixels_are_untouched_and_white_balance_sets_the_sensor_fraction() {
        let mut im = crate::develop::quality::tests::fixture();
        im.metadata.wb = [2., 1., 1.5];
        im.pixels.fill([0.3, 0.1, 0.2]);
        // Green at the sensor's white: pulled to the mean of red and blue, which
        // sit at 0.8 and 0.9 of theirs (and blue follows red and green a little).
        im.pixels[40 * 96 + 40] = [1.6, 1., 1.35];
        let recovered = recover_highlights(&im, Cancel::NEVER).unwrap();
        assert_eq!(recovered.pixels[0], [0.3, 0.1, 0.2]);
        let p = recovered.pixels[40 * 96 + 40];
        assert!(
            p[0] == 1.6 && p[1] > 1.5 && p[1] < 1.6 && p[2] > 1.35,
            "{p:?}"
        );
    }
}
