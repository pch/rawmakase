//! The local grain contrast filter and sparse candidate extraction, whose
//! 15 × 15 median and Gaussian kernels match SciPy's `ndimage.median_filter`
//! and `ndimage.gaussian_filter` (`mode="reflect"`, `truncate=4.0`) bit-for-bit.
//!
//! For each candidate pixel (confidence ≥ [`CANDIDATE_FLOOR`]), [`extract_candidates`]
//! first replaces pixels with `confidence ≥ MASK_EXCLUDE_THRESHOLD` (dilated by
//! 2 pixels) from their nearest non-dust neighbours so large dust blobs (> 15 px)
//! and dense dust clouds cannot depress their own median background or inflate
//! their own local grain denominator. It then computes `(background - x) / grain`
//! in `f64` inside only the 128 × 128 blocks holding candidates. Full-frame
//! [`contrast`] runs directly on the unmodified intensity for SciPy parity checks.
//! Persisting these sparse `(index, confidence, contrast)` candidates lets the engine
//! re-threshold and re-filter at any Sensitivity in milliseconds without ONNX.
use crate::InferenceError;
use rawmakase_cancel::Cancel;
use rawmakase_inference::runtime::cancelled;
use rayon::prelude::*;

/// The side of the median window.
pub const BACKGROUND: usize = 15;
/// σ of the Gaussian the residual is taken against.
pub const GRAIN_SMOOTH: f64 = 3.;
/// σ of the window the grain deviation is averaged over.
pub const GRAIN_WINDOW: f64 = 8.;
/// Gaussians are cut at this many σ.
pub const TRUNCATE: f64 = 4.;
/// Added to the grain deviation so a flat region never divides by zero.
pub const EPSILON: f64 = 1e-9;
/// Minimum confidence kept in sparse persisted candidate maps so Sensitivity
/// 0..=100 (threshold 0.70 down to 0.30) works from one inference pass.
pub const CANDIDATE_FLOOR: f32 = 0.25;
/// Confidence threshold above which pixels are excluded (with a 2-pixel halo)
/// from background and grain estimation so large dust blobs and dense dust clouds
/// cannot self-contaminate their own contrast score.
pub const MASK_EXCLUDE_THRESHOLD: f32 = 0.50;
const MASK_EXCLUDE_DILATION: usize = 2;
const BLOCK: usize = 128;

/// One candidate pixel with its network confidence and local grain contrast.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    pub index: u32,
    pub confidence: f32,
    pub contrast: f32,
}

/// Extracts all pixels with `confidence >= floor` together with their mask-aware
/// local grain contrast (excluding `confidence >= MASK_EXCLUDE_THRESHOLD` + 2 px
/// halo from background and grain estimation; identical to raw [`contrast`] when
/// no pixel reaches `MASK_EXCLUDE_THRESHOLD`). Returned in strictly increasing
/// `index` order.
///
/// More than `limit` such pixels is an error, raised before any contrast is
/// computed: whoever stores the candidates passes the most it can keep, and a
/// shortened list would change which pixels a later Sensitivity can recover.
/// Stops with [`InferenceError::Cancelled`] once `cancel` is set.
pub fn extract_candidates(
    confidence: &[f32],
    intensity: &[f32],
    width: usize,
    height: usize,
    floor: f32,
    limit: usize,
    cancel: Cancel<'_>,
) -> Result<Vec<Candidate>, InferenceError> {
    let n = frame_size(width, height)?;
    if confidence.len() != n || intensity.len() != n {
        return Err(InferenceError::Failed(format!(
            "confidence ({}) and intensity ({}) are not both {width} × {height}",
            confidence.len(),
            intensity.len()
        )));
    }
    if n > u32::MAX as usize {
        return Err(InferenceError::Failed(format!(
            "a frame of {width} × {height} exceeds 32-bit pixel indices"
        )));
    }
    // Asked before the scan and along it: a cancelled call says so, whatever the
    // frame holds, and not that it has too many candidates.
    cancelled(cancel)?;
    let mut at: Vec<usize> = Vec::new();
    for (i, c) in confidence.iter().enumerate() {
        if i % (1 << 22) == 0 {
            cancelled(cancel)?;
        }
        if *c >= floor {
            if at.len() == limit {
                return Err(InferenceError::Failed(format!(
                    "more than {limit} pixels look like dust, too many to keep"
                )));
            }
            at.push(i);
        }
    }
    cancelled(cancel)?;
    if at.is_empty() {
        return Ok(Vec::new());
    }
    let filled = fill_dust_for_background(confidence, intensity, width, height, cancel)?;
    let bg_frame = Frame {
        values: filled.as_deref().unwrap_or(intensity),
        width,
        height,
    };
    let sample_frame = Frame {
        values: intensity,
        width,
        height,
    };
    let contrasts = sparse_contrast(bg_frame, sample_frame, &at, cancel)?;
    Ok(at
        .into_iter()
        .zip(contrasts)
        .map(|(i, c)| Candidate {
            index: i as u32,
            confidence: confidence[i],
            contrast: c as f32,
        })
        .collect())
}

