//! Camera Raw–style HDR-to-SDR rendition tone mapping from an unclipped pre-limit HDR
//! master (linear ProPhoto RGB, 1 = graphics white).
//!
//! Measured against Adobe Camera Raw 19.0.1 / Lightroom Classic 16.0.1 (issue #1733):
//! the tone map runs in linear ProPhoto RGB before the `HDRMaxValue` roll-off and before
//! output color-space conversion, using a two-stage structure:
//!
//! 1. **Scale-invariant local spatial gain** `g_local = 2^delta` built on a 512 px
//!    whole-photo log2 luminance map with [`super::local_tone::laplacian_base_cpu`]
//!    (`LAPLACIAN_SIGMA = 1.5`) and 3×3 local linear guided upsampling
//!    ([`super::local_tone::guided_upsample_ab`]). Global quantiles `[q01, q10, q50,
//!    q90, q99, q999]` of the 512 px map drive the scene-adaptive curve, and a bounded
//!    `Highlights`/`Shadows` compression scalar `c = clamp(max(0, -H) + max(0, S), 0, 2)`
//!    prevents double-boosting local detail when `Highlights`/`Shadows` already compressed
//!    the base.
//! 2. **Fixed flat-field compression curve** `f_flat([0, 8.0] → [0, 1.0])` applied in
//!    linear ProPhoto RGB with `crs:SDRBlend` (`-1..=1`, default `0`): a linear blend
//!    between hue-preserving `RGBTone(f_flat)` (`blend = -1`) and pure luminance-ratio
//!    scaling `rgb · f_flat(Y) / Y` (`blend = +1`).
//!
//! Any active `crs:SDR*` luminance sliders (`SDRBrightness`, `SDRContrast`,
//! `SDRHighlights`, `SDRShadows`, `SDRWhites`) compose on top via
//! [`super::sdr_rendition::SdrRenditionTone::new_ignoring_blend`].
use super::local_tone::{MAP_EDGE, guided_upsample_ab, laplacian_base_cpu};
use super::sdr_rendition::SdrRenditionTone;
use crate::camera_profiles::PRO_TO_RGB;
use crate::color::{OutputSpace, mul};
use crate::develop::ExportImage;
use crate::model::recipe::Recipe;
use crate::rendered::Rendered;
use anyhow::{Result, ensure};
use rawmakase_cancel::Cancel;
use rayon::prelude::*;

/// How an HDR edit's light and the SDR rendition made from it render, for the identity of
/// previews that show it: changed whenever either changes, so they are made again.
///
/// 2: HDR looks go on above 16 times white.
pub fn hdr_rendered() -> &'static str {
    "sdr rendition 2"
}

/// Log2 luminance floor for the 512 px tone-map grid (`2^-10`).
const LOG_FLOOR: f32 = -10.0;
const LUM_FLOOR: f32 = 1.0 / 1024.0;
/// Clamp bound on the per-pixel log2 spatial gain `delta` (stops).
const DELTA_LIMIT: f32 = 3.0;
/// Finite positive ceiling on linear ProPhoto inputs before applying `2^delta`, keeping
/// `clean * gain`, `y_loc`, `1 / y_loc`, and `hi - lo` strictly finite even on extreme
/// 32-bit float HDR files.
const MAX_LINEAR: f32 = 1e30;
/// Upper bound on `span_raw = q99 - q01` (stops) matching the calibration envelope, which
/// guarantees strictly positive `d(base + delta)/d(base)` across all `hs_compress ∈ [0, 2]`.
const MAX_SPAN_RAW: f32 = 16.0;

/// Flat-field compression curve `f_flat(x)` sampled every quarter stop from `2^-9` to
/// `2^3 = 8.0`, measured on uniform Camera Raw 19.0.1 HDR→SDR renders (linear ProPhoto).
const FLAT_FIRST: f32 = -9.0;
const FLAT_STEP: f32 = 0.25;
const FLAT_X0: f32 = 1.0 / 512.0; // 2^-9
const FLAT_MAX_X: f32 = 8.0;
const FLAT_TABLE: [f32; 49] = [
    0.001_430, 0.001_563, 0.001_829, 0.002_201, 0.002_650, 0.003_202, 0.003_874, 0.004_622,
    0.005_454, 0.006_440, 0.007_677, 0.009_247, 0.011_110, 0.013_337, 0.016_028, 0.019_199,
    0.023_060, 0.027_662, 0.033_084, 0.039_647, 0.047_400, 0.056_738, 0.067_993, 0.081_173,
    0.097_163, 0.115_961, 0.137_692, 0.163_442, 0.192_792, 0.227_061, 0.266_120, 0.307_542,
    0.352_398, 0.399_463, 0.447_305, 0.496_641, 0.545_651, 0.593_948, 0.641_551, 0.687_140,
    0.730_985, 0.773_001, 0.812_804, 0.850_676, 0.887_276, 0.925_971, 0.962_340, 0.986_243,
    1.000_000,
];

/// Fitted 14-parameter weights predicting `delta = log2(g_local)` from the 512 px local
/// Laplacian base, detail, scene quantiles, and bounded `Highlights`/`Shadows` compression
/// scalar (calibrated on 18 train renders and locked on 9 holdout renders against ACR 19.0.1).
const WEIGHTS: [f32; 14] = [
    -0.054_784, // base - q01
    0.037_167,  // base - q10
    -0.010_691, // base - q50
    -0.141_238, // base - q90
    0.007_198,  // base - q99
    0.067_391,  // tanh(z50) * nonflat
    -0.014_440, // tanh(z50) * span_raw
    -0.026_346, // q999 - q99
    -0.480_859, // max(0, base) * nonflat
    0.574_302,  // max(0, base - 1) * nonflat
    0.290_727,  // det
    -0.133_467, // det * hs_compress
    -0.072_957, // (base - q50) * hs_compress
    0.048_997,  // hs_compress * nonflat
];

