//! Detail > Color noise reduction, following Camera Raw 18.7.
//!
//! Camera Raw's color noise reduction is edge-aware and works at several scales: the
//! finest detail keeps a share of its color noise that Detail sets, coarser blotches
//! are taken out up to a size that grows with Amount and Smoothness, and strong color
//! edges are kept. Here the chroma of the camera image (in square-root values, where
//! noise is about the same at every brightness) is split into a Laplacian pyramid;
//! each level's detail is kept where it stands out from a threshold and reduced where
//! it doesn't, and the luminance is left alone. It runs once on the camera image,
//! before everything else, so previews and exports agree.
//!
//! Each level's threshold is a multiple of the color noise measured at that level in
//! the photo itself, as Camera Raw sets it from the noise profile it knows for the
//! camera and ISO: on synthetic noisy charts carrying a noise profile, the share of
//! noise it keeps at each scale is the same from 1/16 to 4 times the noise of a Nikon
//! D7100 at ISO 2000, and at its default Amount 25 it takes out about 95% of the color
//! noise at every scale. The thresholds were fitted to those renders (Amount 10–100,
//! Detail and Smoothness 0–100).
//!
//! The levels are the photo's: a reduced decode ([`CameraImage::photo_scale`]) is
//! filtered with the thresholds of the photo's scales its levels show, so it keeps the
//! share of each scale's noise the photo keeps.
use crate::camera_data::CameraImage;
use anyhow::Result;
use rawmakase_cancel::Cancel;
use rayon::prelude::*;

/// Pyramid levels with a threshold below the finest.
pub(crate) const LEVELS: usize = 5;
/// The thresholds, as multiples of each level's measured noise
/// (finest first), at the Amounts Camera Raw rendered: fitted to the color noise it
/// keeps at each scale of synthetic noisy charts carrying their noise profile, at
/// [`REFERENCE_NOISE`].
const ADAPTIVE_AMOUNTS: [f32; 4] = [0.1, 0.25, 0.5, 1.];
const ADAPTIVE_THRESHOLDS: [[f32; 4]; LEVELS + 1] = [
    [7.29, 7.08, 6.83, 6.8],
    [1.73, 3.34, 3.92, 4.03],
    [1.86, 4.29, 5.98, 5.98],
    [1.29, 2.74, 3.34, 3.35],
    [1.29, 2.74, 3.34, 3.35],
    [0.75, 1.5, 1.85, 1.85],
];
/// Detail's factors on each level's threshold, at 0, 25, 50, 75 and 100: higher
/// Detail keeps more of the finest color.
const ADAPTIVE_DETAIL: [[f32; 5]; LEVELS + 1] = [
    [1.2, 1.11, 1., 0.58, 0.26],
    [1.13, 1.07, 1., 0.73, 0.54],
    [0.91, 0.93, 1., 1.16, 1.3],
    [0.95, 0.95, 1., 1.06, 1.4],
    [0.95, 0.95, 1., 1.06, 1.4],
    [0.95, 0.95, 1., 1.06, 1.4],
];
/// Smoothness's factors on each level's threshold, at 0, 25, 50, 75 and 100: it
/// reaches the coarsest blotches.
const ADAPTIVE_SMOOTHNESS: [[f32; 5]; LEVELS + 1] = [
    [1.; 5],
    [0.96, 0.97, 1., 0.97, 0.98],
    [0.53, 0.8, 1., 1.14, 1.21],
    [0.28, 0.61, 1., 1.63, 2.12],
    [0.28, 0.61, 1., 1.63, 2.12],
    [0.28, 0.61, 1., 1.63, 2.12],
];

/// The finest level's noise the thresholds were fitted at, in square-root camera
/// values (a Nikon D7100 at ISO 2000).
const REFERENCE_NOISE: f32 = 0.0075;
/// How much faster than the noise each level's threshold grows, as a power of the
/// finest level's noise over [`REFERENCE_NOISE`]: Camera Raw keeps more of the coarse
/// color of clean photos than of noisy ones.
const NOISE_EXPONENT: [f32; LEVELS + 1] = [0.16, 0.18, 0.1, 0.6, 0.6, 0.6];
/// Detail is kept by the sixth power of its size over the threshold, so a strong
/// color edge stays as sharp as Camera Raw keeps it while noise well under the
/// threshold goes.
const ADAPTIVE_STEEPNESS: i32 = 3;

/// Level `l`'s threshold at `amount`: interpolated between the measured Amounts, and
/// from none at Amount 0 to the lowest.
fn adaptive_threshold(l: usize, amount: f32) -> f32 {
    let t = &ADAPTIVE_THRESHOLDS[l];
    let a = amount.clamp(0., 1.);
    if a <= ADAPTIVE_AMOUNTS[0] {
        return t[0] * a / ADAPTIVE_AMOUNTS[0];
    }
    let i = ADAPTIVE_AMOUNTS
        .iter()
        .rposition(|k| *k <= a)
        .unwrap()
        .min(2);
    let f = (a - ADAPTIVE_AMOUNTS[i]) / (ADAPTIVE_AMOUNTS[i + 1] - ADAPTIVE_AMOUNTS[i]);
    t[i] + (t[i + 1] - t[i]) * f
}

fn at_quarters(table: &[f32; 5], v: f32) -> f32 {
    let x = v.clamp(0., 1.) * 4.;
    let i = (x as usize).min(3);
    table[i] + (table[i + 1] - table[i]) * (x - i as f32)
}

/// `table`'s entry at the fractional pyramid level `level`, between the entries of the
/// levels either side by `mix` (given the finer, the coarser and how far from the
/// finer), and past the coarsest the coarsest's. A whole level reads its own entry.
fn at_level(table: &[f32; LEVELS + 1], level: f32, mix: fn(f32, f32, f32) -> f32) -> f32 {
    let level = level.clamp(0., LEVELS as f32);
    let i = level as usize;
    let f = level - i as f32;
    if f == 0. {
        return table[i];
    }
    mix(table[i], table[i + 1], f)
}

/// Lateral chromatic aberration remapped onto green's sensor grid as the input to
/// [`ChromaDenoise`], so Color noise reduction runs after lateral CA (matching Camera
/// Raw) without moving green coordinates or allocating an extra full-size buffer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PreDenoiseCa {
    /// Optical centre in pixels (`[cx * w, cy * h]`), matching
    /// [`crate::develop::image_space::LensMap::center`].
    pub(crate) center: [f32; 2],
    /// Half-diagonal in pixels, matching [`crate::develop::image_space::LensMap::half`].
    pub(crate) half: f32,
    /// Red and blue source-radius scales relative to green, evaluated at green's sensor
    /// radius `r_g = dist(pos, center) / half`.
    pub(crate) chromatic: [crate::optics::Radial; 2],
}
impl PreDenoiseCa {
    /// Whether `im` is eligible for pre-denoise Bayer lateral CA (non-X-Trans, at least
    /// 4×4 pixels, and a non-empty Color NR pyramid at `im`'s decode scale).
    pub(crate) fn eligible(im: &CameraImage) -> bool {
        if im.metadata.xtrans || im.width < 4 || im.height < 4 {
            return false;
        }
        let offset = super::laplacian::photo_level_offset(im);
        super::laplacian::filtered_share(offset, LEVELS + 1) > 0.
    }

    /// Lateral CA for `im` under `r` when [`ChromaDenoise`] will actually run on a
    /// non-X-Trans photo. Returns `None` for X-Trans (which keeps its dedicated
    /// `stripe_ca_sample` guard in `LensWarp`), for tiny or deeply reduced images where
    /// the chroma pyramid is a no-op, or when no lateral CA applies.
    pub(crate) fn for_image(im: &CameraImage, r: &crate::model::recipe::Recipe) -> Option<Self> {
        if !Self::eligible(im) {
            return None;
        }
        let map = crate::develop::image_space::LensMap::new(im, r)?;
        Self::from_map(im, map)
    }

    /// As [`Self::for_image`], considering only profile/built-in lens corrections and
    /// ignoring any measured Auto CA on `im`.
    pub(crate) fn for_image_without_auto_ca(
        im: &CameraImage,
        r: &crate::model::recipe::Recipe,
    ) -> Option<Self> {
        if !Self::eligible(im) {
            return None;
        }
        let map = crate::develop::image_space::LensMap::without_auto_ca(im, r)?;
        Self::from_map(im, map)
    }