/// Replaces pixels with `confidence >= MASK_EXCLUDE_THRESHOLD` (dilated by
/// [`MASK_EXCLUDE_DILATION`] pixels) with their nearest non-dust intensity via
/// multi-source BFS, so large dust blobs (> 15 px) and dense dust clouds do not
/// depress the 15 × 15 median background or inflate the σ = 8 grain deviation.
/// Returns `None` when no pixel is excluded (or all pixels are excluded).
fn fill_dust_for_background(
    confidence: &[f32],
    intensity: &[f32],
    width: usize,
    height: usize,
    cancel: Cancel<'_>,
) -> Result<Option<Vec<f32>>, InferenceError> {
    let n = width * height;
    let mut excl = vec![false; n];
    let mut any_excl = false;
    for (i, &c) in confidence.iter().enumerate() {
        if i.is_multiple_of(1 << 22) {
            cancelled(cancel)?;
        }
        if c >= MASK_EXCLUDE_THRESHOLD {
            excl[i] = true;
            any_excl = true;
        }
    }
    if !any_excl {
        return Ok(None);
    }
    // 8-connected dilation by MASK_EXCLUDE_DILATION px so soft dust halos do not inflate grain.
    for _ in 0..MASK_EXCLUDE_DILATION {
        let mut next = excl.clone();
        for y in 0..height {
            if y.is_multiple_of(256) {
                cancelled(cancel)?;
            }
            let y0 = y.saturating_sub(1);
            let y1 = (y + 1).min(height - 1);
            for x in 0..width {
                if !excl[y * width + x] {
                    continue;
                }
                let x0 = x.saturating_sub(1);
                let x1 = (x + 1).min(width - 1);
                for ny in y0..=y1 {
                    let row = ny * width;
                    for nx in x0..=x1 {
                        next[row + nx] = true;
                    }
                }
            }
        }
        excl = next;
    }
    if excl.iter().all(|&e| e) {
        return Ok(None);
    }

    // Multi-source BFS from clean pixels bordering the excluded mask.
    let mut filled = intensity.to_vec();
    let mut queue = std::collections::VecDeque::new();
    for y in 0..height {
        if y.is_multiple_of(256) {
            cancelled(cancel)?;
        }
        let row = y * width;
        for x in 0..width {
            let i = row + x;
            if excl[i] {
                continue;
            }
            let touches_excl = (x > 0 && excl[i - 1])
                || (x + 1 < width && excl[i + 1])
                || (y > 0 && excl[i - width])
                || (y + 1 < height && excl[i + width]);
            if touches_excl {
                queue.push_back(i);
            }
        }
    }
    let mut visited = 0usize;
    while let Some(i) = queue.pop_front() {
        visited += 1;
        if visited.is_multiple_of(1 << 18) {
            cancelled(cancel)?;
        }
        let val = filled[i];
        let x = i % width;
        let y = i / width;
        let neighbors = [
            (x > 0).then(|| i - 1),
            (x + 1 < width).then(|| i + 1),
            (y > 0).then(|| i - width),
            (y + 1 < height).then(|| i + width),
        ];
        for nb in neighbors.into_iter().flatten() {
            if excl[nb] {
                excl[nb] = false;
                filled[nb] = val;
                queue.push_back(nb);
            }
        }
    }
    Ok(Some(filled))
}