/// Flat-field compression curve `f_flat(x)` in linear ProPhoto: linear toe below `2^-9`,
/// piecewise linear in `log2(x)` up to `8.0`, clamped to `[0, 1]`.
pub(crate) fn flat_curve(x: f32) -> f32 {
    if x.is_nan() || x <= 0. {
        return 0.;
    }
    if x <= FLAT_X0 {
        return (x * (FLAT_TABLE[0] / FLAT_X0)).clamp(0., 1.);
    }
    if x >= FLAT_MAX_X {
        return 1.;
    }
    let pos = ((x.log2() - FLAT_FIRST) / FLAT_STEP).clamp(0., (FLAT_TABLE.len() - 1) as f32);
    let idx = (pos as usize).min(FLAT_TABLE.len() - 2);
    let frac = pos - idx as f32;
    (FLAT_TABLE[idx] + (FLAT_TABLE[idx + 1] - FLAT_TABLE[idx]) * frac).clamp(0., 1.)
}

/// Sanitizes a linear ProPhoto RGB triple to `[0, MAX_LINEAR]`, mapping non-finite or
/// negative values to `0`.
#[inline]
fn sanitize_prophoto(p: [f32; 3]) -> [f32; 3] {
    p.map(|v| {
        if v.is_finite() {
            v.clamp(0., MAX_LINEAR)
        } else {
            0.
        }
    })
}

/// Relative luminance of a linear ProPhoto RGB triple, sanitized to `[0, MAX_LINEAR]`.
#[inline]
fn prophoto_luma(p: [f32; 3]) -> f32 {
    OutputSpace::ProPhoto
        .luminance(sanitize_prophoto(p))
        .max(0.)
}

/// Whole-photo log2 luminance statistics computed on the 512 px map.
#[derive(Clone, Copy, Debug)]
struct SceneStats {
    q01: f32,
    q10: f32,
    q50: f32,
    q90: f32,
    q99: f32,
    q999: f32,
    span_raw: f32,
    inv_z_scale: f32,
    nonflat: f32,
    hs_compress: f32,
    /// Pre-summed pixel-independent offset terms.
    const_term: f32,
    /// Combined linear coefficient on `det = log_y - base`.
    det_weight: f32,
}

impl SceneStats {
    fn from_log_map(log_map: &[f32], outside: Option<&[bool]>, hs_compress: f32) -> Self {
        let mut sorted: Vec<f32> = match outside {
            Some(mask) => log_map
                .iter()
                .zip(mask)
                .filter_map(|(&v, &out)| {
                    (!out).then_some(if v.is_finite() { v } else { LOG_FLOOR })
                })
                .collect(),
            None => Vec::new(),
        };
        if sorted.is_empty() {
            sorted = log_map
                .iter()
                .copied()
                .map(|v| if v.is_finite() { v } else { LOG_FLOOR })
                .collect();
        }
        let q999 = quantile_in_place(&mut sorted, 0.999);
        let q99 = quantile_in_place(&mut sorted, 0.99);
        let q90 = quantile_in_place(&mut sorted, 0.90);
        let q50 = quantile_in_place(&mut sorted, 0.50);
        let q10 = quantile_in_place(&mut sorted, 0.10);
        let q01 = quantile_in_place(&mut sorted, 0.01);

        let span = (q90 - q10).max(0.5);
        let span_raw = (q99 - q01).clamp(0., MAX_SPAN_RAW);
        let nonflat = (span_raw / 0.5).tanh();
        let inv_z_scale = 1. / (span * 0.5).max(1.0);
        let c = hs_compress.clamp(0., 2.);
        let const_term = WEIGHTS[7] * (q999 - q99) + WEIGHTS[13] * (c * nonflat);
        let det_weight = WEIGHTS[10] + WEIGHTS[11] * c;
        Self {
            q01,
            q10,
            q50,
            q90,
            q99,
            q999,
            span_raw,
            inv_z_scale,
            nonflat,
            hs_compress: c,
            const_term,
            det_weight,
        }
    }

    #[inline]
    fn eval_delta(&self, base: f32, det: f32) -> f32 {
        let _ = self.q999; // folded into `const_term`
        let z50 = ((base - self.q50) * self.inv_z_scale)
            .clamp(-10., 10.)
            .tanh();
        let d = WEIGHTS[0] * (base - self.q01)
            + WEIGHTS[1] * (base - self.q10)
            + WEIGHTS[2] * (base - self.q50)
            + WEIGHTS[3] * (base - self.q90)
            + WEIGHTS[4] * (base - self.q99)
            + WEIGHTS[5] * (z50 * self.nonflat)
            + WEIGHTS[6] * (z50 * self.span_raw)
            + WEIGHTS[8] * (base.max(0.) * self.nonflat)
            + WEIGHTS[9] * ((base - 1.).max(0.) * self.nonflat)
            + self.det_weight * det
            + WEIGHTS[12] * ((base - self.q50) * self.hs_compress)
            + self.const_term;
        d.clamp(-DELTA_LIMIT, DELTA_LIMIT)
    }
}

/// Linear-interpolated quantile `q ∈ [0, 1]` matching NumPy's default method, mutating `buf`
/// via `select_nth_unstable_by`.
fn quantile_in_place(buf: &mut [f32], q: f32) -> f32 {
    if buf.is_empty() {
        return LOG_FLOOR;
    }
    let last = buf.len() - 1;
    let pos = (q.clamp(0., 1.) as f64) * (last as f64);
    let lo = (pos.floor() as usize).min(last);
    let hi = (pos.ceil() as usize).min(last);
    let frac = (pos - lo as f64) as f32;
    let (_, lo_val, right) = buf.select_nth_unstable_by(lo, f32::total_cmp);
    let lo_v = *lo_val;
    if hi == lo {
        return lo_v;
    }
    let hi_v = right.iter().copied().min_by(f32::total_cmp).unwrap_or(lo_v);
    lo_v + (hi_v - lo_v) * frac
}