    fn from_map(im: &CameraImage, map: crate::develop::image_space::LensMap<'_>) -> Option<Self> {
        let [red, blue] = map.chromatic.or(map.lens.chromatic.as_ref())?;
        let chromatic = if let Some(d) = map.lens.distortion.as_ref().filter(|_| {
            map.chromatic.is_none() && !map.lens.chromatic_at_source && map.amount != 0.
        }) {
            // `red` and `blue` are tabulated against output radius `r`, whereas pre-denoise
            // pixels live on green's distorted sensor radius `r_g = r * g(r)`. Re-tabulate
            // against `r_g` once per recipe by inverting `r * g(r)` out to the farthest corner.
            let centre_frac = [
                map.center[0] / im.width as f32,
                map.center[1] / im.height as f32,
            ];
            let reach = crate::optics::reach(centre_frac, [im.width as f32, im.height as f32]);
            let amount = map.amount;
            let active_end = reach * map.fill.max(1.);
            // If `r * g(r)` folds inside the active rendered frame, two output radii map to
            // the same sensor radius with conflicting CA scales; fall back to `LensWarp`.
            if d.rising_until(amount, active_end) < active_end {
                return None;
            }
            let g_at = |r: f32| r * (1. + (d.eval(r) - 1.) * amount);
            let mut upper = active_end.max(reach * crate::optics::LensCorrection::ADOBE_MAX_FILL);
            while g_at(upper) < reach && upper < reach * 8. {
                let next = upper * 1.5;
                if d.rising_until(amount, next) < next {
                    break;
                }
                upper = next;
            }
            let rising = d.rising_until(amount, upper);
            let g_max = g_at(rising);
            const N: usize = 64;
            let mut knots = Vec::with_capacity(N + 1);
            let mut r_vals = Vec::with_capacity(N + 1);
            let mut b_vals = Vec::with_capacity(N + 1);
            for i in 0..=N {
                let rg = reach * (i as f32 / N as f32);
                let out_r = if rg <= 0. {
                    0.
                } else if rg >= g_max {
                    rising
                } else {
                    // `g_at` is strictly increasing on `[0, rising]`, so bisection finds the
                    // unique root without Newton overshoot or cycles near a fold.
                    let (mut lo, mut hi) = (0f32, rising);
                    for _ in 0..24 {
                        let mid = 0.5 * (lo + hi);
                        if g_at(mid) < rg {
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                    0.5 * (lo + hi)
                };
                knots.push(rg);
                r_vals.push(red.eval(out_r));
                b_vals.push(blue.eval(out_r));
            }
            [
                crate::optics::Radial::new(knots.clone(), r_vals)?,
                crate::optics::Radial::new(knots, b_vals)?,
            ]
        } else {
            [red.clone(), blue.clone()]
        };
        if chromatic.iter().all(|t| t.values.iter().all(|&v| v == 1.)) {
            return None;
        }
        Some(Self {
            center: map.center,
            half: map.half,
            chromatic,
        })
    }

    /// Bilinearly samples red and blue at their lateral-CA source coordinates for sensor
    /// pixel `(x, y)` while keeping green untouched in place.
    #[inline]
    pub(crate) fn sample_pixel(&self, im: &CameraImage, x: usize, y: usize) -> [f32; 3] {
        let dx = x as f32 + 0.5 - self.center[0];
        let dy = y as f32 + 0.5 - self.center[1];
        let r = (dx * dx + dy * dy).sqrt() / self.half;
        let rs = self.chromatic[0].eval(r);
        let bs = self.chromatic[1].eval(r);
        let rx = self.center[0] + dx * rs - 0.5;
        let ry = self.center[1] + dy * rs - 0.5;
        let bx = self.center[0] + dx * bs - 0.5;
        let by = self.center[1] + dy * bs - 0.5;
        [
            sample_channel(im, rx, ry, 0),
            im.pixels[y * im.width as usize + x][1],
            sample_channel(im, bx, by, 2),
        ]
    }

    /// Packs the parameters and radial tables for `pyramid.wgsl`'s CA-enabled Color NR
    /// passes: `[cx, cy, half, red_len, blue_len, wb0, wb1, wb2, peak, red_knots, red_vals,
    /// blue_knots, blue_vals]`.
    pub(crate) fn gpu_params(&self, wb: [f32; 3]) -> Vec<f32> {
        let [red, blue] = &self.chromatic;
        let wb_safe = wb.map(|v| v.max(0.001));
        let mut out = Vec::with_capacity(9 + 2 * (red.knots.len() + blue.knots.len()));
        out.extend_from_slice(&[
            self.center[0],
            self.center[1],
            self.half,
            red.knots.len() as f32,
            blue.knots.len() as f32,
            wb_safe[0],
            wb_safe[1],
            wb_safe[2],
            MEASURABLE_PEAK,
        ]);
        out.extend_from_slice(&red.knots);
        out.extend_from_slice(&red.values);
        out.extend_from_slice(&blue.knots);
        out.extend_from_slice(&blue.values);
        out
    }
}

/// Bilinear single-channel sample matching `pipeline::sampling::sample` and `local.wgsl`.
#[inline]
fn sample_channel(im: &CameraImage, x: f32, y: f32, c: usize) -> f32 {
    let w = im.width;
    let h = im.height;
    let x = x.clamp(0., (w - 1) as f32);
    let y = y.clamp(0., (h - 1) as f32);
    let ix = x as u32;
    let iy = y as u32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let x1 = (ix + 1).min(w - 1);
    let y1 = (iy + 1).min(h - 1);
    let at = |xx: u32, yy: u32| im.pixels[(yy * w + xx) as usize][c];
    let a = at(ix, iy);
    let b = at(x1, iy);
    let cc = at(ix, y1);
    let d = at(x1, y1);
    (a * (1. - fx) + b * fx) * (1. - fy) + (cc * (1. - fx) + d * fx) * fy
}

/// The color noise reduction for a recipe's sliders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ChromaDenoise {
    /// Each level's threshold, finest first, as a multiple of the color noise
    /// measured at the level.
    thresholds: [f32; LEVELS + 1],
    /// Smooth ramp in `[0, 1]` over low Amounts (`0..ADAPTIVE_AMOUNTS[0]`) for
    /// high-ISO isolated-spike rejection.
    spike_amount_weight: f32,
}
impl ChromaDenoise {
    /// `None` at Amount 0.
    pub(crate) fn new(amount: f32, detail: f32, smoothness: f32) -> Option<Self> {
        if amount <= 0. {
            return None;
        }
        let thresholds = std::array::from_fn(|l| {
            adaptive_threshold(l, amount)
                * at_quarters(&ADAPTIVE_DETAIL[l], detail)
                * at_quarters(&ADAPTIVE_SMOOTHNESS[l], smoothness)
        });
        let spike_amount_weight = (amount / ADAPTIVE_AMOUNTS[0]).clamp(0., 1.);
        Some(Self {
            thresholds,
            spike_amount_weight,
        })
    }
    /// Threshold for pyramid level `photo_level` given `noise` measured at that level and
    /// `finest_noise` at the finest level.
    pub(crate) fn threshold_at(&self, photo_level: f32, noise: f32, finest_noise: f32) -> f32 {
        // Between two of the photo's levels, the thresholds' ratio is shared out
        // geometrically and the exponents' difference linearly.
        let geometric = |a: f32, b: f32, f: f32| a * (b / a).powf(f);
        let linear = |a: f32, b: f32, f: f32| a + (b - a) * f;
        at_level(&self.thresholds, photo_level, geometric)
            * noise
            * (finest_noise / REFERENCE_NOISE).powf(at_level(&NOISE_EXPONENT, photo_level, linear))
    }
    /// Proportional floor on unsupported chroma energy at `photo_level`, in
    /// `[UNSUPPORTED_FLOOR, 1.0]`.
    ///
    /// Returns `1.0` (standard isotropic `|d|²`) on coarse levels (`photo_level >= 2`),
    /// at normal noise levels up to ~ISO 3200, and as `Amount -> 0`, preserving Camera
    /// Raw's low/mid-ISO calibration, small color features, and sharp corners across both
    /// full and reduced decodes. Smoothly ramps toward [`UNSUPPORTED_FLOOR`] on fine
    /// scales (`photo_level < 2`) at high ISO to reject isolated 1×1 and 2×2 Bayer spikes.
    ///
    /// Uses `level1_noise` (measured after one 5-tap binomial pass removes demosaic and
    /// `Decode::Half` Nyquist aliasing) scaled by `0.65^-offset` so full, half, and
    /// area-reduced decodes agree continuously across scales. If `level1_noise` is
    /// unmeasurable on a tiny image, returns `1.0`.
    pub(crate) fn unsupported_floor(
        &self,
        photo_level: f32,
        level1_noise: Option<f32>,
        offset: f32,
    ) -> f32 {
        let scale_w = (2. - photo_level).clamp(0., 1.);
        if scale_w <= 0. || self.spike_amount_weight <= 0. {
            return 1.;
        }
        let Some(l1) = level1_noise else {
            return 1.;
        };
        let eq_l1 = l1 / 0.65f32.powf(offset);
        let nt = ((eq_l1 / REFERENCE_NOISE - 1.35) / 1.35).clamp(0., 1.);
        let noise_w = nt * nt * (3. - 2. * nt);
        let w = self.spike_amount_weight * scale_w * noise_w;
        if w <= 0. {
            1.
        } else {
            UNSUPPORTED_FLOOR.powf(w)
        }
    }
    /// `im` with its color noise reduced; stops with an error when `cancel` is set.
    #[cfg(test)]
    pub(crate) fn apply(&self, im: &CameraImage, cancel: Cancel<'_>) -> Result<CameraImage> {
        self.apply_with_ca(im, None, cancel)
    }
    /// `im` with optional pre-denoise lateral CA and color noise reduction applied in one
    /// pass (sampling R/B on the fly into the pyramid without an extra full-size buffer).
    pub(crate) fn apply_with_ca(
        &self,
        im: &CameraImage,
        ca: Option<&PreDenoiseCa>,
        cancel: Cancel<'_>,
    ) -> Result<CameraImage> {
        let offset = super::laplacian::photo_level_offset(im);
        let (luma, chroma) = planes(im, ca);
        let (chroma, _) =
            self.filter(chroma, Measurable::Photo(im, ca), 0., 0., 0, offset, cancel)?;
        let mut out = im.clone();
        out.recovered = Default::default();
        out.pixels
            .par_iter_mut()
            .zip(luma.par_iter().zip(chroma.data.par_iter()))
            .for_each(|(p, (y, [a, b]))| {
                let g = y - (a + b) * 0.25;
                *p = [g + a, g, g + b].map(|v| v.max(0.).powi(2));
            });
        Ok(out)
    }
    /// Filters `plane` as pyramid level `level`, recursing to the coarser ones;
    /// `measurable` is where its noise can be measured, `finer_noise` and
    /// `finest_noise` the noise measured at the level above and at the finest level,
    /// and `offset` the photo's level that this image's finest shows.
    ///
    /// The finest level's planes are as large as the image, so as few as possible
    /// are alive at once: the level's detail is written over `plane`, its blur is
    /// freed before the mask of where noise can be measured is made, the mask
    /// before the coarser levels are filtered, and the result is written over
    /// the detail. With the luminance [`Self::apply_with_ca`] keeps beside them, that is
    /// 26 bytes a pixel at most (1.5 GB of a 61-megapixel photo): two planes of
    /// the image's size, the blur's half-wide pass and the next level. With the
    /// plane, its mask, its blur, the coarser levels' result and the output side
    /// by side, as it was written first, it was 44 (2.6 GB).
    #[allow(clippy::too_many_arguments)]
    fn filter(
        &self,
        mut plane: Plane,
        measurable: Measurable<'_>,
        finer_noise: f32,
        finest_noise: f32,
        level: usize,
        offset: f32,
        cancel: Cancel<'_>,
    ) -> Result<(Plane, Option<f32>)> {
        // The photo's level this one shows. A level that straddles the start of the
        // photo's unfiltered residual is filtered with the last level's settings, in
        // proportion to its part before the residual; one that starts at the
        // residual, or past it, is left alone, as the photo leaves it.
        let photo_level = level as f32 + offset;
        let share = super::laplacian::filtered_share(photo_level, LEVELS + 1);
        if share <= 0. || plane.w < 4 || plane.h < 4 {
            return Ok((plane, None));
        }
        cancel.check("Render superseded")?;
        let coarse = plane.down();
        {
            // From here on `plane` is the level's detail: what it has beyond its blur.
            let up = coarse.up(plane.w, plane.h);
            plane
                .data
                .par_iter_mut()
                .zip(up.data.par_iter())
                .for_each(|(v, u)| *v = [v[0] - u[0], v[1] - u[1]]);
        }
        let (measured, noise, coarser_measurable) = {
            let measurable = measurable.mask();
            // A level too small or too clipped to measure has the finer level's noise, as
            // much smaller as coarser levels usually are. Demosaiced noise is never larger
            // at a coarser level, so more than the finer level's is color detail.
            let measured = noise(&plane, &measurable);
            let noise = chain_level_noise(level, measured, finer_noise);
            (measured, noise, Measurable::Level(measurable.down()))
        };
        let finest_noise = if level == 0 { noise } else { finest_noise };
        let (coarse, child_measured) = self.filter(
            coarse,
            coarser_measurable,
            noise,
            finest_noise,
            level + 1,
            offset,
            cancel,
        )?;
        cancel.check("Render superseded")?;
        let mut coarse_up = coarse.up(plane.w, plane.h);
        drop(coarse);
        let threshold = self.threshold_at(photo_level, noise, finest_noise);
        let level1_noise = match level {
            0 => child_measured,
            1 => measured,
            _ => None,
        };
        let floor = self.unsupported_floor(photo_level, level1_noise, offset);
        let w = plane.w;
        // Write reconstructed output into `coarse_up` while reading `plane` (detail)
        // read-only, keeping the same 26-byte/pixel peak memory budget while rejecting
        // isolated extreme-ISO chroma noise impulses via 4-direction neighbor support.
        coarse_up
            .data
            .par_iter_mut()
            .enumerate()
            .for_each(|(i, c)| {
                let d = plane.data[i];
                let size = coherent_chroma_size(&plane, i % w, i / w, floor);
                let gain = if threshold <= 0. {
                    1.
                } else if size <= 0. {
                    0.
                } else {
                    // As x / (1 + x) with x = (size / threshold²)^steepness, without
                    // overflowing where the threshold is tiny next to the detail.
                    let ratio = (threshold * threshold) / size;
                    if ratio > 1e12 {
                        0.
                    } else {
                        1. / (1. + ratio.powi(ADAPTIVE_STEEPNESS))
                    }
                };
                let gain = super::laplacian::partial_gain(gain, share);
                *c = [c[0] + d[0] * gain, c[1] + d[1] * gain];
            });
        Ok((coarse_up, measured))
    }
}

/// Minimum fraction of `|d|²` retained for unsupported chroma pixels at full high-ISO
/// spike-rejection weight (`1 / sqrt(0.005) ≈ 14×` higher amplitude threshold).
const UNSUPPORTED_FLOOR: f32 = 0.005;

/// Effective chroma detail energy at `(x, y)` weighted by 4-direction 3-tap neighbor
/// support, with a proportional `floor` in `[UNSUPPORTED_FLOOR, 1.0]`.
///
/// When `floor >= 1.0` (normal ISO, coarse bands `photo_level >= 2`, or `Amount -> 0`),
/// returns `|d|²` directly without inspecting neighbors. Along a real color edge or a
/// 1-pixel colored line, adjacent neighbors along the edge share the center's chroma
/// detail (`min(dot(d, prev), dot(d, next)) ≈ |d|²`), leaving `size == |d|²` untouched.
/// On an isolated 1-pixel or 2×2 extreme-ISO chroma noise impulse, every opposite pair
/// has at least one neighbor outside the spike, dropping `support` to 0 so
/// `size = floor * |d|²`.
#[inline]
fn coherent_chroma_size(band: &Plane, x: usize, y: usize, floor: f32) -> f32 {
    let w = band.w;
    let h = band.h;
    let d = band.data[y * w + x];
    let self_e = d[0] * d[0] + d[1] * d[1];
    if floor >= 1. {
        return self_e;
    }
    let support_dir = |a: [f32; 2], b: [f32; 2]| -> f32 {
        let da = d[0] * a[0] + d[1] * a[1];
        let db = d[0] * b[0] + d[1] * b[1];
        da.min(db)
    };
    let (sh, sv, sd1, sd2) = if x >= 1 && x + 1 < w && y >= 1 && y + 1 < h {
        let r0 = (y - 1) * w;
        let r1 = y * w;
        let r2 = (y + 1) * w;
        (
            support_dir(band.data[r1 + x - 1], band.data[r1 + x + 1]),
            support_dir(band.data[r0 + x], band.data[r2 + x]),
            support_dir(band.data[r0 + x - 1], band.data[r2 + x + 1]),
            support_dir(band.data[r0 + x + 1], band.data[r2 + x - 1]),
        )
    } else {
        let (ix, iy) = (x as isize, y as isize);
        let at = |dx: isize, dy: isize| band.data[mirror(iy + dy, h) * w + mirror(ix + dx, w)];
        (
            support_dir(at(-1, 0), at(1, 0)),
            support_dir(at(0, -1), at(0, 1)),
            support_dir(at(-1, -1), at(1, 1)),
            support_dir(at(1, -1), at(-1, 1)),
        )
    };
    let support = sh.max(sv).max(sd1).max(sd2).max(0.);
    self_e.min((2. * support).max(floor * self_e))
}

/// Clips a white-balanced pixel below black while preserving its chroma direction
/// and per-channel-clipped brightness `(R + 2G + B) / 4` (#802), so color noise
/// reduction does not turn unequal-variance R/B shadow noise into a magenta cast
/// and camera-space reductions keep full-resolution shadow brightness.
#[inline]
pub fn clip_at_black(p: [f32; 3]) -> [f32; 3] {
    let lowest = p[0].min(p[1]).min(p[2]);
    if lowest >= 0. {
        return p;
    }
    let luminance = |p: [f32; 3]| (p[0] + 2. * p[1] + p[2]) * 0.25;
    let target = luminance(p.map(|v| v.max(0.)));
    let own = luminance(p);
    if own <= 0. {
        return [target; 3];
    }
    let keep = own / (own - lowest);
    let scale = target / own;
    let pulled = p.map(|v| (own + (v - own) * keep) * scale);
    if pulled.iter().all(|v| v.is_finite()) {
        pulled.map(|v| v.max(0.))
    } else {
        p.map(|v| v.max(0.))
    }
}

/// `im` in square-root values: its luminance, and its chroma as the plane the
/// filter works on, sampling R and B at their lateral-CA coordinates when `ca` is set.
fn planes(im: &CameraImage, ca: Option<&PreDenoiseCa>) -> (Vec<f32>, Plane) {
    let (w, h) = (im.width as usize, im.height as usize);
    let to_lc = |p: [f32; 3]| {
        let [r, g, b] = clip_at_black(p).map(|v| v.max(0.).sqrt());
        ((r + 2. * g + b) * 0.25, [r - g, b - g])
    };
    let (luma, data): (Vec<f32>, Vec<[f32; 2]>) = match ca {
        Some(ca) => (0..w * h)
            .into_par_iter()
            .map(|i| to_lc(ca.sample_pixel(im, i % w, i / w)))
            .unzip(),
        None => im.pixels.par_iter().map(|p| to_lc(*p)).unzip(),
    };
    (luma, Plane { w, h, data })
}
/// Above this share of the sensor's range a channel may clip, and clipped pixels have
/// no noise to measure.
pub(crate) const MEASURABLE_PEAK: f32 = 0.95;
/// How much smaller a level's color noise is than the finer level's, on a Bayer
/// photo's demosaiced noise.
pub(crate) const COARSER_NOISE: f32 = 0.6;
/// Side of the blocks the noise is measured in, at each level.
pub(crate) const BLOCK: usize = 8;
/// Which of the blocks, from the smoothest, give the noise: real color detail only
/// adds to a block's variation, so the smoothest blocks are the photo's noise alone.
const BLOCK_PERCENTILE: f32 = 0.1;
/// The fewest measurable blocks a level's noise is measured from.
const MIN_BLOCKS: usize = 16;
/// Chains a level's measured `noise` with `finer_noise`: coarser levels are bounded by the
/// finer level's noise and fall back to [`COARSER_NOISE`] of it when unmeasurable.
pub(crate) fn chain_level_noise(level: usize, measured: Option<f32>, finer_noise: f32) -> f32 {
    match measured {
        Some(n) if level == 0 => n,
        Some(n) => n.min(finer_noise),
        None => finer_noise * COARSER_NOISE,
    }
}

/// The color noise of a level's `detail` (the level less its blur): the RMS of the
/// detail in its smoothest measurable blocks, those with no black when there are
/// enough of them; `None` with fewer than [`MIN_BLOCKS`] either way.
fn noise(detail: &Plane, measurable: &Mask) -> Option<f32> {
    let (bw, bh) = (detail.w / BLOCK, detail.h / BLOCK);
    let blocks: Vec<(f32, f32)> = (0..bw * bh)
        .into_par_iter()
        .filter_map(|b| {
            let (x0, y0) = ((b % bw) * BLOCK, (b / bw) * BLOCK);
            let (mut sum, mut black) = (0., 0.);
            for y in y0..y0 + BLOCK {
                for x in x0..x0 + BLOCK {
                    let i = y * detail.w + x;
                    if measurable.data[i] < 0. {
                        return None;
                    }
                    black += measurable.data[i];
                    let d = detail.data[i];
                    sum += d[0].powi(2) + d[1].powi(2);
                }
            }
            let n = (BLOCK * BLOCK) as f32;
            Some((sum / n, black / n))
        })
        .collect();
    smoothest(blocks)
}
/// The noise `blocks` give, each its mean squared detail and its share of black
/// pixels: see [`noise`].
pub(crate) fn smoothest(blocks: Vec<(f32, f32)>) -> Option<f32> {
    let within = |most: f32| -> Vec<f32> {
        blocks
            .iter()
            .filter(|(_, black)| *black <= most)
            .map(|(energy, _)| *energy)
            .collect()
    };
    let mut energies = within(0.);
    if energies.len() < MIN_BLOCKS {
        energies = within(MAX_BLACK);
    }
    if energies.len() < MIN_BLOCKS {
        return None;
    }
    let k = (energies.len() as f32 * BLOCK_PERCENTILE) as usize;
    let (_, e, _) = energies.select_nth_unstable_by(k, f32::total_cmp);
    Some(e.sqrt())
}
/// The most of a block's pixels that may be black in a channel when too few blocks have
/// none: in a dark, noisy photo the noise reaches black in many pixels and is still
/// noise to take out, while black areas have none to measure.
const MAX_BLACK: f32 = 0.9;
/// Where the noise can be measured at one pyramid level.
pub(super) struct Mask {
    w: usize,
    h: usize,
    // The same representation as the GPU mask. A negative entry cannot measure noise.
    pub(super) data: Vec<f32>,
}
/// A level's [`Mask`], or the photo the finest level's is made from when the
/// filter comes to measure its noise: made up front, it would lie beside the
/// planes of the level's blur, each as large as the image.
pub(super) enum Measurable<'a> {
    Photo(&'a CameraImage, Option<&'a PreDenoiseCa>),
    Level(Mask),
}
impl Measurable<'_> {
    pub(super) fn mask(self) -> Mask {
        match self {
            Self::Photo(im, ca) => Mask::of(im, ca),
            Self::Level(mask) => mask,
        }
    }
}
impl Mask {
    /// Where `im`'s noise can be measured: below the sensor's clipping, and above
    /// black (see [`noise`]).
    pub(super) fn of(im: &CameraImage, ca: Option<&PreDenoiseCa>) -> Self {
        let wb = im.metadata.wb.map(|v| v.max(0.001));
        let (w, h) = (im.width as usize, im.height as usize);
        let classify = |p: [f32; 3]| {
            if !(0..3).all(|c| p[c] / wb[c] < MEASURABLE_PEAK) {
                return -1.;
            }
            // Use the same black point as the filtered camera samples.
            if clip_at_black(p).iter().any(|v| *v <= 0.) {
                1.
            } else {
                0.
            }
        };
        let data = match ca {
            Some(ca) => (0..w * h)
                .into_par_iter()
                .map(|i| classify(ca.sample_pixel(im, i % w, i / w)))
                .collect(),
            None => im.pixels.par_iter().map(|p| classify(*p)).collect(),
        };
        Self { w, h, data }
    }
    /// Halved as [`Plane::down`] halves: unclipped where every pixel its filter reads
    /// is, with their share of black.
    pub(super) fn down(&self) -> Self {
        let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let data = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x, y) = ((i % w) as isize, (i / w) as isize);
                let mut black = 0.;
                for dy in -2..=2 {
                    for dx in -2..=2 {
                        let p = self.data
                            [mirror(2 * y + dy, self.h) * self.w + mirror(2 * x + dx, self.w)];
                        if p < 0. {
                            return -1.;
                        }
                        black += p / 25.;
                    }
                }
                black
            })
            .collect();
        Self { w, h, data }
    }
}