/// Full-frame contrast map in `f64` for parity checks and tests.
pub fn contrast(
    intensity: &[f32],
    width: usize,
    height: usize,
) -> Result<Vec<f64>, InferenceError> {
    let n = frame_size(width, height)?;
    if intensity.len() != n {
        return Err(InferenceError::Failed(format!(
            "an image of {} values is not {width} × {height}",
            intensity.len()
        )));
    }
    let frame = Frame {
        values: intensity,
        width,
        height,
    };
    let all: Vec<usize> = (0..n).collect();
    sparse_contrast(frame, frame, &all, Cancel::NEVER)
}

fn frame_size(width: usize, height: usize) -> Result<usize, InferenceError> {
    width
        .checked_mul(height)
        .filter(|n| *n > 0)
        .ok_or_else(|| InferenceError::Failed(format!("a frame of {width} × {height}")))
}

#[derive(Clone, Copy)]
struct Frame<'a> {
    values: &'a [f32],
    width: usize,
    height: usize,
}

impl Frame<'_> {
    fn at(&self, y: usize, x: usize) -> f64 {
        f64::from(self.values[y * self.width + x])
    }
}

/// SciPy's `reflect` index (half-sample symmetric: `d c b a | a b c d | d c b a`).
pub fn reflect(i: isize, n: usize) -> usize {
    if n <= 1 {
        return 0;
    }
    let period = 2 * n as isize;
    let m = i.rem_euclid(period);
    if m >= n as isize {
        (period - 1 - m) as usize
    } else {
        m as usize
    }
}

/// Half of a normalized Gaussian kernel from its centre out, matching SciPy bit for bit.
pub(crate) fn gaussian_kernel(sigma: f64) -> Vec<f64> {
    let radius = (TRUNCATE * sigma + 0.5) as isize;
    let a = -0.5 / (sigma * sigma);
    let full: Vec<f64> = (-radius..=radius)
        .map(|x| (a * (x * x) as f64).exp())
        .collect();
    let sum = 0. + numpy_pairwise_sum(&full);
    full[radius as usize..].iter().map(|v| v / sum).collect()
}

fn numpy_pairwise_sum(a: &[f64]) -> f64 {
    let n = a.len();
    assert!(n <= 128, "longer kernels sum in blocks");
    if n < 8 {
        return a.iter().fold(-0., |s, v| s + v);
    }
    let mut r = [0f64; 8];
    r.copy_from_slice(&a[..8]);
    let whole = n - n % 8;
    let mut i = 8;
    while i < whole {
        for j in 0..8 {
            r[j] += a[i + j];
        }
        i += 8;
    }
    let mut res = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
    for v in &a[whole..] {
        res += v;
    }
    res
}

fn reach(range: std::ops::Range<usize>, radius: usize, n: usize) -> std::ops::Range<usize> {
    let (mut lo, mut hi) = (usize::MAX, 0);
    let r = radius as isize;
    for i in [range.start, range.end - 1] {
        for j in -r..=r {
            let k = reflect(i as isize + j, n);
            lo = lo.min(k);
            hi = hi.max(k);
        }
    }
    lo = lo.min(range.start);
    hi = hi.max(range.end - 1);
    lo..hi + 1
}

struct Patch {
    rows: std::ops::Range<usize>,
    cols: std::ops::Range<usize>,
    values: Vec<f64>,
}

impl Patch {
    fn at(&self, y: usize, x: usize) -> f64 {
        self.values[(y - self.rows.start) * self.cols.len() + (x - self.cols.start)]
    }
}