/// Builds the whole-photo log2 luminance map of `master` at most [`MAP_EDGE`] on the long
/// edge, returning `(log_map, map_outside, map_w, map_h, downsampled)`.
///
/// When `outside` is present, each downsampled cell averages only its inside pixels (if
/// any) and `map_outside` marks cells containing no inside pixels so [`SceneStats`]
/// excludes uncovered canvas borders.
fn build_log_map(
    master: &Rendered,
    outside: Option<&[bool]>,
) -> (Vec<f32>, Option<Vec<bool>>, usize, usize, bool) {
    let (w, h) = (master.width as usize, master.height as usize);
    let edge = w.max(h);
    if edge <= MAP_EDGE as usize {
        let log_map: Vec<f32> = master
            .pixels
            .par_iter()
            .map(|&p| prophoto_luma(p).max(LUM_FLOOR).log2())
            .collect();
        return (log_map, outside.map(|m| m.to_vec()), w, h, false);
    }
    let scale = MAP_EDGE as f64 / edge as f64;
    let mw = (w as f64 * scale).round().max(1.) as usize;
    let mh = (h as f64 * scale).round().max(1.) as usize;
    let xs: Vec<usize> = (0..=mw).map(|i| i * w / mw).collect();
    let ys: Vec<usize> = (0..=mh).map(|j| j * h / mh).collect();
    let mut log_map = vec![LOG_FLOOR; mw * mh];
    let mut map_outside = outside.map(|_| vec![false; mw * mh]);
    match (outside, map_outside.as_mut()) {
        (Some(mask), Some(dst_mask)) => {
            log_map
                .par_chunks_exact_mut(mw)
                .zip(dst_mask.par_chunks_exact_mut(mw))
                .enumerate()
                .for_each(|(my, (dst, dst_out))| {
                    let y0 = ys[my];
                    let y1 = ys[my + 1].max(y0 + 1).min(h);
                    for mx in 0..mw {
                        let x0 = xs[mx];
                        let x1 = xs[mx + 1].max(x0 + 1).min(w);
                        let mut inside_sum = 0.0f64;
                        let mut inside_count = 0usize;
                        let mut all_sum = 0.0f64;
                        let mut all_count = 0usize;
                        for y in y0..y1 {
                            let row = &master.pixels[y * w + x0..y * w + x1];
                            let mrow = &mask[y * w + x0..y * w + x1];
                            for (&p, &is_out) in row.iter().zip(mrow) {
                                let yv = prophoto_luma(p) as f64;
                                all_sum += yv;
                                all_count += 1;
                                if !is_out {
                                    inside_sum += yv;
                                    inside_count += 1;
                                }
                            }
                        }
                        let mean = if inside_count > 0 {
                            dst_out[mx] = false;
                            (inside_sum / inside_count as f64) as f32
                        } else {
                            dst_out[mx] = true;
                            (all_sum / all_count.max(1) as f64) as f32
                        };
                        dst[mx] = mean.max(LUM_FLOOR).log2();
                    }
                });
        }
        _ => {
            log_map
                .par_chunks_exact_mut(mw)
                .enumerate()
                .for_each(|(my, dst)| {
                    let y0 = ys[my];
                    let y1 = ys[my + 1].max(y0 + 1).min(h);
                    for mx in 0..mw {
                        let x0 = xs[mx];
                        let x1 = xs[mx + 1].max(x0 + 1).min(w);
                        let mut sum = 0.0f64;
                        for y in y0..y1 {
                            let row = &master.pixels[y * w + x0..y * w + x1];
                            for &p in row {
                                sum += prophoto_luma(p) as f64;
                            }
                        }
                        let count = ((x1 - x0) * (y1 - y0)) as f64;
                        let mean = (sum / count) as f32;
                        dst[mx] = mean.max(LUM_FLOOR).log2();
                    }
                });
        }
    }
    (log_map, map_outside, mw, mh, true)
}

/// Bilinear lookup into a `w` × `h` grid at pixel-center coordinates `(gx, gy)`.
#[inline]
fn sample_bilinear(grid: &[f32], w: usize, h: usize, gx: f32, gy: f32) -> f32 {
    let x = gx.clamp(0., (w - 1) as f32);
    let y = gy.clamp(0., (h - 1) as f32);
    let x0 = x as usize;
    let y0 = y as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let r0 = y0 * w;
    let r1 = y1 * w;
    let top = grid[r0 + x0] + (grid[r0 + x1] - grid[r0 + x0]) * fx;
    let bot = grid[r1 + x0] + (grid[r1 + x1] - grid[r1 + x0]) * fx;
    top + (bot - top) * fy
}

/// Applies the ProPhoto RGB flat-field compression curve with `blend` (`-1..=1`, default `0`)
/// to a single locally gained linear ProPhoto pixel `loc`.
#[inline]
fn apply_prophoto_blend(loc: [f32; 3], blend: f32) -> [f32; 3] {
    let y_loc = OutputSpace::ProPhoto.luminance(loc);
    let p_lum = if y_loc > 1e-12 {
        let ratio = flat_curve(y_loc) / y_loc;
        [loc[0] * ratio, loc[1] * ratio, loc[2] * ratio]
    } else {
        [0.; 3]
    };
    let lo = loc[0].min(loc[1]).min(loc[2]);
    let hi = loc[0].max(loc[1]).max(loc[2]);
    let fhi = flat_curve(hi);
    let p_rgb = if hi - lo < 1e-9 {
        [fhi; 3]
    } else {
        let flo = flat_curve(lo);
        let scale = (fhi - flo) / (hi - lo);
        [
            flo + (loc[0] - lo) * scale,
            flo + (loc[1] - lo) * scale,
            flo + (loc[2] - lo) * scale,
        ]
    };
    let t = 0.5 * (blend.clamp(-1., 1.) + 1.);
    [
        p_rgb[0] + (p_lum[0] - p_rgb[0]) * t,
        p_rgb[1] + (p_lum[1] - p_rgb[1]) * t,
        p_rgb[2] + (p_lum[2] - p_rgb[2]) * t,
    ]
}

/// Reusable whole-photo tone-map plan built from a whole-photo pre-limit HDR master
/// (typically `<= 512 px` on the long edge), enabling seam-free 100% region and drag
/// previews that match the whole-photo export's global quantiles and local Laplacian base.
#[derive(Clone)]
pub(crate) struct SdrToneMapPlan {
    stats: SceneStats,
    mw: usize,
    mh: usize,
    a_map: Vec<f32>,
    b_map: Vec<f32>,
    blend: f32,
    sdr_tone: Option<SdrRenditionTone>,
}

/// Effective `crs:SDRBlend` in Camera Raw SDR mode: respects
/// [`crate::model::hdr::SdrRendition::unrendered_for`]'s all-or-nothing rule so an edit
/// with an unrendered SDR slider (such as `SDRClarity` or an out-of-range luminance
/// slider) applies none of the SDR rendition sliders, matching the Basic panel note.
fn effective_sdr_blend(sdr: &crate::model::hdr::SdrRendition) -> f32 {
    if sdr
        .unrendered_for(crate::model::hdr::SdrRenditionMode::CameraRaw)
        .is_some()
    {
        0.0
    } else {
        sdr.blend.clamp(-1., 1.)
    }
}