/// Two-channel chroma at one pyramid level.
struct Plane {
    w: usize,
    h: usize,
    data: Vec<[f32; 2]>,
}
/// The 5-tap binomial filter.
const TAPS: [f32; 5] = [1. / 16., 4. / 16., 6. / 16., 4. / 16., 1. / 16.];
impl Plane {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            data: vec![[0.; 2]; w * h],
        }
    }
    /// Blurred and halved.
    fn down(&self) -> Self {
        let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let mut wide = Plane::new(w, self.h);
        wide.data
            .par_chunks_mut(w)
            .zip(self.data.par_chunks(self.w))
            .for_each(|(out, row)| {
                for (x, o) in out.iter_mut().enumerate() {
                    *o = taps5(|k| row[mirror(2 * x as isize + k - 2, self.w)]);
                }
            });
        let mut out = Plane::new(w, h);
        out.data.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
            let rows: [&[[f32; 2]]; 5] = std::array::from_fn(|k| {
                let r = mirror(2 * y as isize + k as isize - 2, self.h);
                &wide.data[r * w..(r + 1) * w]
            });
            for (x, o) in out.iter_mut().enumerate() {
                *o = taps5(|k| rows[k as usize][x]);
            }
        });
        out
    }
    /// Doubled to `w` × `h` and blurred, as a Laplacian pyramid expands a level.
    fn up(&self, w: usize, h: usize) -> Self {
        let mut wide = Plane::new(w, self.h);
        wide.data
            .par_chunks_mut(w)
            .zip(self.data.par_chunks(self.w))
            .for_each(|(out, row)| {
                for (x, o) in out.iter_mut().enumerate() {
                    *o = expand(x, |c| row[mirror(c, self.w)]);
                }
            });
        let mut out = Plane::new(w, h);
        out.data.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
            let row = |c: isize| {
                let r = mirror(c, self.h);
                &wide.data[r * w..(r + 1) * w]
            };
            let c = (y / 2) as isize;
            if y.is_multiple_of(2) {
                let (a, b, d) = (row(c - 1), row(c), row(c + 1));
                for (x, o) in out.iter_mut().enumerate() {
                    *o = mix(&[(a[x], EVEN[0]), (b[x], EVEN[1]), (d[x], EVEN[2])]);
                }
            } else {
                let (a, b) = (row(c), row(c + 1));
                for (x, o) in out.iter_mut().enumerate() {
                    *o = mix(&[(a[x], ODD), (b[x], ODD)]);
                }
            }
        });
        out
    }
}
/// Index `v` of `n`, mirrored at the edges.
fn mirror(v: isize, n: usize) -> usize {
    let n = n as isize;
    let v = v.abs();
    (if v >= n { 2 * n - 2 - v } else { v }).clamp(0, n - 1) as usize
}
fn taps5(at: impl Fn(isize) -> [f32; 2]) -> [f32; 2] {
    let mut s = [0.; 2];
    for (k, t) in TAPS.iter().enumerate() {
        let v = at(k as isize);
        s[0] += v[0] * t;
        s[1] += v[1] * t;
    }
    s
}
/// The expanding filter's weights: the binomial taps that land on coarse samples,
/// doubled, for even and odd output samples.
const EVEN: [f32; 3] = [TAPS[0] * 2., TAPS[2] * 2., TAPS[4] * 2.];
const ODD: f32 = TAPS[1] * 2.;
fn expand(i: usize, at: impl Fn(isize) -> [f32; 2]) -> [f32; 2] {
    let c = (i / 2) as isize;
    if i.is_multiple_of(2) {
        mix(&[(at(c - 1), EVEN[0]), (at(c), EVEN[1]), (at(c + 1), EVEN[2])])
    } else {
        mix(&[(at(c), ODD), (at(c + 1), ODD)])
    }
}
fn mix(parts: &[([f32; 2], f32)]) -> [f32; 2] {
    parts
        .iter()
        .fold([0.; 2], |s, (v, t)| [s[0] + v[0] * t, s[1] + v[1] * t])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> [f32; 3]) -> CameraImage {
        CameraImage {
            recovered: Default::default(),
            width: w,
            height: h,
            pixels: (0..w * h).map(|i| f(i % w, i / w)).collect(),
            metadata: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }
    }
    fn chroma(p: [f32; 3]) -> [f32; 2] {
        let [r, g, b] = p.map(|v| v.max(0.).sqrt());
        [r - g, b - g]
    }
    fn hash(x: u32, y: u32, c: u32) -> f32 {
        let mut v =
            x.wrapping_mul(0x9e3779b9) ^ y.wrapping_mul(0x85ebca6b) ^ c.wrapping_mul(0xc2b2ae35);
        v ^= v >> 15;
        v = v.wrapping_mul(0x2c1b3c6d);
        v ^= v >> 12;
        (v as f32 / u32::MAX as f32) * 2. - 1.
    }

    #[test]
    fn flat_colours_and_luminance_pass_unchanged() {
        let im = image(64, 48, |x, _| {
            if x < 32 {
                [0.2, 0.18, 0.1]
            } else {
                [0.05, 0.3, 0.4]
            }
        });
        let d = ChromaDenoise::new(0.25, 0.5, 0.5).unwrap();
        let out = d.apply(&im, Cancel::NEVER).unwrap();
        // Away from the edge colors are as they were; a strong color edge stays sharp,
        // within a pixel of where it was.
        for (i, (a, b)) in im.pixels.iter().zip(&out.pixels).enumerate() {
            let x = (i % 64) as i32;
            let tolerance = if (x - 32).abs() > 4 { 2e-3 } else { 0.03 };
            for c in 0..3 {
                assert!((a[c] - b[c]).abs() < tolerance, "{x}: {a:?} {b:?}");
            }
        }
        assert!(ChromaDenoise::new(0., 0.5, 0.5).is_none());
    }
    #[test]
    fn colour_noise_is_reduced_more_with_amount_and_less_with_detail() {
        let mut im = image(160, 160, |x, y| {
            let n = [hash(x, y, 1), hash(x, y, 2), hash(x, y, 3)];
            [0.18 + 0.02 * n[0], 0.18 + 0.02 * n[1], 0.18 + 0.02 * n[2]]
        });
        // White balance 1: the sensor clips at 1, so the noise is measurable.
        im.metadata.wb = [1.; 3];
        let noise = |im: &CameraImage| {
            let c: Vec<[f32; 2]> = im.pixels.iter().map(|p| chroma(*p)).collect();
            let n = c.len() as f32;
            let m = c
                .iter()
                .fold([0.; 2], |a, v| [a[0] + v[0] / n, a[1] + v[1] / n]);
            (c.iter()
                .map(|v| (v[0] - m[0]).powi(2) + (v[1] - m[1]).powi(2))
                .sum::<f32>()
                / n)
                .sqrt()
        };
        let before = noise(&im);
        let at = |a: f32, d: f32| {
            noise(
                &ChromaDenoise::new(a, d, 0.5)
                    .unwrap()
                    .apply(&im, Cancel::NEVER)
                    .unwrap(),
            ) / before
        };
        // Camera Raw at the default 25 takes out about 95% of the color noise.
        assert!(at(0.25, 0.5) < 0.1, "{}", at(0.25, 0.5));
        assert!(at(1., 0.5) < at(0.25, 0.5));
        assert!(at(0.25, 1.) > at(0.25, 0.5));
        // Luminance is left alone.
        let out = ChromaDenoise::new(1., 0.5, 0.5)
            .unwrap()
            .apply(&im, Cancel::NEVER)
            .unwrap();
        for (a, b) in im.pixels.iter().zip(&out.pixels) {
            let luma = |p: &[f32; 3]| {
                let [r, g, b] = p.map(|v| v.max(0.).sqrt());
                r + 2. * g + b
            };
            assert!((luma(a) - luma(b)).abs() < 1e-4);
        }
    }
    fn noisy(w: u32, h: u32, amplitude: f32, f: impl Fn(u32, u32) -> [f32; 3]) -> CameraImage {
        let mut im = image(w, h, f);
        // White balance 1: the sensor clips at 1 in every channel.
        im.metadata.wb = [1.; 3];
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            // Shot noise: its spread grows with the square root of the signal.
            for (c, v) in p.iter_mut().enumerate() {
                *v += amplitude * v.sqrt() * hash(x, y, c as u32);
            }
        }
        im
    }
    fn chroma_noise(im: &CameraImage, x0: u32, x1: u32) -> f32 {
        let c: Vec<[f32; 2]> = im
            .pixels
            .iter()
            .enumerate()
            .filter(|(i, _)| (x0..x1).contains(&(*i as u32 % im.width)))
            .map(|(_, p)| chroma(*p))
            .collect();
        let n = c.len() as f32;
        let m = c
            .iter()
            .fold([0.; 2], |a, v| [a[0] + v[0] / n, a[1] + v[1] / n]);
        (c.iter()
            .map(|v| (v[0] - m[0]).powi(2) + (v[1] - m[1]).powi(2))
            .sum::<f32>()
            / n)
            .sqrt()
    }
    #[test]
    fn adaptive_keeps_strong_colour_edges_and_clean_photos() {
        let cancel = AtomicBool::new(false);
        let d = ChromaDenoise::new(0.25, 0.5, 0.5).unwrap();
        let (red, cyan) = ([0.3, 0.06, 0.06], [0.05, 0.15, 0.25]);
        let side = |x: u32| if x < 128 { red } else { cyan };
        // Without noise, or with next to none (a tiny threshold), nothing changes.
        for amplitude in [0., 1e-7] {
            let clean = noisy(256, 128, amplitude, |x, _| side(x));
            let out = d.apply(&clean, Cancel::new(&cancel)).unwrap();
            for (a, b) in clean.pixels.iter().zip(&out.pixels) {
                for c in 0..3 {
                    assert!((a[c] - b[c]).abs() < 1e-4, "{amplitude}: {a:?} {b:?}");
                }
            }
        }
        // With noise, the noise goes and the edge stays sharp: three pixels from it the
        // chroma is within 5% of the side's.
        let im = noisy(256, 128, 0.03, |x, _| side(x));
        let out = d.apply(&im, Cancel::new(&cancel)).unwrap();
        assert!(chroma_noise(&out, 16, 112) < 0.2 * chroma_noise(&im, 16, 112));
        let mean = |x: u32| {
            let rows = (0..128).map(|y| chroma(out.pixels[(y * 256 + x) as usize]));
            rows.fold([0.; 2], |a, v| [a[0] + v[0] / 128., a[1] + v[1] / 128.])
        };
        for (x, colour) in [(124, red), (131, cyan)] {
            let (want, got) = (chroma(colour), mean(x));
            let error = (want[0] - got[0]).hypot(want[1] - got[1]) / want[0].hypot(want[1]);
            assert!(error < 0.05, "{x}: {got:?} {want:?}");
        }
    }
    #[test]
    fn adaptive_measures_the_noise_where_nothing_clips() {
        // Half the photo clipped (no noise there) or black: the noise is measured in
        // the rest and still taken out.
        let cancel = AtomicBool::new(false);
        let im = noisy(256, 128, 0.03, |x, _| match x {
            0..64 => [1.; 3],
            64..128 => [0.; 3],
            _ => [0.18; 3],
        });
        let out = ChromaDenoise::new(0.25, 0.5, 0.5)
            .unwrap()
            .apply(&im, Cancel::new(&cancel))
            .unwrap();
        let (before, after) = (chroma_noise(&im, 140, 240), chroma_noise(&out, 140, 240));
        assert!(after < 0.2 * before, "{before} {after}");
    }
    #[test]
    fn adaptive_measures_dark_noise_that_clips_at_black() {
        // A dark, noisy flat whose noise reaches black in a channel here and there
        // (raw files clip it at zero), as underexposed high-ISO photos are: every block
        // has some clipped pixels, and its noise is still measured and taken out.
        let cancel = AtomicBool::new(false);
        let mut im = noisy(256, 256, 0.15, |_, _| [0.002, 0.004, 0.003]);
        for p in im.pixels.iter_mut() {
            *p = p.map(|v| v.max(0.));
        }
        let clipped = im.pixels.iter().filter(|p| p.contains(&0.)).count();
        assert!(clipped > im.pixels.len() / 20, "{clipped}");
        let out = ChromaDenoise::new(0.25, 0.5, 0.5)
            .unwrap()
            .apply(&im, Cancel::new(&cancel))
            .unwrap();
        let (before, after) = (chroma_noise(&im, 0, 256), chroma_noise(&out, 0, 256));
        assert!(after < 0.3 * before, "{before} {after}");
        // A black frame has no noise to measure, and stays black.
        let black = noisy(256, 256, 0.15, |_, _| [0.; 3]);
        let out = ChromaDenoise::new(1., 0.5, 0.5)
            .unwrap()
            .apply(&black, Cancel::new(&cancel))
            .unwrap();
        assert!(out.pixels.iter().all(|p| *p == [0.; 3]));
    }
    #[test]
    fn low_amounts_start_from_no_change_and_cancel_stops_it() {
        let mut im = image(64, 64, |x, y| {
            [
                0.18 + 0.02 * hash(x, y, 1),
                0.18,
                0.18 + 0.02 * hash(x, y, 3),
            ]
        });
        im.metadata.wb = [1.; 3];
        let cancel = AtomicBool::new(false);
        let barely = ChromaDenoise::new(0.005, 0.5, 0.5)
            .unwrap()
            .apply(&im, Cancel::new(&cancel))
            .unwrap();
        for (a, b) in im.pixels.iter().zip(&barely.pixels) {
            for c in 0..3 {
                assert!((a[c] - b[c]).abs() < 4e-3, "{a:?} {b:?}");
            }
        }
        cancel.store(true, Ordering::Relaxed);
        assert!(
            ChromaDenoise::new(0.25, 0.5, 0.5)
                .unwrap()
                .apply(&im, Cancel::new(&cancel))
                .is_err()
        );
    }

    /// [`ChromaDenoise::filter`] with each level's plane, its mask, its blur, the
    /// coarser levels' result and the output side by side, as it was written
    /// before it worked in place: what the filter must still compute, value for
    /// value.
    fn filter_side_by_side(
        d: &ChromaDenoise,
        plane: Plane,
        measurable: Mask,
        finer_noise: f32,
        finest_noise: f32,
        level: usize,
        offset: f32,
    ) -> (Plane, Option<f32>) {
        let photo_level = level as f32 + offset;
        let share = crate::develop::laplacian::filtered_share(photo_level, LEVELS + 1);
        if share <= 0. || plane.w < 4 || plane.h < 4 {
            return (plane, None);
        }
        let coarse = plane.down();
        let up = coarse.up(plane.w, plane.h);
        let measured = noise_side_by_side(&plane, &up, &measurable);
        let noise = match measured {
            Some(n) if level == 0 => n,
            Some(n) => n.min(finer_noise),
            None => finer_noise * COARSER_NOISE,
        };
        let finest_noise = if level == 0 { noise } else { finest_noise };
        let (coarse, child_measured) = filter_side_by_side(
            d,
            coarse,
            measurable.down(),
            noise,
            finest_noise,
            level + 1,
            offset,
        );
        let coarse_up = coarse.up(plane.w, plane.h);
        let geometric = |a: f32, b: f32, f: f32| a * (b / a).powf(f);
        let linear = |a: f32, b: f32, f: f32| a + (b - a) * f;
        let threshold = at_level(&d.thresholds, photo_level, geometric)
            * noise
            * (finest_noise / REFERENCE_NOISE).powf(at_level(&NOISE_EXPONENT, photo_level, linear));
        let level1_noise = match level {
            0 => child_measured,
            1 => measured,
            _ => None,
        };
        let floor = d.unsupported_floor(photo_level, level1_noise, offset);
        let detail_plane = Plane {
            w: plane.w,
            h: plane.h,
            data: plane
                .data
                .iter()
                .zip(up.data.iter())
                .map(|(v, u)| [v[0] - u[0], v[1] - u[1]])
                .collect(),
        };
        let (w, h) = (plane.w, plane.h);
        let data = coarse_up
            .data
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let detail = detail_plane.data[i];
                let size = coherent_chroma_size(&detail_plane, i % w, i / w, floor);
                let gain = if threshold <= 0. {
                    1.
                } else if size <= 0. {
                    0.
                } else {
                    let ratio = (threshold * threshold) / size;
                    if ratio > 1e12 {
                        0.
                    } else {
                        1. / (1. + ratio.powi(ADAPTIVE_STEEPNESS))
                    }
                };
                let gain = crate::develop::laplacian::partial_gain(gain, share);
                [c[0] + detail[0] * gain, c[1] + detail[1] * gain]
            })
            .collect();
        (Plane { w, h, data }, measured)
    }
    /// [`noise`] from a level and its blur, as [`filter_side_by_side`] has them.
    fn noise_side_by_side(plane: &Plane, up: &Plane, measurable: &Mask) -> Option<f32> {
        let (bw, bh) = (plane.w / BLOCK, plane.h / BLOCK);
        let blocks = (0..bw * bh)
            .filter_map(|b| {
                let (x0, y0) = ((b % bw) * BLOCK, (b / bw) * BLOCK);
                let (mut sum, mut black) = (0., 0.);
                for y in y0..y0 + BLOCK {
                    for x in x0..x0 + BLOCK {
                        let i = y * plane.w + x;
                        if measurable.data[i] < 0. {
                            return None;
                        }
                        black += measurable.data[i];
                        let (v, u) = (plane.data[i], up.data[i]);
                        sum += (v[0] - u[0]).powi(2) + (v[1] - u[1]).powi(2);
                    }
                }
                let n = (BLOCK * BLOCK) as f32;
                Some((sum / n, black / n))
            })
            .collect();
        smoothest(blocks)
    }

    /// Working in place is a matter of memory alone: every value (odd sides, a
    /// reduced decode's levels, clipped and black areas) is the one the
    /// side-by-side filter gives.
    #[test]
    fn filtering_in_place_changes_no_value() {
        // The last of each is the photo's level the image's finest shows: a
        // half-size draft's is about one.
        for (w, h, offset) in [(160, 120, 0.), (131, 77, 0.), (97, 203, 1.), (64, 64, 1.4)] {
            let im = noisy(w, h, 0.03, |x, y| {
                if x < w / 3 {
                    // Clipped in a channel.
                    [1.2, 0.4, 0.3]
                } else if y < h / 4 {
                    // Noise that reaches black.
                    [0.004, 0.003, 0.005]
                } else {
                    [0.2 + 0.1 * (x as f32 / 9.).sin(), 0.18, 0.1]
                }
            });
            for (amount, detail, smoothness) in [(0.25, 0.5, 0.5), (1., 0., 1.), (0.1, 1., 0.)] {
                let d = ChromaDenoise::new(amount, detail, smoothness).unwrap();
                let (_, plane) = planes(&im, None);
                let (in_place, _) = d
                    .filter(
                        plane,
                        Measurable::Photo(&im, None),
                        0.,
                        0.,
                        0,
                        offset,
                        Cancel::NEVER,
                    )
                    .unwrap();
                let (_, plane) = planes(&im, None);
                let (side_by_side, _) =
                    filter_side_by_side(&d, plane, Mask::of(&im, None), 0., 0., 0, offset);
                let bits = |p: &Plane| -> Vec<[u32; 2]> {
                    p.data.iter().map(|v| v.map(f32::to_bits)).collect()
                };
                assert_eq!(
                    bits(&in_place),
                    bits(&side_by_side),
                    "{w} × {h} at {amount}, {detail}, {smoothness}"
                );
            }
        }
    }

    /// A pixel clipped at black is as bright as clipping each channel at zero
    /// makes it, keeps the order of its channels, is grey when its own luminance
    /// is not above zero, and cuts the magenta square-root bias of high-ISO shadow
    /// noise compared with per-channel clipping (#802).
    #[test]
    fn clip_at_black_keeps_brightness_without_magenta_noise_bias() {
        let luminance = |p: [f32; 3]| (p[0] + 2. * p[1] + p[2]) * 0.25;
        for p in [
            [-0.02, 0.01, 0.03],
            [0.05, -0.01, 0.02],
            [0.01, 0.02, -0.04],
        ] {
            let q = clip_at_black(p);
            let want = luminance(p.map(|v| v.max(0.)));
            assert!((luminance(q) - want).abs() < 1e-6, "{p:?} → {q:?}");
            assert!(q.iter().all(|v| *v >= 0.), "{q:?}");
            for (i, j) in [(0, 1), (1, 2), (0, 2)] {
                assert_eq!(p[i] < p[j], q[i] < q[j], "{p:?} → {q:?}");
            }
        }
        let q = clip_at_black([-0.03, 0.01, -0.02]);
        assert!(q.iter().all(|v| (v - 0.005).abs() < 1e-6), "{q:?}");
        assert_eq!(clip_at_black([0.1, 0.2, 0.3]), [0.1, 0.2, 0.3]);
        assert_eq!(
            clip_at_black([f32::INFINITY, -0.01, 0.02]),
            [f32::INFINITY, 0., 0.02]
        );

        // White-balanced high-ISO noise (R ×2, B ×1.5): `clip_at_black` removes
        // most of the magenta/blue square-root chroma bias that per-channel
        // clipping introduces into `planes()` (#802).
        let mut seed = 0x51a7_9b3du64;
        let mut gauss = || {
            let mut sum = 0f32;
            for _ in 0..12 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                sum += (seed >> 40) as f32 / (1u64 << 24) as f32;
            }
            sum - 6.
        };
        let (mut pulled, mut per_channel) = ([0f64; 3], [0f64; 3]);
        for _ in 0..8192 {
            let raw = [
                0.0025 + 0.02 * 2.0 * gauss(),
                0.0025 + 0.02 * gauss(),
                0.0025 + 0.02 * 1.5 * gauss(),
            ];
            for (c, v) in clip_at_black(raw).into_iter().enumerate() {
                pulled[c] += f64::from(v.max(0.).sqrt());
            }
            for (c, v) in raw.into_iter().enumerate() {
                per_channel[c] += f64::from(v.max(0.).sqrt());
            }
        }
        let ratio = |s: [f64; 3]| [(s[0] / s[1]).powi(2), (s[2] / s[1]).powi(2)];
        let [r_pulled, b_pulled] = ratio(pulled);
        let [r_clip, b_clip] = ratio(per_channel);
        assert!(
            r_pulled < r_clip - 0.3 && b_pulled < b_clip - 0.25,
            "pulled=({r_pulled:.3}, {b_pulled:.3}) vs per_channel=({r_clip:.3}, {b_clip:.3})"
        );
    }

    #[test]
    fn chroma_denoise_matches_pre_clipped_input_bit_for_bit() {
        let raw = noisy(128, 128, 0.02, |x, y| {
            if y < 64 {
                [-0.01, 0.002, 0.005]
            } else {
                [0.05 + 0.01 * (x as f32 / 11.).sin(), 0.04, 0.03]
            }
        });
        let mut pre_clipped = raw.clone();
        pre_clipped.pixels = raw.pixels.iter().map(|p| clip_at_black(*p)).collect();
        let d = ChromaDenoise::new(0.25, 0.5, 0.5).unwrap();
        let a = d.apply(&raw, Cancel::NEVER).unwrap();
        let b = d.apply(&pre_clipped, Cancel::NEVER).unwrap();
        assert_eq!(a.pixels, b.pixels);
    }

    #[test]
    fn isolated_chroma_spikes_and_2x2_blobs_are_suppressed_while_edges_survive() {
        let mut im = image(128, 128, |x, y| {
            let base = 0.25;
            // Realistic high-ISO demosaiced Bayer noise (pixel + 2×2 correlated so
            // `level1_noise >= 2.7 * REFERENCE_NOISE`, as on ISO 8,000–32,000 RAWs).
            let bayer_noise = |c: u32| 0.015 * hash(x, y, c) + 0.035 * hash(x / 2, y / 2, c + 10);
            let n = [bayer_noise(0), bayer_noise(1), bayer_noise(2)];
            let mut p = [base + n[0], base + n[1], base + n[2]];
            // Strong isolated 1-pixel magenta spike.
            if x == 24 && y == 64 {
                p = [0.65, 0.04, 0.65];
            }
            // Strong 2×2 magenta Bayer noise blob.
            if (44..46).contains(&x) && (64..66).contains(&y) {
                p = [0.65, 0.04, 0.65];
            }
            // 1-pixel thin vertical magenta line (real coherent color feature).
            if x == 76 && (20..108).contains(&y) {
                p = [0.65, 0.04, 0.65];
            }
            // Broad color step edge on the right quarter (red against cyan-grey).
            if x >= 96 {
                p = [
                    (0.85 + n[0]).max(0.),
                    (0.02 + n[1]).max(0.),
                    (0.02 + n[2]).max(0.),
                ];
            } else if x >= 88 {
                p = [
                    (0.02 + n[0]).max(0.),
                    (0.45 + n[1]).max(0.),
                    (0.45 + n[2]).max(0.),
                ];
            }
            p
        });
        im.metadata.wb = [1.; 3];
        let out = ChromaDenoise::new(0.25, 0.5, 0.5)
            .unwrap()
            .apply(&im, Cancel::NEVER)
            .unwrap();
        let mag = |im: &CameraImage, x: u32, y: u32| {
            let [a, b] = chroma(im.pixels[(y * im.width + x) as usize]);
            (a * a + b * b).sqrt()
        };
        let spike_ratio = mag(&out, 24, 64) / mag(&im, 24, 64);
        assert!(
            spike_ratio < 0.2,
            "1-pixel chroma spike survived: {spike_ratio:.3}"
        );
        let blob_ratio = mag(&out, 44, 64) / mag(&im, 44, 64);
        assert!(
            blob_ratio < 0.4,
            "2×2 chroma noise blob survived: {blob_ratio:.3}"
        );
        let line_ratio = mag(&out, 76, 64) / mag(&im, 76, 64);
        assert!(
            line_ratio > 0.85,
            "1-pixel colored line lost: {line_ratio:.3}"
        );
        let edge_step: f32 = (20..108)
            .map(|y| {
                let out_d =
                    chroma(out.pixels[y * 128 + 96])[0] - chroma(out.pixels[y * 128 + 95])[0];
                let in_d = chroma(im.pixels[y * 128 + 96])[0] - chroma(im.pixels[y * 128 + 95])[0];
                out_d / in_d
            })
            .sum::<f32>()
            / 88.;
        assert!(edge_step > 0.85, "color step edge blurred: {edge_step:.3}");
    }

    #[test]
    fn coarse_extreme_iso_blotches_are_suppressed_and_respond_to_smoothness() {
        // Synthetic extreme-ISO flat grey carrying strong pixel noise (so `finest_noise`
        // is ~10× `REFERENCE_NOISE`) plus a 64-pixel-wavelength sinusoidal chroma blotch
        // that lives in level 5 (32–64 px). Smoothness must attenuate the blotch at high
        // noise, while a clean low-ISO image carrying the same coarse color wave keeps it.
        let (w, h) = (256, 256);
        // Put the 64-px blotch on the right half so the left half provides clean
        // noise blocks rather than confounding the noise estimator with the wave.
        let wave = |x: u32, _y: u32| {
            if x < w / 2 {
                0.
            } else {
                0.015 * ((x - w / 2) as f32 * std::f32::consts::TAU / 64.).sin()
            }
        };
        let make = |noise_amp: f32| {
            let mut im = image(w, h, |x, y| {
                let b = wave(x, y);
                let n = [
                    noise_amp * hash(x, y, 0),
                    noise_amp * hash(x, y, 1),
                    noise_amp * hash(x, y, 2),
                ];
                [
                    (0.25 + n[0] + b).max(0.),
                    (0.25 + n[1]).max(0.),
                    (0.25 + n[2] - b).max(0.),
                ]
            });
            im.metadata.wb = [1.; 3];
            im
        };
        // Project `B - G` chroma onto the exact 64-px blotch basis to isolate level-5 energy.
        let blotch_amp = |im: &CameraImage| {
            let (mut num, mut den) = (0f64, 0f64);
            for y in 0..h {
                for x in 0..w {
                    let wv = f64::from(wave(x, y));
                    let c = chroma(im.pixels[(y * w + x) as usize]);
                    num += f64::from(c[0] - c[1]) * wv;
                    den += wv * wv;
                }
            }
            (num / den).abs()
        };

        let noisy = make(0.08);
        let before_noisy = blotch_amp(&noisy);
        let s0 = ChromaDenoise::new(0.25, 0.5, 0.)
            .unwrap()
            .apply(&noisy, Cancel::NEVER)
            .unwrap();
        let s50 = ChromaDenoise::new(0.25, 0.5, 0.5)
            .unwrap()
            .apply(&noisy, Cancel::NEVER)
            .unwrap();
        let s100 = ChromaDenoise::new(0.25, 0.5, 1.)
            .unwrap()
            .apply(&noisy, Cancel::NEVER)
            .unwrap();
        let (k0, k50, k100) = (
            blotch_amp(&s0) / before_noisy,
            blotch_amp(&s50) / before_noisy,
            blotch_amp(&s100) / before_noisy,
        );
        assert!(
            k50 < 0.35,
            "default Smoothness 50 left too much 64-px extreme-ISO blotch: {k50:.3}"
        );
        assert!(
            k100 < k0 * 0.5,
            "Smoothness did not control 64-px blotch: s0={k0:.3} s50={k50:.3} s100={k100:.3}"
        );

        // On a low-noise image, the same 64-px coarse color wave is real color and survives.
        let clean = make(0.002);
        let before_clean = blotch_amp(&clean);
        let clean_out = ChromaDenoise::new(0.25, 0.5, 0.5)
            .unwrap()
            .apply(&clean, Cancel::NEVER)
            .unwrap();
        let kept_clean = blotch_amp(&clean_out) / before_clean;
        assert!(
            kept_clean > 0.9,
            "clean low-ISO 64-px color was attenuated: {kept_clean:.3}"
        );
    }

    #[test]
    fn low_iso_small_color_features_and_corners_survive_default_color_nr() {
        // Realistic ISO ~400 noise (`finest_noise ≈ 0.004`, below `REFERENCE_NOISE`)
        // with moderately saturated small color features and sharp 90° corners.
        let (w, h) = (256, 256);
        let mut im = image(w, h, |x, y| {
            let mut p = [
                0.18 + 0.0035 * hash(x, y, 0),
                0.18 + 0.0035 * hash(x, y, 1),
                0.18 + 0.0035 * hash(x, y, 2),
            ];
            // 1×1 mid-saturated red dot.
            if x == 32 && y == 64 {
                p = [0.35, 0.12, 0.12];
            }
            // 2×2 mid-saturated red LED.
            if (64..66).contains(&x) && (64..66).contains(&y) {
                p = [0.35, 0.12, 0.12];
            }
            // 4×4 mid-saturated red spot.
            if (92..96).contains(&x) && (64..68).contains(&y) {
                p = [0.35, 0.12, 0.12];
            }
            // 64×64 mid-saturated red square with sharp 90° corners.
            if (128..192).contains(&x) && (96..160).contains(&y) {
                p = [0.35, 0.12, 0.12];
            }
            p
        });
        im.metadata.wb = [1.; 3];
        let out = ChromaDenoise::new(0.25, 0.5, 0.5)
            .unwrap()
            .apply(&im, Cancel::NEVER)
            .unwrap();
        let mag = |im: &CameraImage, x: u32, y: u32| {
            let [a, b] = chroma(im.pixels[(y * w + x) as usize]);
            (a * a + b * b).sqrt()
        };
        let star = mag(&out, 32, 64) / mag(&im, 32, 64);
        let led = mag(&out, 64, 64) / mag(&im, 64, 64);
        let spot = mag(&out, 94, 66) / mag(&im, 94, 66);
        let corner = mag(&out, 128, 96) / mag(&im, 128, 96);
        assert!(star > 0.95, "ISO 400 1×1 feature lost chroma: {star:.3}");
        assert!(led > 0.95, "ISO 400 2×2 feature lost chroma: {led:.3}");
        assert!(spot > 0.95, "ISO 400 4×4 spot lost chroma: {spot:.3}");
        assert!(corner > 0.95, "ISO 400 90° corner lost chroma: {corner:.3}");

        // Half-size decode (`Decode::Half`, `offset = 1.0`) packs uninterpolated Bayer
        // superpixels, so level-0 noise is ~3× higher than full demosaic. Using level-1
        // noise for `unsupported_floor` keeps ISO 400 small features and corners intact
        // on reduced decodes instead of engaging extreme-ISO spike rejection.
        let mut half = image(w, h, |x, y| {
            // Uninterpolated ISO 400 Bayer superpixel noise (~3× full-res L0 RMS).
            let mut p = [
                0.18 + 0.011 * hash(x, y, 0),
                0.18 + 0.005 * hash(x, y, 1),
                0.18 + 0.009 * hash(x, y, 2),
            ];
            if (64..66).contains(&x) && (64..66).contains(&y) {
                p = [0.35, 0.12, 0.12];
            }
            if (92..96).contains(&x) && (64..68).contains(&y) {
                p = [0.35, 0.12, 0.12];
            }
            if (128..192).contains(&x) && (96..160).contains(&y) {
                p = [0.35, 0.12, 0.12];
            }
            p
        });
        half.fast = true;
        half.metadata.width = w * 2;
        half.metadata.height = h * 2;
        half.metadata.wb = [1.; 3];
        let half_out = ChromaDenoise::new(0.25, 0.5, 0.5)
            .unwrap()
            .apply(&half, Cancel::NEVER)
            .unwrap();
        let half_led = mag(&half_out, 64, 64) / mag(&half, 64, 64);
        let half_spot = mag(&half_out, 94, 66) / mag(&half, 94, 66);
        let half_corner = mag(&half_out, 128, 96) / mag(&half, 128, 96);
        assert!(
            half_led > 0.9,
            "ISO 400 half-decode 2×2 feature lost chroma: {half_led:.3}"
        );
        assert!(
            half_spot > 0.95,
            "ISO 400 half-decode 4×4 spot lost chroma: {half_spot:.3}"
        );
        assert!(
            half_corner > 0.95,
            "ISO 400 half-decode 90° corner lost chroma: {half_corner:.3}"
        );
    }
}