fn gaussian_patch(
    source: &dyn Fn(usize, usize) -> f64,
    width: usize,
    height: usize,
    rows: std::ops::Range<usize>,
    cols: std::ops::Range<usize>,
    kernel: &[f64],
) -> Patch {
    let radius = kernel.len() - 1;
    let need = reach(cols.clone(), radius, width);
    let mut down = Vec::with_capacity(rows.len() * need.len());
    for y in rows.clone() {
        for x in need.clone() {
            let mut acc = source(y, x) * kernel[0];
            for k in (1..=radius).rev() {
                let above = source(reflect(y as isize - k as isize, height), x);
                let below = source(reflect(y as isize + k as isize, height), x);
                acc += (above + below) * kernel[k];
            }
            down.push(acc);
        }
    }
    let row_len = need.len();
    let mut values = Vec::with_capacity(rows.len() * cols.len());
    for (r, _) in rows.clone().enumerate() {
        let line = &down[r * row_len..(r + 1) * row_len];
        let read = |x: isize| line[reflect(x, width) - need.start];
        for x in cols.clone() {
            let mut acc = line[x - need.start] * kernel[0];
            for k in (1..=radius).rev() {
                acc += (read(x as isize - k as isize) + read(x as isize + k as isize)) * kernel[k];
            }
            values.push(acc);
        }
    }
    Patch { rows, cols, values }
}

fn grain_patch(
    frame: Frame<'_>,
    rows: std::ops::Range<usize>,
    cols: std::ops::Range<usize>,
    smooth_kernel: &[f64],
    window_kernel: &[f64],
) -> Patch {
    let (w, h) = (frame.width, frame.height);
    let window = window_kernel.len() - 1;
    let res_rows = reach(rows.clone(), window, h);
    let res_cols = reach(cols.clone(), window, w);
    let source = |y: usize, x: usize| frame.at(y, x);
    let smooth = gaussian_patch(
        &source,
        w,
        h,
        res_rows.clone(),
        res_cols.clone(),
        smooth_kernel,
    );
    let mut squared = smooth;
    for (r, y) in res_rows.enumerate() {
        for (c, x) in res_cols.clone().enumerate() {
            let i = r * res_cols.len() + c;
            let residual = frame.at(y, x) - squared.values[i];
            squared.values[i] = residual * residual;
        }
    }
    let source = |y: usize, x: usize| squared.at(y, x);
    let mut grain = gaussian_patch(&source, w, h, rows, cols, window_kernel);
    for v in &mut grain.values {
        *v = v.max(0.).sqrt() + EPSILON;
    }
    grain
}

fn background(frame: Frame<'_>, y: usize, x: usize, window: &mut Vec<f64>) -> f64 {
    let half = (BACKGROUND / 2) as isize;
    window.clear();
    for dy in -half..=half {
        let yy = reflect(y as isize + dy, frame.height);
        for dx in -half..=half {
            window.push(frame.at(yy, reflect(x as isize + dx, frame.width)));
        }
    }
    let mid = window.len() / 2;
    *window.select_nth_unstable_by(mid, f64::total_cmp).1
}

/// Candidates between two looks at `cancel` inside a block: a 15 × 15 median each.
const CANCEL_EVERY: usize = 1024;