impl SdrToneMapPlan {
    /// Builds a reusable tone-map plan from a whole-photo pre-limit HDR master.
    pub(crate) fn from_master(
        master: &Rendered,
        resolved: &Recipe,
        outside: Option<&[bool]>,
        cancel: Cancel<'_>,
    ) -> Result<Self> {
        let (w, h) = (master.width as usize, master.height as usize);
        ensure!(
            w > 0 && h > 0 && master.pixels.len() == w * h,
            "Invalid HDR master buffer for SDR tone mapping"
        );
        ensure!(
            outside.is_none_or(|mask| mask.len() == w * h),
            "Outside-photo mask does not match HDR master dimensions"
        );
        cancel.check("Render superseded")?;

        let (log_map, map_outside, mw, mh, _downsampled) = build_log_map(master, outside);
        cancel.check("Render superseded")?;

        let base_map = laplacian_base_cpu(&log_map, mw, mh);
        cancel.check("Render superseded")?;

        let hs_compress = ((-resolved.highlights).max(0.) + resolved.shadows.max(0.)).clamp(0., 2.);
        let stats = SceneStats::from_log_map(&log_map, map_outside.as_deref(), hs_compress);
        let (a_map, b_map) = guided_upsample_ab(&log_map, &base_map, mw, mh);
        cancel.check("Render superseded")?;

        Ok(Self {
            stats,
            mw,
            mh,
            a_map,
            b_map,
            blend: effective_sdr_blend(&resolved.hdr.sdr),
            sdr_tone: SdrRenditionTone::new_ignoring_blend(&resolved.hdr.sdr),
        })
    }

    /// Applies this whole-photo plan to a sub-rectangle `region = [rx, ry, rw, rh]` inside
    /// `full = [fw, fh]` (where `src` may be rendered at full resolution `rw × rh` or reduced
    /// for a drag preview), producing encoded sRGB (white outside photo) and/or encoded
    /// ProPhoto (NaN outside photo, for Melissa RGB judging and threshold views) in one pass.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_subrect_pair(
        &self,
        src: &Rendered,
        region: [u32; 4],
        full: [u32; 2],
        need_srgb: bool,
        need_prophoto: bool,
        outside: Option<&[bool]>,
        cancel: Cancel<'_>,
    ) -> Result<(Option<Rendered>, Option<Rendered>)> {
        let (w, h) = (src.width as usize, src.height as usize);
        ensure!(
            w > 0 && h > 0 && src.pixels.len() == w * h,
            "Invalid HDR master region buffer for SDR tone mapping"
        );
        ensure!(
            outside.is_none_or(|mask| mask.len() == w * h),
            "Outside-photo mask does not match HDR region dimensions"
        );
        cancel.check("Render superseded")?;

        let [rx, ry, rw, rh] = region;
        let [fw, fh] = full;
        let step_x = rw as f32 / w as f32;
        let step_y = rh as f32 / h as f32;
        let sx = self.mw as f32 / fw.max(1) as f32;
        let sy = self.mh as f32 / fh.max(1) as f32;

        let mut srgb_pixels = need_srgb.then(|| vec![[0f32; 3]; w * h]);
        let mut pro_pixels = need_prophoto.then(|| vec![[0f32; 3]; w * h]);

        match (srgb_pixels.as_mut(), pro_pixels.as_mut()) {
            (Some(srgb), Some(pro)) => {
                srgb.par_chunks_exact_mut(w)
                    .zip(pro.par_chunks_exact_mut(w))
                    .enumerate()
                    .for_each(|(y, (srgb_row, pro_row))| {
                        if cancel.is_cancelled() {
                            return;
                        }
                        let src_row = &src.pixels[y * w..(y + 1) * w];
                        let out_row = outside.map(|mask| &mask[y * w..(y + 1) * w]);
                        let fy = ry as f32 + (y as f32 + 0.5) * step_y;
                        let gy = fy * sy - 0.5;
                        for x in 0..w {
                            if out_row.is_some_and(|row| row[x]) {
                                srgb_row[x] = [1.0; 3];
                                pro_row[x] = [f32::NAN; 3];
                                continue;
                            }
                            let fx = rx as f32 + (x as f32 + 0.5) * step_x;
                            let gx = fx * sx - 0.5;
                            let out_pro = self.map_pixel(src_row[x], gx, gy);
                            srgb_row[x] =
                                finish_space(out_pro, self.sdr_tone.as_ref(), OutputSpace::Srgb);
                            pro_row[x] = finish_space(
                                out_pro,
                                self.sdr_tone.as_ref(),
                                OutputSpace::ProPhoto,
                            );
                        }
                    });
            }
            (Some(srgb), None) => {
                srgb.par_chunks_exact_mut(w)
                    .enumerate()
                    .for_each(|(y, dst_row)| {
                        if cancel.is_cancelled() {
                            return;
                        }
                        let src_row = &src.pixels[y * w..(y + 1) * w];
                        let out_row = outside.map(|mask| &mask[y * w..(y + 1) * w]);
                        let fy = ry as f32 + (y as f32 + 0.5) * step_y;
                        let gy = fy * sy - 0.5;
                        for x in 0..w {
                            if out_row.is_some_and(|row| row[x]) {
                                dst_row[x] = [1.0; 3];
                                continue;
                            }
                            let fx = rx as f32 + (x as f32 + 0.5) * step_x;
                            let gx = fx * sx - 0.5;
                            let out_pro = self.map_pixel(src_row[x], gx, gy);
                            dst_row[x] =
                                finish_space(out_pro, self.sdr_tone.as_ref(), OutputSpace::Srgb);
                        }
                    });
            }
            (None, Some(pro)) => {
                pro.par_chunks_exact_mut(w)
                    .enumerate()
                    .for_each(|(y, dst_row)| {
                        if cancel.is_cancelled() {
                            return;
                        }
                        let src_row = &src.pixels[y * w..(y + 1) * w];
                        let out_row = outside.map(|mask| &mask[y * w..(y + 1) * w]);
                        let fy = ry as f32 + (y as f32 + 0.5) * step_y;
                        let gy = fy * sy - 0.5;
                        for x in 0..w {
                            if out_row.is_some_and(|row| row[x]) {
                                dst_row[x] = [f32::NAN; 3];
                                continue;
                            }
                            let fx = rx as f32 + (x as f32 + 0.5) * step_x;
                            let gx = fx * sx - 0.5;
                            let out_pro = self.map_pixel(src_row[x], gx, gy);
                            dst_row[x] = finish_space(
                                out_pro,
                                self.sdr_tone.as_ref(),
                                OutputSpace::ProPhoto,
                            );
                        }
                    });
            }
            (None, None) => {}
        }
        cancel.check("Render superseded")?;

        Ok((
            srgb_pixels.map(|pixels| Rendered {
                width: src.width,
                height: src.height,
                pixels,
            }),
            pro_pixels.map(|pixels| Rendered {
                width: src.width,
                height: src.height,
                pixels,
            }),
        ))
    }

    #[inline]
    fn map_pixel(&self, raw: [f32; 3], gx: f32, gy: f32) -> [f32; 3] {
        let clean = sanitize_prophoto(raw);
        let lum = OutputSpace::ProPhoto.luminance(clean).max(LUM_FLOOR);
        let log_y = lum.log2();
        let a = sample_bilinear(&self.a_map, self.mw, self.mh, gx, gy);
        let b = sample_bilinear(&self.b_map, self.mw, self.mh, gx, gy);
        let base = a * log_y + b;
        let delta = self.stats.eval_delta(base, log_y - base);
        let gain = delta.exp2();
        let loc = [clean[0] * gain, clean[1] * gain, clean[2] * gain];
        apply_prophoto_blend(loc, self.blend)
    }
}

/// Applies optional `sdr_tone` and encodes a tone-mapped linear ProPhoto pixel `out_pro`
/// into `space`.
#[inline]
fn finish_space(
    mut out_pro: [f32; 3],
    sdr_tone: Option<&SdrRenditionTone>,
    space: OutputSpace,
) -> [f32; 3] {
    match space {
        OutputSpace::ProPhoto => {
            if let Some(tone) = sdr_tone {
                let s = tone.scale(OutputSpace::ProPhoto.luminance(out_pro));
                out_pro = [out_pro[0] * s, out_pro[1] * s, out_pro[2] * s];
            }
            out_pro.map(|v| OutputSpace::ProPhoto.encode(v.clamp(0., 1.)))
        }
        OutputSpace::Srgb | OutputSpace::AdobeRgb => {
            let mut lin_srgb = mul(PRO_TO_RGB, out_pro);
            if let Some(tone) = sdr_tone {
                lin_srgb = tone.apply(lin_srgb);
            }
            space.from_srgb_linear(lin_srgb)
        }
    }
}

/// Tone-maps a whole-photo pre-limit HDR master into encoded sRGB (white outside photo)
/// and/or encoded ProPhoto (NaN outside photo, for Melissa RGB judging and threshold
/// views) in a single pass.
pub(crate) fn tone_map_hdr_to_sdr_pair(
    master: &Rendered,
    resolved: &Recipe,
    need_srgb: bool,
    need_prophoto: bool,
    outside: Option<&[bool]>,
    cancel: Cancel<'_>,
) -> Result<(Option<Rendered>, Option<Rendered>)> {
    let (w, h) = (master.width as usize, master.height as usize);
    ensure!(
        w > 0 && h > 0 && master.pixels.len() == w * h,
        "Invalid HDR master buffer for SDR tone mapping"
    );
    ensure!(
        outside.is_none_or(|mask| mask.len() == w * h),
        "Outside-photo mask does not match HDR master dimensions"
    );
    cancel.check("Render superseded")?;

    let (log_map, map_outside, mw, mh, downsampled) = build_log_map(master, outside);
    cancel.check("Render superseded")?;

    let base_map = laplacian_base_cpu(&log_map, mw, mh);
    cancel.check("Render superseded")?;

    let hs_compress = ((-resolved.highlights).max(0.) + resolved.shadows.max(0.)).clamp(0., 2.);
    let stats = SceneStats::from_log_map(&log_map, map_outside.as_deref(), hs_compress);
    let upsample = downsampled.then(|| guided_upsample_ab(&log_map, &base_map, mw, mh));
    cancel.check("Render superseded")?;

    let blend = effective_sdr_blend(&resolved.hdr.sdr);
    let sdr_tone = SdrRenditionTone::new_ignoring_blend(&resolved.hdr.sdr);
    let sx = mw as f32 / w as f32;
    let sy = mh as f32 / h as f32;

    let mut srgb_pixels = need_srgb.then(|| vec![[0f32; 3]; w * h]);
    let mut pro_pixels = need_prophoto.then(|| vec![[0f32; 3]; w * h]);

    let map_px = |raw: [f32; 3], x: usize, y: usize, gy: f32| -> [f32; 3] {
        let clean = sanitize_prophoto(raw);
        let lum = OutputSpace::ProPhoto.luminance(clean).max(LUM_FLOOR);
        let log_y = lum.log2();
        let base = match &upsample {
            Some((a_map, b_map)) => {
                let gx = (x as f32 + 0.5) * sx - 0.5;
                let a = sample_bilinear(a_map, mw, mh, gx, gy);
                let b = sample_bilinear(b_map, mw, mh, gx, gy);
                a * log_y + b
            }
            None => base_map[y * w + x],
        };
        let delta = stats.eval_delta(base, log_y - base);
        let gain = delta.exp2();
        let loc = [clean[0] * gain, clean[1] * gain, clean[2] * gain];
        apply_prophoto_blend(loc, blend)
    };

    match (srgb_pixels.as_mut(), pro_pixels.as_mut()) {
        (Some(srgb), Some(pro)) => {
            srgb.par_chunks_exact_mut(w)
                .zip(pro.par_chunks_exact_mut(w))
                .enumerate()
                .for_each(|(y, (srgb_row, pro_row))| {
                    if cancel.is_cancelled() {
                        return;
                    }
                    let src_row = &master.pixels[y * w..(y + 1) * w];
                    let out_row = outside.map(|mask| &mask[y * w..(y + 1) * w]);
                    let gy = (y as f32 + 0.5) * sy - 0.5;
                    for x in 0..w {
                        if out_row.is_some_and(|row| row[x]) {
                            srgb_row[x] = [1.0; 3];
                            pro_row[x] = [f32::NAN; 3];
                            continue;
                        }
                        let out_pro = map_px(src_row[x], x, y, gy);
                        srgb_row[x] = finish_space(out_pro, sdr_tone.as_ref(), OutputSpace::Srgb);
                        pro_row[x] =
                            finish_space(out_pro, sdr_tone.as_ref(), OutputSpace::ProPhoto);
                    }
                });
        }
        (Some(srgb), None) => {
            srgb.par_chunks_exact_mut(w)
                .enumerate()
                .for_each(|(y, dst_row)| {
                    if cancel.is_cancelled() {
                        return;
                    }
                    let src_row = &master.pixels[y * w..(y + 1) * w];
                    let out_row = outside.map(|mask| &mask[y * w..(y + 1) * w]);
                    let gy = (y as f32 + 0.5) * sy - 0.5;
                    for x in 0..w {
                        if out_row.is_some_and(|row| row[x]) {
                            dst_row[x] = [1.0; 3];
                            continue;
                        }
                        let out_pro = map_px(src_row[x], x, y, gy);
                        dst_row[x] = finish_space(out_pro, sdr_tone.as_ref(), OutputSpace::Srgb);
                    }
                });
        }
        (None, Some(pro)) => {
            pro.par_chunks_exact_mut(w)
                .enumerate()
                .for_each(|(y, dst_row)| {
                    if cancel.is_cancelled() {
                        return;
                    }
                    let src_row = &master.pixels[y * w..(y + 1) * w];
                    let out_row = outside.map(|mask| &mask[y * w..(y + 1) * w]);
                    let gy = (y as f32 + 0.5) * sy - 0.5;
                    for x in 0..w {
                        if out_row.is_some_and(|row| row[x]) {
                            dst_row[x] = [f32::NAN; 3];
                            continue;
                        }
                        let out_pro = map_px(src_row[x], x, y, gy);
                        dst_row[x] =
                            finish_space(out_pro, sdr_tone.as_ref(), OutputSpace::ProPhoto);
                    }
                });
        }
        (None, None) => {}
    }
    cancel.check("Render superseded")?;

    Ok((
        srgb_pixels.map(|pixels| Rendered {
            width: master.width,
            height: master.height,
            pixels,
        }),
        pro_pixels.map(|pixels| Rendered {
            width: master.width,
            height: master.height,
            pixels,
        }),
    ))
}