fn sparse_contrast(
    bg_frame: Frame<'_>,
    sample_frame: Frame<'_>,
    at: &[usize],
    cancel: Cancel<'_>,
) -> Result<Vec<f64>, InferenceError> {
    if at.is_empty() {
        return Ok(Vec::new());
    }
    let smooth_kernel = gaussian_kernel(GRAIN_SMOOTH);
    let window_kernel = gaussian_kernel(GRAIN_WINDOW);
    let (w, h) = (bg_frame.width, bg_frame.height);
    let blocks_across = w.div_ceil(BLOCK);
    let mut by_block: Vec<Vec<usize>> = vec![Vec::new(); blocks_across * h.div_ceil(BLOCK)];
    for (k, i) in at.iter().enumerate() {
        let (y, x) = (i / w, i % w);
        by_block[(y / BLOCK) * blocks_across + x / BLOCK].push(k);
    }
    let answers: Vec<Vec<(usize, f64)>> = by_block
        .par_iter()
        .filter(|ks| !ks.is_empty())
        .map(|ks| {
            cancelled(cancel)?;
            // The grain is filtered over the rectangle the block's candidates
            // span, not the whole block: each value depends on its own
            // neighbourhood alone, so a block with one candidate filters one
            // pixel's worth and gets the same value.
            let (mut rows, mut cols) = (h..0, w..0);
            for &k in ks {
                let (y, x) = (at[k] / w, at[k] % w);
                rows = rows.start.min(y)..rows.end.max(y + 1);
                cols = cols.start.min(x)..cols.end.max(x + 1);
            }
            let grain = grain_patch(bg_frame, rows, cols, &smooth_kernel, &window_kernel);
            let mut window = Vec::with_capacity(BACKGROUND * BACKGROUND);
            let mut answers = Vec::with_capacity(ks.len());
            for chunk in ks.chunks(CANCEL_EVERY) {
                cancelled(cancel)?;
                answers.extend(chunk.iter().map(|&k| {
                    let (y, x) = (at[k] / w, at[k] % w);
                    let bg = background(bg_frame, y, x, &mut window);
                    (k, (bg - sample_frame.at(y, x)) / grain.at(y, x))
                }));
            }
            Ok(answers)
        })
        .collect::<Result<_, InferenceError>>()?;
    let mut out = vec![0f64; at.len()];
    for (k, v) in answers.into_iter().flatten() {
        out[k] = v;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernels_match_scipy_bits() {
        let k3 = gaussian_kernel(3.);
        let k8 = gaussian_kernel(8.);
        assert_eq!((k3.len(), k8.len()), (13, 33));
        let bits = |k: &[f64]| k[..3].iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(
            bits(&k3),
            [0x3fc105a329f98197, 0x3fc01a25f86eb137, 0x3fbb42a57d56c0be]
        );
        assert_eq!(
            bits(&k8),
            [0x3fa98895877538fa, 0x3fa955b74b96ea55, 0x3fa8bf797bf89c2e]
        );
        assert_eq!(reflect(-1, 0), 0);
    }

    #[test]
    fn extract_candidates_matches_full_contrast_when_unmasked() {
        let (w, h) = (64, 48);
        let mut intensity = vec![0.5f32; w * h];
        intensity[24 * w + 32] = 0.1;
        let mut conf = vec![0f32; w * h];
        // Sub-0.50 candidates leave background/grain unmodified, matching full contrast bit for bit.
        conf[24 * w + 32] = 0.45;
        conf[10 * w + 10] = 0.30;
        let full = contrast(&intensity, w, h).unwrap();
        let cands = extract_candidates(
            &conf,
            &intensity,
            w,
            h,
            CANDIDATE_FLOOR,
            usize::MAX,
            Cancel::NEVER,
        )
        .unwrap();
        assert_eq!(cands.len(), 2);
        for c in cands {
            assert_eq!(c.contrast, full[c.index as usize] as f32);
        }
    }

    #[test]
    fn large_dust_blob_does_not_self_contaminate_contrast() {
        let (w, h) = (96, 96);
        // Synthetic noisy film grain around 0.50 ± 0.02
        let mut intensity: Vec<f32> = (0..w * h)
            .map(|i| {
                let x = (i % w) as f32;
                let y = (i / w) as f32;
                0.50 + 0.02 * (x * 1.7 + y * 2.3).sin() * (x * 0.9 - y * 1.3).cos()
            })
            .collect();
        let mut conf = vec![0f32; w * h];
        // Large 25x25 opaque dust blob (wider than the 15x15 median window!)
        for y in 36..61 {
            for x in 36..61 {
                intensity[y * w + x] = 0.10;
                conf[y * w + x] = 0.99;
            }
        }
        let raw_full = contrast(&intensity, w, h).unwrap();
        let raw_center = raw_full[48 * w + 48];
        assert!(
            raw_center < 1.0,
            "raw 15x15 median should collapse inside a 25x25 blob (got {raw_center})"
        );
        let cands = extract_candidates(
            &conf,
            &intensity,
            w,
            h,
            CANDIDATE_FLOOR,
            usize::MAX,
            Cancel::NEVER,
        )
        .unwrap();
        let max_c = cands
            .iter()
            .map(|c| c.contrast)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            max_c > 15.0,
            "mask-aware contrast should cleanly keep a 25x25 dust blob (got {max_c})"
        );
    }

    #[test]
    fn the_candidate_limit_is_exact_and_never_shortens_the_list() {
        let (w, h) = (64, 48);
        let intensity = vec![0.5f32; w * h];
        let mut conf = vec![0f32; w * h];
        for i in [70, 700, 1700] {
            conf[i] = 0.9;
        }
        let extract = |limit| {
            extract_candidates(
                &conf,
                &intensity,
                w,
                h,
                CANDIDATE_FLOOR,
                limit,
                Cancel::NEVER,
            )
        };
        assert_eq!(extract(3).unwrap().len(), 3);
        let Err(InferenceError::Failed(why)) = extract(2) else {
            panic!("three candidates passed a limit of two");
        };
        assert!(why.contains("more than 2 pixels"), "{why}");
    }

    /// A cancelled call says so even when the frame holds more candidates than
    /// the limit, which a call that isn't cancelled reports instead.
    #[test]
    fn a_cancelled_call_over_the_limit_is_cancelled() {
        let (w, h) = (64, 48);
        let intensity = vec![0.5f32; w * h];
        let conf = vec![0.9f32; w * h];
        let flag = std::sync::atomic::AtomicBool::new(true);
        let extract =
            |cancel| extract_candidates(&conf, &intensity, w, h, CANDIDATE_FLOOR, 2, cancel);
        assert!(matches!(
            extract(Cancel::new(&flag)),
            Err(InferenceError::Cancelled)
        ));
        assert!(matches!(
            extract(Cancel::NEVER),
            Err(InferenceError::Failed(_))
        ));
    }

    /// Candidates scattered over blocks, alone and in groups, at the frame's
    /// edges and across block borders, get the full-frame filter's values.
    #[test]
    fn sparse_blocks_match_the_full_contrast() {
        let (w, h) = (300, 270);
        let intensity: Vec<f32> = (0..w * h)
            .map(|i| 0.5 + 0.2 * ((i % w) as f32 * 0.31).sin() * ((i / w) as f32 * 0.17).cos())
            .collect();
        let mut conf = vec![0f32; w * h];
        for (x, y) in [
            (0, 0),
            (299, 269),
            (127, 127),
            (128, 128),
            (5, 200),
            (250, 3),
            (129, 5),
            (131, 90),
        ] {
            conf[y * w + x] = 0.45;
        }
        let full = contrast(&intensity, w, h).unwrap();
        let cands = extract_candidates(
            &conf,
            &intensity,
            w,
            h,
            CANDIDATE_FLOOR,
            usize::MAX,
            Cancel::NEVER,
        )
        .unwrap();
        assert_eq!(cands.len(), 8);
        for c in cands {
            assert_eq!(c.contrast, full[c.index as usize] as f32, "at {}", c.index);
        }
    }

    #[test]
    fn a_raised_cancel_stops_extraction() {
        let (w, h) = (64, 48);
        let intensity = vec![0.5f32; w * h];
        let conf = vec![0.9f32; w * h];
        let flag = std::sync::atomic::AtomicBool::new(true);
        let result = extract_candidates(
            &conf,
            &intensity,
            w,
            h,
            CANDIDATE_FLOOR,
            usize::MAX,
            Cancel::new(&flag),
        );
        assert!(matches!(result, Err(InferenceError::Cancelled)));
    }
}