/// Tone-maps an unclipped pre-limit HDR master (`master`: linear ProPhoto RGB, 1 = graphics
/// white) into a finished SDR [`Rendered`] buffer encoded in `space`.
pub(crate) fn tone_map_hdr_to_sdr_rendered(
    master: &Rendered,
    resolved: &Recipe,
    space: OutputSpace,
    outside: Option<&[bool]>,
    cancel: Cancel<'_>,
) -> Result<Rendered> {
    let (w, h) = (master.width as usize, master.height as usize);
    ensure!(
        w > 0 && h > 0 && master.pixels.len() == w * h,
        "Invalid HDR master buffer for SDR tone mapping"
    );
    ensure!(
        outside.is_none_or(|mask| mask.len() == w * h),
        "Outside-photo mask does not match HDR master dimensions"
    );
    cancel.check("Render superseded")?;

    let (log_map, map_outside, mw, mh, downsampled) = build_log_map(master, outside);
    cancel.check("Render superseded")?;

    let base_map = laplacian_base_cpu(&log_map, mw, mh);
    cancel.check("Render superseded")?;

    let hs_compress = ((-resolved.highlights).max(0.) + resolved.shadows.max(0.)).clamp(0., 2.);
    let stats = SceneStats::from_log_map(&log_map, map_outside.as_deref(), hs_compress);
    let upsample = downsampled.then(|| guided_upsample_ab(&log_map, &base_map, mw, mh));
    cancel.check("Render superseded")?;

    let blend = effective_sdr_blend(&resolved.hdr.sdr);
    let sdr_tone = SdrRenditionTone::new_ignoring_blend(&resolved.hdr.sdr);
    let sx = mw as f32 / w as f32;
    let sy = mh as f32 / h as f32;

    let mut out_pixels = vec![[0f32; 3]; w * h];
    out_pixels
        .par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, dst_row)| {
            if cancel.is_cancelled() {
                return;
            }
            let src_row = &master.pixels[y * w..(y + 1) * w];
            let out_row = outside.map(|mask| &mask[y * w..(y + 1) * w]);
            let gy = (y as f32 + 0.5) * sy - 0.5;
            for x in 0..w {
                if out_row.is_some_and(|row| row[x]) {
                    dst_row[x] = [1.0; 3];
                    continue;
                }
                let clean = sanitize_prophoto(src_row[x]);
                let lum = OutputSpace::ProPhoto.luminance(clean).max(LUM_FLOOR);
                let log_y = lum.log2();
                let base = match &upsample {
                    Some((a_map, b_map)) => {
                        let gx = (x as f32 + 0.5) * sx - 0.5;
                        let a = sample_bilinear(a_map, mw, mh, gx, gy);
                        let b = sample_bilinear(b_map, mw, mh, gx, gy);
                        a * log_y + b
                    }
                    None => base_map[y * w + x],
                };
                let delta = stats.eval_delta(base, log_y - base);
                let gain = delta.exp2();
                let loc = [clean[0] * gain, clean[1] * gain, clean[2] * gain];
                let out_pro = apply_prophoto_blend(loc, blend);
                dst_row[x] = finish_space(out_pro, sdr_tone.as_ref(), space);
            }
        });
    cancel.check("Render superseded")?;

    Ok(Rendered {
        width: master.width,
        height: master.height,
        pixels: out_pixels,
    })
}

/// Tone-maps an unclipped pre-limit HDR master (`master`: linear ProPhoto RGB, 1 = graphics
/// white) into a finished SDR [`ExportImage`] encoded in `space`.
///
/// `resolved` is the photo's resolved HDR recipe (`Recipe::resolved_hdr`), from which this
/// stage reads `highlights`, `shadows` (for the bounded compression scalar), and `hdr.sdr`
/// (`blend` natively in ProPhoto RGB, plus any measured luminance sliders via
/// [`SdrRenditionTone::new_ignoring_blend`]).
///
/// When `outside` is `Some`, uncovered canvas pixels (`outside[i] == true`) are excluded
/// from whole-photo scene quantiles and written as encoded white (`[1.0; 3]`), matching
/// SDR exports.
pub(crate) fn tone_map_hdr_to_sdr(
    master: &Rendered,
    resolved: &Recipe,
    space: OutputSpace,
    outside: Option<&[bool]>,
    cancel: Cancel<'_>,
) -> Result<ExportImage> {
    let rendered = tone_map_hdr_to_sdr_rendered(master, resolved, space, outside, cancel)?;
    Ok(ExportImage::rendered_in(rendered, space))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::srgb_decode;

    fn gray_master(width: u32, height: u32, fill: impl Fn(u32, u32) -> f32) -> Rendered {
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                let v = fill(x, y);
                pixels.push([v; 3]);
            }
        }
        Rendered {
            width,
            height,
            pixels,
        }
    }

    fn default_hdr_recipe() -> Recipe {
        let mut r = Recipe::default();
        r.hdr.enabled = true;
        r
    }

    /// Flat uniform fields map through `f_flat` directly with zero spatial shift, matching
    /// ACR 19.0.1's flat-field curve (`0.18 -> 0.1400`, `1.0 -> 0.5457`, `4.0 -> 0.8873`,
    /// `8.0 -> 1.0`).
    #[test]
    fn flat_fields_match_measured_curve_with_zero_shift() -> Result<()> {
        let r = default_hdr_recipe();
        for (input, expected_lin) in [
            (0.05, 0.037_6),
            (0.18, 0.140_0),
            (1.00, 0.545_7),
            (4.00, 0.887_3),
            (8.00, 1.000_0),
            (16.0, 1.000_0),
        ] {
            let m = gray_master(64, 64, |_, _| input);
            let out = tone_map_hdr_to_sdr(&m, &r, OutputSpace::Srgb, None, Cancel::NEVER)?;
            let px = out.pixels()[32 * 64 + 32];
            let got_lin = srgb_decode(px[1]);
            assert!(
                (got_lin - expected_lin).abs() < 0.002,
                "input={input}: got={got_lin:.5}, expected={expected_lin:.5}"
            );
            assert!(
                (px[0] - px[1]).abs() < 1e-5 && (px[1] - px[2]).abs() < 1e-5,
                "neutral stayed neutral: {px:?}"
            );
        }
        Ok(())
    }

    /// Sharp step edges (`0.18 | 4.0`) produce zero dark-halo overshoot and stay scale
    /// invariant across `256`, `512`, and `1024 px` (exercising both direct 512 px and
    /// 3×3 guided-upsampled paths).
    #[test]
    fn sharp_step_is_halo_free_and_scale_invariant() -> Result<()> {
        let r = default_hdr_recipe();
        let fracs = [0.10, 0.30, 0.48, 0.52, 0.70, 0.90];
        let mut profiles = Vec::new();
        for sz in [256u32, 512, 1024] {
            let m = gray_master(sz, sz, |x, _| if x < sz / 2 { 0.18 } else { 4.0 });
            let out = tone_map_hdr_to_sdr(&m, &r, OutputSpace::Srgb, None, Cancel::NEVER)?;
            let row = &out.pixels()[(sz / 2) as usize * sz as usize..][..sz as usize];
            let lin = |x: usize| srgb_decode(row[x][1]).max(1e-6);
            let left_far = lin((sz / 8) as usize);
            let near_start = (sz / 2 - (sz / 128).max(2)) as usize;
            let near_end = (sz / 2 - 1) as usize;
            for x in near_start..near_end {
                let dark_overshoot_ev = (left_far / lin(x)).log2().max(0.);
                assert!(
                    dark_overshoot_ev < 0.02,
                    "sz={sz} x={x}: dark halo overshoot {dark_overshoot_ev:.4} EV"
                );
            }
            let prof: Vec<f32> = fracs
                .iter()
                .map(|&f| lin((f * sz as f32).round() as usize))
                .collect();
            profiles.push(prof);
        }
        // Compare 256 and 1024 against 512 at the same fractional positions.
        for other in [&profiles[0], &profiles[2]] {
            for (a, b) in other.iter().zip(&profiles[1]) {
                let diff_ev = (a / b).log2().abs();
                assert!(
                    diff_ev < 0.02,
                    "scale diff {diff_ev:.4} EV ({a:.4} vs {b:.4})"
                );
            }
        }
        Ok(())
    }

    /// `SDRBlend = 0` is the exact 50/50 linear blend of `SDRBlend = -100` (`RGBTone`) and
    /// `SDRBlend = +100` (pure luminance ratio) in linear ProPhoto RGB, and wide-gamut
    /// ProPhoto colors survive ProPhoto exports without sRGB gamut clipping.
    #[test]
    fn sdr_blend_is_exact_linear_blend_in_prophoto() -> Result<()> {
        let m = Rendered {
            width: 32,
            height: 32,
            // Wide-gamut ProPhoto green at Y ≈ 1.0 (negative red in sRGB).
            pixels: vec![[0.2029, 1.3530, 0.2029]; 32 * 32],
        };
        let render_blend = |blend: f32| -> Result<[f32; 3]> {
            let mut r = default_hdr_recipe();
            r.hdr.sdr.blend = blend;
            let out = tone_map_hdr_to_sdr(&m, &r, OutputSpace::ProPhoto, None, Cancel::NEVER)?;
            let enc = out.pixels()[16 * 32 + 16];
            Ok(enc.map(|v| OutputSpace::ProPhoto.decode(v)))
        };
        let bm = render_blend(-1.0)?;
        let b0 = render_blend(0.0)?;
        let bp = render_blend(1.0)?;
        for c in 0..3 {
            let mid = 0.5 * (bm[c] + bp[c]);
            assert!(
                (b0[c] - mid).abs() < 1e-4,
                "ch {c}: b0={} vs mid={mid} (bm={}, bp={})",
                b0[c],
                bm[c],
                bp[c]
            );
        }
        // Blend -100 desaturates relative to Blend +100 (raises min channel, lowers max).
        assert!(bm[0] > bp[0] + 0.02 && bm[1] < bp[1] - 0.05);
        Ok(())
    }

    /// `SDRBrightness` composes with `SDRBlend` on the Camera Raw path (even when `blend`
    /// is non-zero, which `SdrRendition::unrendered` gates on the HDR-off path).
    #[test]
    fn sdr_luminance_sliders_compose_with_native_blend() -> Result<()> {
        let m = gray_master(32, 32, |_, _| 0.18);
        let mut base_r = default_hdr_recipe();
        base_r.hdr.sdr.blend = 0.5;
        let base_out = tone_map_hdr_to_sdr(&m, &base_r, OutputSpace::Srgb, None, Cancel::NEVER)?;
        let mut bright_r = base_r;
        bright_r.hdr.sdr.brightness = 0.5;
        let bright_out =
            tone_map_hdr_to_sdr(&m, &bright_r, OutputSpace::Srgb, None, Cancel::NEVER)?;
        let y_base = srgb_decode(base_out.pixels()[0][1]);
        let y_bright = srgb_decode(bright_out.pixels()[0][1]);
        let ev = (y_bright / y_base).log2();
        assert!(
            ev > 0.4 && ev < 0.65,
            "expected ~+0.5 EV lift, got {ev:+.3}"
        );
        Ok(())
    }

    /// `b + eval_delta(b, 0)` stays strictly monotonic across `[-12, +8] EV` (even on
    /// extreme-span linear float masters), huge finite values saturate without overflowing
    /// to `NaN`/black, non-finite/negative pixels stay finite in `[0, 1]`, and outside-photo
    /// pixels stay white without skewing scene statistics.
    #[test]
    fn monotonic_and_safe_on_degenerate_inputs() -> Result<()> {
        let normal_map: Vec<f32> = (0..1000)
            .map(|i| -8.0 + 10.5 * (i as f32 / 999.0))
            .collect();
        // Extreme 30-stop span with narrow midtone IQR (q90 - q10 <= 2.0).
        let mut extreme_map = vec![0.5f32; 1000];
        for v in &mut extreme_map[..20] {
            *v = -10.0;
        }
        for v in &mut extreme_map[980..] {
            *v = 20.0;
        }
        for log_map in [&normal_map, &extreme_map] {
            for hs in [0.0f32, 1.0, 2.0] {
                let stats = SceneStats::from_log_map(log_map, None, hs);
                let mut prev = f32::NEG_INFINITY;
                for step in -120..=80 {
                    let b = step as f32 * 0.1;
                    let y = b + stats.eval_delta(b, 0.);
                    assert!(y > prev, "non-monotonic at hs={hs}, b={b}: {y} <= {prev}");
                    prev = y;
                }
            }
        }
        let mut pixels = vec![[0.18f32; 3]; 16];
        pixels[0] = [f32::NAN, -1.0, f32::INFINITY];
        pixels[1] = [0.0, 0.0, 0.0];
        pixels[2] = [1e38, 1e38, 1e38];
        pixels[3] = [f32::MAX, 0.0, 0.0];
        let m = Rendered {
            width: 4,
            height: 4,
            pixels,
        };
        for space in [
            OutputSpace::Srgb,
            OutputSpace::AdobeRgb,
            OutputSpace::ProPhoto,
        ] {
            let out = tone_map_hdr_to_sdr(&m, &default_hdr_recipe(), space, None, Cancel::NEVER)?;
            assert!(
                out.pixels()
                    .iter()
                    .flatten()
                    .all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
                "non-finite or out-of-range pixel in {space:?}"
            );
            // `[1e38; 3]` saturates to white (never NaN -> black).
            assert!(
                out.pixels()[2].iter().all(|&v| v > 0.99),
                "huge white pixel dropped in {space:?}: {:?}",
                out.pixels()[2]
            );
            // `[f32::MAX, 0, 0]` stays bright red (never NaN -> black).
            assert!(
                out.pixels()[3][0] > 0.9,
                "huge single-channel pixel dropped in {space:?}: {:?}",
                out.pixels()[3]
            );
        }
        // Outside-photo pixels stay exact encoded white and do not alter quantiles.
        let mut bordered = vec![[0.18f32; 3]; 64];
        let mut outside = vec![false; 64];
        for i in 0..16 {
            bordered[i] = [1.0; 3];
            outside[i] = true;
        }
        let bm = Rendered {
            width: 8,
            height: 8,
            pixels: bordered,
        };
        let b_out = tone_map_hdr_to_sdr(
            &bm,
            &default_hdr_recipe(),
            OutputSpace::Srgb,
            Some(&outside),
            Cancel::NEVER,
        )?;
        for i in 0..16 {
            assert_eq!(b_out.pixels()[i], [1.0; 3]);
        }
        assert!(b_out.pixels()[63][1] < 0.8);
        // Cancellation stops promptly.
        let flag = std::sync::atomic::AtomicBool::new(true);
        assert!(
            tone_map_hdr_to_sdr(
                &m,
                &default_hdr_recipe(),
                OutputSpace::Srgb,
                None,
                Cancel::new(&flag)
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn sdr_blend_respects_all_or_nothing_when_clarity_is_set() -> Result<()> {
        let mut pixels = Vec::with_capacity(64 * 48);
        for y in 0..48 {
            for x in 0..64 {
                let v = if x < 32 { 0.15 } else { 2.5 };
                let s = 1.0 + 0.3 * (y as f32 / 48.0);
                pixels.push([v * s, v * 0.6, v * 0.4]);
            }
        }
        let master = Rendered {
            width: 64,
            height: 48,
            pixels,
        };
        let neutral = default_hdr_recipe();
        let mut with_blend = neutral.clone();
        with_blend.hdr.sdr.blend = 0.8;
        let mut with_blend_and_clarity = with_blend.clone();
        with_blend_and_clarity.hdr.sdr.clarity = 0.3;

        let out_neutral =
            tone_map_hdr_to_sdr(&master, &neutral, OutputSpace::Srgb, None, Cancel::NEVER)?;
        let out_blend =
            tone_map_hdr_to_sdr(&master, &with_blend, OutputSpace::Srgb, None, Cancel::NEVER)?;
        let out_both = tone_map_hdr_to_sdr(
            &master,
            &with_blend_and_clarity,
            OutputSpace::Srgb,
            None,
            Cancel::NEVER,
        )?;
        assert_ne!(
            out_neutral.pixels(),
            out_blend.pixels(),
            "SDRBlend alone renders under Camera Raw"
        );
        assert_eq!(
            out_neutral.pixels(),
            out_both.pixels(),
            "adding unrendered SDRClarity zeroes SDRBlend (all-or-nothing contract)"
        );
        Ok(())
    }
}
