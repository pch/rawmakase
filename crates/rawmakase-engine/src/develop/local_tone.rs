//! Shadows and Highlights in the scene tone stage: an edge-aware local tone operator
//! on scene values, before the white point and the profile's tone curve
//! (docs/scene-tone-stage.md). The base level is a local Laplacian filter of log2
//! scene luminance ([`LAPLACIAN_SIGMA`]). Negative Clarity's detail lazily computes a
//! guided filter of it, with a radius of 3.2% of the long edge and ε = 0.5 (log2 units
//! squared). The levels come from the photo's measurement copy, so the result does not
//! depend on the rendered region or preview size.
use super::hdr_highlights::HdrHighlights;
use super::local_tone_rule::RuleCurve;
use rayon::prelude::*;

/// Long edge of the reduced image the base level is computed on.
pub(crate) const MAP_EDGE: u32 = 512;
const RADIUS: f32 = 0.032;
const EPSILON: f32 = 0.5;
/// The darkest scene luminance the map tells apart (−14 stops).
pub(crate) const FLOOR: f32 = 6.103_515_6e-5;
/// The base level Shadows and Highlights read is a local Laplacian filter of the map's
/// log2 luminance (Paris, Hasinoff and Kautz 2011, in the sampled form of Aubry et al.
/// 2014): the filter's response to the gain curve `G(l) = l`, so that for a curve that
/// is straight over a neighbourhood's levels the filter's output is the pixel plus the
/// curve at this level. About a reference level `g` a sample `i` is remapped to
/// `w·g + (1 − w)·i` with `w` a Gaussian of `i − g`, this many stops wide: detail within
/// it keeps its contrast, and a difference beyond it follows the curve as an edge does.
/// Measured renders show that split at every scale (docs/records/parity-gaps.md,
/// 2026-11-20).
pub(crate) const LAPLACIAN_SIGMA: f32 = 1.5;
/// Radius (map cells) of the local linear guided-filter upsampling that maps the 512 px
/// local Laplacian base back to render resolution ([`LocalToneMap::base`]).
///
/// Fitting `lap ≈ a·logs + b` with `a ∈ [0, 1]` over each 3×3 map window keeps the linear
/// fit's slope `≤ 1` and keeps total `∂base/∂l` (including the [`LAPLACIAN_SIGMA`]
/// fine-detail remapping) near the bilinear remap's bound (`≈ 1.5`) instead of JBU's
/// steep logistic fold (`≈ 2.5–3.7`), so soft multi-stop bokeh transitions stay free of
/// solarization bands while sharp multi-stop silhouettes (`a → 1`) do not bleed dark
/// halos into adjacent dark backgrounds.
const UPSAMPLE_RADIUS: usize = 1;
/// Variance regularization (log2 units squared) for the 3×3 guided-upsampling slope
/// `a = (cov / (var + UPSAMPLE_EPSILON)).clamp(0., 1.)`.
const UPSAMPLE_EPSILON: f32 = 0.05;
/// Spacing, in stops, of the reference levels the filter is sampled at.
const LAPLACIAN_STEP: f32 = 0.5;

pub(crate) struct LocalToneMap {
    pub(crate) width: usize,
    pub(crate) height: usize,
    /// What the map takes from the photo: its log2 luminance and local Laplacian base.
    base: std::sync::Arc<MapBase>,
    /// Source image size, to convert sample coordinates.
    pub(crate) scale: [f32; 2],
    pub(crate) shadows: Option<Curve>,
    pub(crate) highlights: Option<Curve>,
    /// Combined global pixel-level contrast curve (`G_pix(l)`) evaluated at the pixel's
    /// own log2 luminance, additive to the base curves (`shadows` + `highlights`).
    pub(crate) pix: Option<Curve>,
    /// Negative Clarity's measured gains and luminance guidance on this grid (`clarity.rs`).
    pub(crate) clarity: Option<super::clarity::ClarityField>,
    /// Positive Clarity's scaled base and pixel curves (`clarity_rule.rs`).
    pub(crate) clarity_pos: Option<[Curve; 2]>,
    /// Positive Clarity's unit (+100) curves, when masks change Clarity.
    clarity_pos_unit: Option<[Curve; 2]>,
    /// Negative Clarity's detail, when masks change Clarity and read it at their own amount.
    pub(crate) clarity_detail: Option<super::clarity::ClarityDetail>,
    /// The photo's global rule at full strength (`local_tone_rule`), in
    /// [`RuleCurve::ALL`]'s order: Shadows +100, Highlights −100, Shadows −100 and
    /// Highlights +100, for masks that evaluate them at their own slider values. Built
    /// when either slider or a mask may need them.
    pub(crate) rule: [Option<Curve>; 4],
    /// Full-strength pixel-level contrast curves (`G_pix(l)`) in [`RuleCurve::ALL`]'s
    /// order, for masks that evaluate Shadows or Highlights at their own slider values.
    pub(crate) rule_pix: [Option<Curve>; 4],
    /// How Shadows and Highlights act together on this photo (`local_tone_rule::Pair`),
    /// when both sliders are set or masks may set them; `shadows` and `highlights`
    /// already carry it for the recipe's own values.
    pub(crate) pair: Option<super::local_tone_rule::Pair>,
    /// An HDR master's positive Highlights near and above white (`hdr_highlights`), when
    /// the rule's Highlights +100 curve is built.
    pub(crate) hdr_highlights: Option<HdrHighlights>,
    /// The recipe's Highlights, which [`Self::gain`] renders.
    highlights_slider: f32,
    /// The recipe's measured Clarity (`-1..=1`), for Highlight Priority's interaction with
    /// negative Clarity and flat-image positive Clarity.
    clarity_slider: f32,
}
#[derive(Clone)]
pub(crate) struct Curve {
    pub(crate) lo: f32,
    pub(crate) hi: f32,
    pub(crate) table: [f32; 48],
}
impl Curve {
    pub(super) fn eval(&self, base: f32) -> f32 {
        let f = ((base - self.lo) / (self.hi - self.lo) * 48. - 0.5).clamp(0., 47.);
        let i = (f as usize).min(46);
        self.table[i] + (self.table[i + 1] - self.table[i]) * (f - i as f32)
    }
}
/// The slider values a map is built for: Shadows, Highlights and Clarity, whether
/// masks change Clarity, and whether it is for an HDR master, with the photo's sensor
/// white.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Sliders {
    pub(crate) shadows: f32,
    pub(crate) highlights: f32,
    pub(crate) clarity: f32,
    pub(crate) mask_clarity: bool,
    /// Whether the map is for an HDR master.
    pub(crate) hdr: bool,
    /// The photo's sensor white, log2 scene luminance at the recipe's Exposure: where
    /// an HDR master's positive Highlights saturates ([`HdrHighlights`]).
    pub(crate) sensor_white: f32,
}
impl Sliders {
    /// The recipe's, for a photo whose sensor white at the recipe's Exposure is
    /// `sensor_white` (log2 scene luminance).
    pub(crate) fn of(r: &crate::model::recipe::Recipe, sensor_white: f32) -> Self {
        Self {
            shadows: r.shadows,
            highlights: r.highlights,
            clarity: super::clarity::measured(r),
            mask_clarity: r
                .masks
                .iter()
                .any(|m| m.is_active() && m.adjust.clarity != 0.),
            hdr: r.hdr.is_active(),
            sensor_white,
        }
    }
}
/// Local linear guided-upsampling coefficients on the 512 px map grid, mapping
/// `MapBase::laplacian` (`lap_hat = a·l + b`) and `MapBase::logs`
/// (`(l − g_hat) / LAPLACIAN_SIGMA = sg·l + og`) to render resolution guided by full-res
/// log2 luminance ([`LocalToneMap::base`]).
struct GuidedUpsample {
    a: Vec<f32>,
    b: Vec<f32>,
    sg: Vec<f32>,
    og: Vec<f32>,
}
/// What a map takes from the photo whatever the slider values: the measurement copy's
/// scene luminance and its log, the local Laplacian base level, and (built lazily on
/// first use) its guided upsampling coefficients, negative Clarity's detail, positive
/// Clarity's curves and the global rule's histogram statistics. It depends only on the
/// copy and its scene luminance, so renders that change only the sliders keep it
/// (`scene_tone::Measured::map_base`).
pub(crate) struct MapBase {
    width: usize,
    height: usize,
    lum: Vec<f32>,
    logs: Vec<f32>,
    /// The local Laplacian base level of each map pixel (`laplacian_filter` with
    /// `sym = false`), stopped at `levels = ilog2(min(w, h).max(4)) - 1` (e.g. `4×3`
    /// on a `512×342` map) for Shadows and Highlights.
    laplacian: Vec<f32>,
    /// Local linear upsampling coefficients (`a`, `b`, `sg`, `og`) for [`LocalToneMap::base`],
    /// lazily computed once per `MapBase` when Shadows or Highlights is active.
    guided: std::sync::OnceLock<GuidedUpsample>,
    /// Precomputed [`LocalToneMap::base`] value at each exact map cell center, reused by
    /// `shift_dark` and `shift_white` without bilinear interpolation or per-tick `exp()`.
    cell_base: std::sync::OnceLock<Vec<f32>>,
    /// Cached exact 0.1th percentile of unmasked active `logs` (`shift_dark`'s `q_pre`).
    q_pre: std::sync::OnceLock<f32>,
    /// Cached [`ShiftResult`] values for `shift_dark` and `shift_white`, keyed by
    /// [`ShiftCacheKey`] so unrelated sliders skip re-evaluating the map.
    shift_cache: std::sync::Mutex<Vec<ShiftCacheEntry>>,
    /// Full-depth (`1×1`) symmetric local Laplacian base level (`laplacian_filter`
    /// with `sym = true`), lazily computed when positive Clarity is active so Shadows
    /// and Highlights stay untouched and non-Clarity renders pay no extra cost.
    clarity_laplacian: std::sync::OnceLock<Vec<f32>>,
    /// Active default-crop rectangle `[x0, y0, x1, y1]` on this map, when the camera's
    /// default crop is narrower than the decoded sensor (`ImageFrame::inset`). Clamped
    /// out-of-crop border cells stay in the map grids for alignment and halo-free blurs,
    /// while `RuleStats` tallies only the active crop.
    crop: Option<[usize; 4]>,
    /// Whether the photo is an SDR rendered file (JPEG/PNG/SDR TIFF, not an HDR file).
    rendered: bool,
    /// Recipe `exposure` (EV) already baked into `lum`/`logs`, used to anchor SDR
    /// rendered-file tapers to pre-Exposure file levels.
    exposure: f32,
    detail: std::sync::OnceLock<super::clarity::ClarityDetail>,
    clarity_rule: std::sync::OnceLock<[Curve; 2]>,
    rule: std::sync::OnceLock<super::local_tone_rule::RuleStats>,
    /// Cached unit base and pixel curves derived from [`Self::rule`].
    rule_curves: std::sync::OnceLock<RuleCurves>,
}
type RuleCurves = ([Option<Curve>; 4], [Option<Curve>; 4]);
/// Cached `shift_dark` / `shift_white` measurement result on a [`MapBase`].
#[derive(Clone)]
pub(crate) struct ShiftResult {
    pub(crate) dark_shift: f32,
    pub(crate) mask_keys: Option<[f32; 21]>,
    pub(crate) post_max: Option<f32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShiftCacheKey {
    pub(crate) shadows: u32,
    pub(crate) highlights: u32,
    pub(crate) local_tone: bool,
    pub(crate) shift_dark: bool,
    pub(crate) shift_white: bool,
    pub(crate) hdr: bool,
    pub(crate) has_crop_mask: bool,
}

struct ShiftCacheEntry {
    key: ShiftCacheKey,
    value: ShiftResult,
}

/// Fast 3×3 box mean (radius 1, clamped borders), bit-equivalent to `blur(x, w, h, 1)`.
fn blur_r1(x: &[f32], w: usize, h: usize) -> Vec<f32> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut rows = vec![0f32; x.len()];
    rows.par_chunks_exact_mut(w)
        .zip(x.par_chunks_exact(w))
        .for_each(|(out, row)| {
            if w == 1 {
                out[0] = ((row[0] as f64 * 3.0) / 3.0) as f32;
                return;
            }
            out[0] = ((row[0] as f64 + row[0] as f64 + row[1] as f64) / 3.0) as f32;
            for i in 1..w - 1 {
                out[i] = ((row[i - 1] as f64 + row[i] as f64 + row[i + 1] as f64) / 3.0) as f32;
            }
            out[w - 1] = ((row[w - 2] as f64 + row[w - 1] as f64 + row[w - 1] as f64) / 3.0) as f32;
        });
    let mut out = vec![0f32; x.len()];
    out.par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, dst)| {
            let r0 = &rows[y.saturating_sub(1) * w..][..w];
            let r1 = &rows[y * w..][..w];
            let r2 = &rows[(y + 1).min(h - 1) * w..][..w];
            for i in 0..w {
                dst[i] = ((r0[i] as f64 + r1[i] as f64 + r2[i] as f64) / 3.0) as f32;
            }
        });
    out
}

impl std::fmt::Debug for MapBase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapBase")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}
/// Computes a `OnceLock` value outside the lock so Rayon work inside `init` can never
/// re-enter `get_or_init` on a stolen task from another render sharing the same `MapBase`.
fn init_outside_lock<T>(cell: &std::sync::OnceLock<T>, init: impl FnOnce() -> T) -> &T {
    if let Some(value) = cell.get() {
        return value;
    }
    let value = init();
    cell.get_or_init(|| value)
}

/// Optional accelerator callback for [`laplacian_filter`] (for example the GPU
/// batched compute runner in `gpu/local_laplacian.rs`). Returning `None` falls back
/// transparently to the CPU reference without coupling `local_tone` to `wgpu`.
pub(crate) type LaplacianFn<'a> =
    dyn FnMut(&[f32], usize, usize, usize, bool) -> Option<Vec<f32>> + 'a;

impl MapBase {
    /// Of `small`, the measurement copy, with `scene` its samples' scene luminance,
    /// optionally accelerating the local Laplacian filter via `filter`.
    pub(crate) fn of_with(
        small: &crate::camera_data::CameraImage,
        scene: impl Fn([f32; 3]) -> f32 + Sync,
        filter: Option<&mut LaplacianFn<'_>>,
    ) -> Self {
        let lum: Vec<f32> = small.pixels.par_iter().map(|p| scene(*p)).collect();
        Self::new_with(lum, [small.width, small.height], filter)
            .with_crop(active_crop_rect(small))
            .with_rendered(small.metadata.is_rendered() && small.metadata.hdr_source.is_none())
    }
    /// Sets the active default-crop rectangle used when tallying `RuleStats`.
    pub(crate) fn with_crop(mut self, crop: Option<[usize; 4]>) -> Self {
        self.crop = crop;
        self
    }
    /// Marks whether this measurement copy belongs to an SDR rendered file.
    pub(crate) fn with_rendered(mut self, rendered: bool) -> Self {
        self.rendered = rendered;
        self
    }
    /// Records the recipe `exposure` (EV) already applied to `lum`/`logs`.
    pub(crate) fn with_exposure(mut self, exposure: f32) -> Self {
        self.exposure = exposure;
        self
    }
    /// From scene luminance at `size` pixels.
    #[cfg(test)]
    pub(crate) fn new(lum: Vec<f32>, size: [u32; 2]) -> Self {
        Self::new_with(lum, size, None)
    }
    /// From scene luminance at `size` pixels, optionally accelerating the local
    /// Laplacian filter via `filter`.
    pub(crate) fn new_with(
        lum: Vec<f32>,
        size: [u32; 2],
        filter: Option<&mut LaplacianFn<'_>>,
    ) -> Self {
        let (w, h) = (size[0] as usize, size[1] as usize);
        let logs: Vec<f32> = lum.iter().map(|y| level(*y)).collect();
        let laplacian = laplacian_base_with(&logs, w, h, filter);
        Self {
            width: w,
            height: h,
            lum,
            logs,
            laplacian,
            guided: Default::default(),
            cell_base: Default::default(),
            q_pre: Default::default(),
            shift_cache: Default::default(),
            clarity_laplacian: Default::default(),
            crop: None,
            rendered: false,
            exposure: 0.,
            detail: Default::default(),
            clarity_rule: Default::default(),
            rule: Default::default(),
            rule_curves: Default::default(),
        }
    }
    /// Local linear guided-upsampling coefficients (`a`, `b`, `sg`, `og`) mapping
    /// `self.laplacian` and `self.logs` to render resolution, lazily computed once per
    /// `MapBase`.
    fn guided(&self) -> &GuidedUpsample {
        init_outside_lock(&self.guided, || {
            let (w, h) = (self.width, self.height);
            let n = self.logs.len();
            if w == 0 || h == 0 || n == 0 {
                return GuidedUpsample {
                    a: Vec::new(),
                    b: Vec::new(),
                    sg: Vec::new(),
                    og: Vec::new(),
                };
            }
            let mean = |x: &[f32]| {
                if UPSAMPLE_RADIUS == 1 {
                    blur_r1(x, w, h)
                } else {
                    blur(x, w, h, UPSAMPLE_RADIUS)
                }
            };
            let gg: Vec<f32> = self.logs.iter().map(|v| v * v).collect();
            let gl: Vec<f32> = self
                .logs
                .iter()
                .zip(&self.laplacian)
                .map(|(g, lp)| g * lp)
                .collect();
            let ((mg, ml), (mgg, mgl)) = rayon::join(
                || rayon::join(|| mean(&self.logs), || mean(&self.laplacian)),
                || rayon::join(|| mean(&gg), || mean(&gl)),
            );
            let mut a = Vec::with_capacity(n);
            let mut b = Vec::with_capacity(n);
            let mut sg = Vec::with_capacity(n);
            let mut og = Vec::with_capacity(n);
            for i in 0..n {
                let var = (mgg[i] - mg[i] * mg[i]).max(0.);
                let denom = var + UPSAMPLE_EPSILON;
                let cov = mgl[i] - mg[i] * ml[i];
                let ai = (cov / denom).clamp(0., 1.);
                // Self-guided prediction of `logs`: `g_hat = a_g·l + (1 − a_g)·mg` with
                // `a_g = var / (var + ε)`, so `(l − g_hat) / σ = (ε / (var + ε))·(l − mg) / σ`.
                // Using `a_g` (rather than `lap`'s slope `a`) ensures small bright lights
                // attenuated by `lap` are not misread as sub-cell outliers.
                let sgi = (UPSAMPLE_EPSILON / denom) / LAPLACIAN_SIGMA;
                a.push(ai);
                b.push(ml[i] - ai * mg[i]);
                sg.push(sgi);
                og.push(-sgi * mg[i]);
            }
            GuidedUpsample { a, b, sg, og }
        })
    }
    /// The histogram statistics the global rule reads (of the base level).
    fn rule(&self) -> &super::local_tone_rule::RuleStats {
        init_outside_lock(&self.rule, || {
            if let Some([x0, y0, x1, y1]) = self.crop {
                let (cw, ch) = (x1 - x0, y1 - y0);
                let mut logs = Vec::with_capacity(cw * ch);
                let mut lap = Vec::with_capacity(cw * ch);
                for y in y0..y1 {
                    let row = y * self.width;
                    logs.extend_from_slice(&self.logs[row + x0..row + x1]);
                    lap.extend_from_slice(&self.laplacian[row + x0..row + x1]);
                }
                super::local_tone_rule::RuleStats::new_for(
                    &logs,
                    &lap,
                    cw,
                    ch,
                    self.rendered,
                    self.exposure,
                )
            } else {
                super::local_tone_rule::RuleStats::new_for(
                    &self.logs,
                    &self.laplacian,
                    self.width,
                    self.height,
                    self.rendered,
                    self.exposure,
                )
            }
        })
    }
    /// Cached unit base and pixel curves derived from [`Self::rule`].
    fn rule_curves(&self) -> &RuleCurves {
        init_outside_lock(&self.rule_curves, || {
            let stats = self.rule();
            let rule = RuleCurve::ALL.map(|kind| Some(stats.curve(kind)));
            let rule_pix = std::array::from_fn(|k| {
                rule[k]
                    .as_ref()
                    .and_then(|base_curve| stats.curve_pix(RuleCurve::ALL[k], base_curve))
            });
            (rule, rule_pix)
        })
    }
    /// Cached exact 0.1th percentile of unmasked active `logs` on this base.
    pub(crate) fn q_pre(&self, compute: impl FnOnce() -> f32) -> f32 {
        *init_outside_lock(&self.q_pre, compute)
    }
    /// The full-depth (`1×1`) symmetric local Laplacian base positive Clarity reads,
    /// lazily computed once per `MapBase`.
    fn clarity_laplacian(&self) -> &[f32] {
        self.clarity_laplacian_with(None)
    }
    fn clarity_laplacian_with(&self, filter: Option<&mut LaplacianFn<'_>>) -> &[f32] {
        init_outside_lock(&self.clarity_laplacian, || {
            laplacian_base_sym_with(&self.logs, self.width, self.height, filter)
        })
    }
    /// Positive Clarity's unit (+100) base and pixel curves (`clarity_rule.rs`).
    #[cfg(test)]
    fn clarity_rule(&self) -> &[Curve; 2] {
        self.clarity_rule_with(None)
    }
    fn clarity_rule_with(&self, filter: Option<&mut LaplacianFn<'_>>) -> &[Curve; 2] {
        init_outside_lock(&self.clarity_rule, || {
            let clarity_lap = self.clarity_laplacian_with(filter);
            if let Some([x0, y0, x1, y1]) = self.crop {
                let (cw, ch) = (x1 - x0, y1 - y0);
                let mut logs = Vec::with_capacity(cw * ch);
                let mut lap = Vec::with_capacity(cw * ch);
                for y in y0..y1 {
                    let row = y * self.width;
                    logs.extend_from_slice(&self.logs[row + x0..row + x1]);
                    lap.extend_from_slice(&clarity_lap[row + x0..row + x1]);
                }
                super::clarity_rule::unit_curves_for(&logs, &lap, cw, ch, self.rendered)
            } else {
                super::clarity_rule::unit_curves_for(
                    &self.logs,
                    clarity_lap,
                    self.width,
                    self.height,
                    self.rendered,
                )
            }
        })
    }
    /// Precomputed [`LocalToneMap::base`] value at each exact map cell center.
    pub(crate) fn cell_base(&self) -> &[f32] {
        init_outside_lock(&self.cell_base, || {
            let g = self.guided();
            self.logs
                .par_iter()
                .enumerate()
                .map(|(i, &l)| {
                    let lap_hat = g.a[i] * l + g.b[i];
                    let d = g.sg[i] * l + g.og[i];
                    l + (-0.5 * d * d).exp() * (lap_hat - l)
                })
                .collect()
        })
    }
    /// Looks up or computes a cached `shift_dark`/`shift_white` measurement on this base.
    pub(crate) fn shift_result(
        &self,
        key: ShiftCacheKey,
        compute: impl FnOnce() -> ShiftResult,
    ) -> ShiftResult {
        {
            let lock = self
                .shift_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(entry) = lock.iter().find(|e| e.key == key) {
                return entry.value.clone();
            }
        }
        let value = compute();
        let mut lock = self
            .shift_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        lock.retain(|e| e.key != key);
        lock.insert(
            0,
            ShiftCacheEntry {
                key,
                value: value.clone(),
            },
        );
        lock.truncate(4);
        value
    }
    /// The copy's log2 luminance at every map cell.
    pub(crate) fn logs(&self) -> &[f32] {
        &self.logs
    }
    /// The map's dimensions `(width, height)`.
    pub(crate) fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }
    /// The map's active crop rectangle `[x0, y0, x1, y1]`, when smaller than the map.
    pub(crate) fn crop(&self) -> Option<[usize; 4]> {
        self.crop
    }
    /// Negative Clarity's detail, computed lazily on first use with a guided filter of
    /// log2 luminance.
    fn detail(&self) -> &super::clarity::ClarityDetail {
        init_outside_lock(&self.detail, || {
            let (w, h) = (self.width, self.height);
            let r = ((RADIUS * w.max(h) as f32).round() as usize).max(1);
            // He et al. guided filter with the image as its own guide.
            let mean = |x: &[f32]| blur(x, w, h, r);
            let sq: Vec<f32> = self.logs.iter().map(|v| v * v).collect();
            let (m, m2) = rayon::join(|| mean(&self.logs), || mean(&sq));
            let a: Vec<f32> = m
                .iter()
                .zip(&m2)
                .map(|(m, m2)| {
                    let var = (m2 - m * m).max(0.);
                    var / (var + EPSILON)
                })
                .collect();
            let b: Vec<f32> = m.iter().zip(&a).map(|(m, a)| m - a * m).collect();
            let (a, b) = rayon::join(|| mean(&a), || mean(&b));
            let base: Vec<f32> = self
                .logs
                .iter()
                .zip(a.iter().zip(&b))
                .map(|(l, (a, b))| a * l + b)
                .collect();
            let percentile = |q: f32| {
                let mut v = self.logs.clone();
                let k = ((v.len() - 1) as f32 * q) as usize;
                v.select_nth_unstable_by(k, f32::total_cmp);
                v[k]
            };
            // Clarity's weights were fitted relative to the photo's brightest levels.
            let clarity_key = 0.25 * percentile(0.999) + 0.75 * percentile(0.99);
            super::clarity::ClarityDetail::of(&self.logs, &base, w, h, clarity_key)
        })
    }
}
/// A map's grids as the GPU reads them (`develop.wgsl`'s `grid`): the map's log2
/// luminance, then (when Shadows or Highlights reads it) its four guided-upsampling
/// coefficient grids (`a`, `b`, `sg`, `og`), then (when positive Clarity reads it) the
/// full-depth `1×1` local Laplacian base. They depend only on the map's base, which
/// renders share while the sliders move, so the device keeps them per base instead of
/// receiving them with every render.
#[derive(Clone)]
pub(crate) struct MapGrid {
    base: std::sync::Arc<MapBase>,
    guided: bool,
    clarity_base: bool,
}
impl MapGrid {
    /// Whether `other` holds the same values.
    pub(crate) fn same(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.base, &other.base)
            && self.guided == other.guided
            && self.clarity_base == other.clarity_base
    }
    /// Cells per grid.
    pub(crate) fn cells(&self) -> usize {
        self.base.logs.len()
    }
    /// Offset of the guided-upsampling grids (`a`, `b`, `sg`, `og`), if present.
    pub(crate) fn guided_at(&self) -> Option<usize> {
        self.guided.then(|| self.cells())
    }
    /// Offset of positive Clarity's full-depth `1×1` local Laplacian base, if present.
    pub(crate) fn clarity_base_at(&self) -> Option<usize> {
        self.clarity_base
            .then(|| (1 + 4 * usize::from(self.guided)) * self.cells())
    }
    /// The values, in order: `logs`, optional guided `[a, b, sg, og]` interleaved per
    /// cell (for 16-byte contiguous GPU reads), and optional `clarity_laplacian`.
    pub(crate) fn values(&self) -> Vec<f32> {
        let grids = 1 + 4 * usize::from(self.guided) + usize::from(self.clarity_base);
        let mut v = Vec::with_capacity(grids * self.cells());
        v.extend(&self.base.logs);
        if self.guided {
            let g = self.base.guided();
            for i in 0..self.cells() {
                v.extend_from_slice(&[g.a[i], g.b[i], g.sg[i], g.og[i]]);
            }
        }
        if self.clarity_base {
            v.extend(self.base.clarity_laplacian());
        }
        v
    }
}
/// Default-crop rectangle `[x0, y0, x1, y1]` in pixel indices of `im`, computed with
/// exact integer scaling from `im.metadata` (matching `ImageFrame::with_size`'s centered
/// fallback). When `inner` is true, rounds inward (`ceil`/`floor`) so reduced decodes
/// never include partially optical-black edge cells; when false, rounds outward
/// (`floor`/`ceil`) so sub-cell sensor margins on reduced measurement maps do not drop
/// active scene cells. Returns `None` when the crop covers the full image or is invalid.
fn crop_rect(im: &crate::camera_data::CameraImage, inner: bool) -> Option<[usize; 4]> {
    let m = &im.metadata;
    if im.width == 0 || im.height == 0 || m.width == 0 || m.height == 0 {
        return None;
    }
    let axis = |raw: u32, off: u32, len: u32, dst: u32| -> (usize, usize) {
        let (raw, dst) = (raw as u64, dst as u64);
        let cw = if len > 0 && len <= raw as u32 {
            len as u64
        } else {
            return (0, dst as usize);
        };
        if cw == raw {
            return (0, dst as usize);
        }
        let (num_lo, num_hi, den) = if off.saturating_add(len) <= raw as u32 {
            (off as u64, off as u64 + cw, raw)
        } else {
            (raw - cw, raw + cw, 2 * raw)
        };
        let (lo, hi) = if inner {
            ((num_lo * dst).div_ceil(den), (num_hi * dst) / den)
        } else {
            ((num_lo * dst) / den, (num_hi * dst).div_ceil(den))
        };
        (lo.min(dst) as usize, hi.min(dst) as usize)
    };
    let (x0, x1) = axis(m.width, m.crop_left, m.crop_width, im.width);
    let (y0, y1) = axis(m.height, m.crop_top, m.crop_height, im.height);
    if x1 <= x0
        || y1 <= y0
        || (x0 == 0 && y0 == 0 && x1 == im.width as usize && y1 == im.height as usize)
    {
        None
    } else {
        Some([x0, y0, x1, y1])
    }
}
/// Active default-crop rectangle `[x0, y0, x1, y1]` in pixel indices of `im` (outer
/// rounding), when the camera's default crop is strictly smaller than `im`.
pub(crate) fn active_crop_rect(im: &crate::camera_data::CameraImage) -> Option<[usize; 4]> {
    crop_rect(im, false)
}
/// Strictly interior default-crop rectangle `[x0, y0, x1, y1]` in pixel indices of `im`
/// (inner rounding), for clamping optical-black sensor margins before box reduction.
pub(crate) fn inner_crop_rect(im: &crate::camera_data::CameraImage) -> Option<[usize; 4]> {
    crop_rect(im, true)
}
/// Local Laplacian edge-aware filter over log luminance, reusing per-thread pyramid
/// scratch buffers across reference levels without nested parallelism.
fn laplacian_filter(logs: &[f32], w: usize, h: usize, levels: usize, sym: bool) -> Vec<f32> {
    use super::laplacian::Plane;
    use rawmakase_cancel::Cancel;
    let (lo, hi) = logs
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
            (lo.min(v), hi.max(v))
        });
    if !lo.is_finite() || !hi.is_finite() || hi <= lo {
        return logs.to_vec();
    }
    // Build the Gaussian pyramid of `logs` once sequentially using reusable scratch.
    let mut scratch = Vec::new();
    let mut gauss = Vec::with_capacity(levels + 1);
    gauss.push(Plane {
        w,
        h,
        data: logs.to_vec(),
    });
    for _ in 0..levels {
        let prev = gauss.last().unwrap();
        let mut next = Vec::new();
        let (nw, nh) = if sym {
            Plane::down_sym_seq(&prev.data, prev.w, prev.h, &mut next, &mut scratch)
        } else {
            Plane::down_seq(&prev.data, prev.w, prev.h, &mut next, &mut scratch)
        };
        gauss.push(Plane {
            w: nw,
            h: nh,
            data: next,
        });
    }
    let first = (lo / LAPLACIAN_STEP).floor() * LAPLACIAN_STEP;
    let count = (((hi - first) / LAPLACIAN_STEP).ceil().clamp(0., 256.) as usize).saturating_add(1);
    let zero = || -> Vec<Vec<f32>> {
        gauss[..levels]
            .iter()
            .map(|g| vec![0.; g.data.len()])
            .collect()
    };
    let inv_step = 1. / LAPLACIAN_STEP;
    let neg_half_inv_sigma2 = -0.5 / (LAPLACIAN_SIGMA * LAPLACIAN_SIGMA);
    struct ThreadState {
        detail: Vec<Vec<f32>>,
        remapped: Vec<Vec<f32>>,
        up: Vec<f32>,
        scratch: Vec<f32>,
    }
    let detail = (0..count)
        .into_par_iter()
        .fold(
            || ThreadState {
                detail: zero(),
                remapped: gauss.iter().map(|g| vec![0.; g.data.len()]).collect(),
                up: Vec::with_capacity(w * h),
                scratch: Vec::with_capacity(w * h),
            },
            |mut st, j| {
                let k = first + j as f32 * LAPLACIAN_STEP;
                let near = |v: &f32| (v - k).abs() < LAPLACIAN_STEP;
                let Some(max_l) = (0..levels).rev().find(|&l| gauss[l].data.iter().any(near))
                else {
                    return st;
                };
                // Remap `logs` about reference level `k` into `remapped[0]`.
                // Beyond 6 sigma (`d*d >= 81.0`, since sigma = 1.5), `exp(-0.5*(d/1.5)^2) < 1.5e-8`,
                // below f32 precision of `l`.
                for (dst, &l) in st.remapped[0].iter_mut().zip(logs) {
                    let d = l - k;
                    let d2 = d * d;
                    *dst = if d2 < 81.0 {
                        l + (d2 * neg_half_inv_sigma2).exp() * (k - l)
                    } else {
                        l
                    };
                }
                // Only build the remapped pyramid down to `max_l + 1`.
                for l in 0..=max_l {
                    let (src_w, src_h) = (gauss[l].w, gauss[l].h);
                    let (left, right) = st.remapped.split_at_mut(l + 1);
                    if sym {
                        Plane::down_sym_seq(&left[l], src_w, src_h, &mut right[0], &mut st.scratch);
                    } else {
                        Plane::down_seq(&left[l], src_w, src_h, &mut right[0], &mut st.scratch);
                    }
                }
                for l in 0..=max_l {
                    let g = &gauss[l];
                    let next = &gauss[l + 1];
                    if sym {
                        Plane::up_sym_seq(
                            &st.remapped[l + 1],
                            next.w,
                            next.h,
                            g.w,
                            g.h,
                            &mut st.up,
                            &mut st.scratch,
                        );
                    } else {
                        Plane::up_seq(
                            &st.remapped[l + 1],
                            next.w,
                            next.h,
                            g.w,
                            g.h,
                            &mut st.up,
                            &mut st.scratch,
                        );
                    }
                    let out = &mut st.detail[l];
                    let rem = &st.remapped[l];
                    let up = &st.up;
                    let gd = &g.data;
                    for i in 0..out.len() {
                        let weight = 1. - (gd[i] - k).abs() * inv_step;
                        if weight > 0. {
                            out[i] += weight * (rem[i] - up[i]);
                        }
                    }
                }
                st
            },
        )
        .map(|st| st.detail)
        .reduce(zero, |mut a, b| {
            for (a, b) in a.iter_mut().zip(&b) {
                for (a, b) in a.iter_mut().zip(b) {
                    *a += b;
                }
            }
            a
        });
    let mut cur = gauss[levels].data.clone();
    let (mut cw, mut ch) = (gauss[levels].w, gauss[levels].h);
    let mut next = Vec::with_capacity(w * h);
    let _ = Cancel::NEVER;
    for l in (0..levels).rev() {
        let g = &gauss[l];
        if sym {
            Plane::up_sym_seq(&cur, cw, ch, g.w, g.h, &mut next, &mut scratch);
        } else {
            Plane::up_seq(&cur, cw, ch, g.w, g.h, &mut next, &mut scratch);
        }
        for (o, &d) in next.iter_mut().zip(&detail[l]) {
            *o += d;
        }
        std::mem::swap(&mut cur, &mut next);
        cw = g.w;
        ch = g.h;
    }
    cur
}

/// Local linear guided-upsampling coefficients (`a`, `b`) mapping a `w` × `h` local
/// Laplacian base `lap` back to render resolution via `base_hat = a·log_y + b`, using
/// the same 3×3 window and regularization ([`UPSAMPLE_EPSILON`]) as [`MapBase::guided`].
pub(crate) fn guided_upsample_ab(
    logs: &[f32],
    lap: &[f32],
    w: usize,
    h: usize,
) -> (Vec<f32>, Vec<f32>) {
    let n = logs.len();
    if w == 0 || h == 0 || n == 0 {
        return (Vec::new(), Vec::new());
    }
    let mean = |x: &[f32]| {
        if UPSAMPLE_RADIUS == 1 {
            blur_r1(x, w, h)
        } else {
            blur(x, w, h, UPSAMPLE_RADIUS)
        }
    };
    let gg: Vec<f32> = logs.iter().map(|v| v * v).collect();
    let gl: Vec<f32> = logs.iter().zip(lap).map(|(g, lp)| g * lp).collect();
    let ((mg, ml), (mgg, mgl)) = rayon::join(
        || rayon::join(|| mean(logs), || mean(lap)),
        || rayon::join(|| mean(&gg), || mean(&gl)),
    );
    let mut a = Vec::with_capacity(n);
    let mut b = Vec::with_capacity(n);
    for i in 0..n {
        let var = (mgg[i] - mg[i] * mg[i]).max(0.);
        let cov = mgl[i] - mg[i] * ml[i];
        let ai = (cov / (var + UPSAMPLE_EPSILON)).clamp(0., 1.);
        a.push(ai);
        b.push(ml[i] - ai * mg[i]);
    }
    (a, b)
}

/// The local Laplacian base level of `logs` (`w` × `h` log2 luminance) on the CPU,
/// reusing the same [`LAPLACIAN_SIGMA`] pyramid depth as [`LocalToneMap`].
pub(crate) fn laplacian_base_cpu(logs: &[f32], w: usize, h: usize) -> Vec<f32> {
    laplacian_base_with(logs, w, h, None)
}

/// The local Laplacian base level of `logs` (`w` × `h` log2 luminance): see
/// [`LAPLACIAN_SIGMA`]. Each coefficient of the output's Laplacian pyramid is that of
/// the map remapped about the Gaussian pyramid's value there, interpolated between the
/// reference levels the remapping is sampled at; the coarsest level is the map's own.
#[cfg(test)]
pub(crate) fn laplacian_filter_cpu(
    logs: &[f32],
    w: usize,
    h: usize,
    levels: usize,
    sym: bool,
) -> Vec<f32> {
    laplacian_filter(logs, w, h, levels, sym)
}

fn laplacian_base_with(
    logs: &[f32],
    w: usize,
    h: usize,
    filter: Option<&mut LaplacianFn<'_>>,
) -> Vec<f32> {
    if w == 0 || h == 0 {
        return logs.to_vec();
    }
    let levels = (w.min(h).max(4).ilog2() as usize).saturating_sub(1).max(1);
    if let Some(f) = filter
        && let Some(out) = f(logs, w, h, levels, false)
    {
        return out;
    }
    laplacian_filter(logs, w, h, levels, false)
}
/// Full-depth (`1×1`) symmetric local Laplacian base level of `logs` (`w` × `h` log2
/// luminance) for positive Clarity. Continuing the pyramid to `1×1` removes the `4×3`
/// region-scale residual left by [`laplacian_base_with`], while [`super::laplacian::Plane::down_sym_seq`] /
/// [`super::laplacian::Plane::up_sym_seq`] preserve exact center-of-mass symmetry and rotation invariance.
fn laplacian_base_sym_with(
    logs: &[f32],
    w: usize,
    h: usize,
    filter: Option<&mut LaplacianFn<'_>>,
) -> Vec<f32> {
    if w == 0 || h == 0 || (w == 1 && h == 1) {
        return logs.to_vec();
    }
    let mut levels = 0usize;
    let (mut cw, mut ch) = (w, h);
    while cw > 1 || ch > 1 {
        cw = cw.div_ceil(2);
        ch = ch.div_ceil(2);
        levels += 1;
    }
    if let Some(f) = filter
        && let Some(out) = f(logs, w, h, levels, true)
    {
        return out;
    }
    laplacian_filter(logs, w, h, levels, true)
}
/// log2 of a scene luminance, as the map reads it.
pub(crate) fn level(y: f32) -> f32 {
    const CEIL: f32 = 1e12;
    if y.is_finite() {
        y.clamp(FLOOR, CEIL).log2()
    } else if y.is_infinite() && y.is_sign_positive() {
        CEIL.log2()
    } else {
        FLOOR.log2()
    }
}
impl LocalToneMap {
    /// Whether a map (of the photo's measurement copy, `MapBase`) is built for
    /// `sliders`: when either slider or the measured Clarity is set, or masks change
    /// Clarity, or `local` (masks change Shadows or Highlights).
    pub(crate) fn needed(sliders: Sliders, local: bool) -> bool {
        sliders.shadows != 0.
            || sliders.highlights != 0.
            || sliders.clarity != 0.
            || sliders.mask_clarity
            || local
    }
    /// The map from scene luminance at `size` pixels of a `source`-sized photo; `local`
    /// when masks change Shadows or Highlights.
    #[cfg(test)]
    pub(crate) fn from_luminance(
        lum: Vec<f32>,
        size: [u32; 2],
        source: [u32; 2],
        sliders: Sliders,
        local: bool,
    ) -> Self {
        Self::from_base(
            &std::sync::Arc::new(MapBase::new(lum, size)),
            source,
            sliders,
            local,
        )
    }
    /// The map of `base` for a `source`-sized photo at these slider values.
    #[cfg(test)]
    pub(crate) fn from_base(
        base: &std::sync::Arc<MapBase>,
        source: [u32; 2],
        sliders: Sliders,
        local: bool,
    ) -> Self {
        Self::from_base_with(base, source, sliders, local, None)
    }
    /// Builds a [`LocalToneMap`] from a precomputed [`MapBase`], optionally
    /// accelerating positive Clarity's symmetric local Laplacian base via `filter`.
    pub(crate) fn from_base_with(
        base: &std::sync::Arc<MapBase>,
        source: [u32; 2],
        sliders: Sliders,
        local: bool,
        filter: Option<&mut LaplacianFn<'_>>,
    ) -> Self {
        let (w, h) = (base.width, base.height);
        let has_neg_clarity = sliders.clarity < 0. || sliders.mask_clarity;
        // An HDR master's negative Clarity is stronger beside light above white, a mask's
        // too; positive Clarity renders without that near-white boost. On SDR rendered
        // files, negative Clarity tapers smoothly from -5 EV down to zero at -7.5 EV.
        let neg_clarity_weights = if has_neg_clarity && sliders.hdr {
            Some(hdr_clarity_weights(base))
        } else if has_neg_clarity && base.rendered {
            Some(rendered_neg_clarity_weights(base))
        } else {
            None
        };
        let detail = has_neg_clarity.then(|| base.detail());
        let clarity = detail
            .filter(|_| sliders.clarity < 0.)
            .map(|d| d.field(sliders.clarity))
            .map(|f| match &neg_clarity_weights {
                Some(weights) => f.scaled(weights),
                None => f,
            });
        let pos_unit =
            (sliders.clarity > 0. || sliders.mask_clarity).then(|| base.clarity_rule_with(filter));
        let clarity_pos = pos_unit
            .filter(|_| sliders.clarity > 0.)
            .map(|u| super::clarity_rule::scale(u, sliders.clarity));
        let clarity_pos_unit = pos_unit.filter(|_| sliders.mask_clarity).cloned();
        // Shadows and Highlights follow the photo's global rule (`local_tone_rule`);
        // the two-scale lift and the regional level are not read.
        let (rule, rule_pix) = if sliders.shadows != 0. || sliders.highlights != 0. || local {
            // Prime guided upsampling and rule curves in parallel before evaluation.
            let (_, curves) = rayon::join(|| base.guided(), || base.rule_curves().clone());
            curves
        } else {
            ([None, None, None, None], [None, None, None, None])
        };
        let scaled = |curves: &[Option<Curve>; 4], up: RuleCurve, down: RuleCurve, slider: f32| {
            let kind = if slider > 0. { up } else { down };
            curves[kind as usize]
                .as_ref()
                .filter(|_| slider != 0.)
                .map(|unit| super::local_tone_rule::at(unit, slider))
        };
        let shadows = scaled(
            &rule,
            RuleCurve::ShadowsUp,
            RuleCurve::ShadowsDown,
            sliders.shadows,
        );
        let highlights = scaled(
            &rule,
            RuleCurve::HighlightsUp,
            RuleCurve::HighlightsDown,
            sliders.highlights,
        );
        let shadows_pix = scaled(
            &rule_pix,
            RuleCurve::ShadowsUp,
            RuleCurve::ShadowsDown,
            sliders.shadows,
        );
        let highlights_pix = scaled(
            &rule_pix,
            RuleCurve::HighlightsUp,
            RuleCurve::HighlightsDown,
            sliders.highlights,
        );
        let pix = match (shadows_pix, highlights_pix) {
            (Some(mut s), Some(h)) => {
                for (a, b) in s.table.iter_mut().zip(&h.table) {
                    *a += b;
                }
                Some(s)
            }
            (Some(c), None) | (None, Some(c)) => Some(c),
            (None, None) => None,
        };
        // Both together: each curve gives up a fraction of its shape for a uniform gain
        // at its extreme. An HDR master keeps the sum, which is what its renders were
        // judged with.
        let pair = match &rule {
            [Some(a), Some(b), Some(c), Some(d)]
                if !sliders.hdr
                    && (local || (sliders.shadows != 0. && sliders.highlights != 0.)) =>
            {
                Some(base.rule().pair([a, b, c, d]).clone())
            }
            _ => None,
        };
        let blend = pair
            .as_ref()
            .and_then(|p| p.at(sliders.shadows, sliders.highlights));
        let (shadows, highlights) = match (blend, shadows, highlights) {
            (Some(([[fs, es], [fh, eh]], shift)), Some(mut s), Some(mut h)) => {
                let (a, b) = (
                    sliders.shadows.abs().min(1.),
                    sliders.highlights.abs().min(1.),
                );
                s.table = s.table.map(|v| v + fs * (a * es - v) + shift);
                h.table = h.table.map(|v| v + fh * (b * eh - v));
                (Some(s), Some(h))
            }
            (_, s, h) => (s, h),
        };
        let hdr_highlights = rule[RuleCurve::HighlightsUp as usize]
            .as_ref()
            .filter(|_| sliders.hdr)
            .and_then(|_| HdrHighlights::new(sliders.sensor_white));
        Self {
            width: w,
            height: h,
            base: base.clone(),
            scale: [w as f32 / source[0] as f32, h as f32 / source[1] as f32],
            shadows,
            highlights,
            pix,
            clarity,
            clarity_pos,
            clarity_pos_unit,
            clarity_detail: detail.filter(|_| sliders.mask_clarity).map(|d| {
                match &neg_clarity_weights {
                    Some(weights) => d.scaled(weights),
                    None => d.clone(),
                }
            }),
            rule,
            rule_pix,
            pair,
            hdr_highlights,
            highlights_slider: sliders.highlights,
            clarity_slider: sliders.clarity,
        }
    }
    /// Extra Clarity log2 gain produced when Highlight Priority shifts a pixel's log2
    /// luminance by `dvig` relative to its unvignetted local surround:
    /// - negative Clarity dampens `dvig` with Camera Raw's 2-stop range rolloff;
    /// - positive Clarity on a flat photo (where `clarity_rule` returns zero curves)
    ///   amplifies `dvig` by `2.0 * clarity * dvig`, matching Camera Raw 19.0.1.
    fn clarity_vignette_delta(clarity_slider: f32, cp: Option<&Curve>, dvig: f32) -> f32 {
        if dvig == 0. || clarity_slider == 0. {
            return 0.;
        }
        if clarity_slider < 0. {
            let c = clarity_slider.clamp(-1., 0.);
            0.89 * c * dvig * (-0.5 * (dvig / 2.1).powi(2)).exp()
        } else if cp.is_some_and(|c| c.table[0] == 0. && c.table[47] == 0.) {
            2.0 * clarity_slider.clamp(0., 1.) * dvig
        } else {
            0.
        }
    }
    /// Luminance gain for a pixel at camera-image sample position `x`, `y`. `lum` is the
    /// pixel's scene luminance before mask color and Exposure, matching the measurement
    /// copy that supplied the map's base and Clarity's blur.
    pub(crate) fn gain(&self, x: f32, y: f32, lum: f32) -> f32 {
        self.gain_vignetted(x, y, lum, lum)
    }
    /// As [`Self::gain`], when Highlight Priority post-crop vignette has shifted the
    /// pixel's scene luminance from `lum_unvig` to `lum_hp`: spatial bases (`base`,
    /// `clarity_base`, negative Clarity's JBU guide) stay on `lum_unvig` while pixel-level
    /// contrast curves (`pix`, `clarity_pos[1]`) evaluate `lum_hp`.
    pub(crate) fn gain_vignetted(&self, x: f32, y: f32, lum_unvig: f32, lum_hp: f32) -> f32 {
        let own_unvig = level(lum_unvig);
        let own_hp = if lum_hp == lum_unvig {
            own_unvig
        } else {
            level(lum_hp)
        };
        let dvig = own_hp - own_unvig;
        let mut ev = if self.shadows.is_some() || self.highlights.is_some() {
            let base = self.base(x, y, lum_unvig);
            self.shadows.as_ref().map_or(0., |c| c.eval(base))
                + self.highlights.as_ref().map_or(0., |c| c.eval(base))
                + self.hdr_change(base, own_hp)
        } else {
            0.
        };
        if let Some(p) = &self.pix {
            ev += p.eval(own_hp);
        }
        let cbase = if self.clarity_pos.is_some() {
            self.clarity_base(x, y, own_unvig)
        } else {
            own_unvig
        };
        let clarity = self.clarity_at(x, y, cbase, own_unvig, own_hp)
            + Self::clarity_vignette_delta(
                self.clarity_slider,
                self.clarity_pos.as_ref().map(|[_, cp]| cp),
                dvig,
            );
        (ev + clarity).exp2()
    }
    /// Point-wise Shadows and Highlights gain for a uniform color of scene luminance
    /// `lum`, where the local Laplacian base equals `level(lum)` and spatial Clarity
    /// is omitted. Used when baking a point-wise 3D `.cube` LUT.
    pub(crate) fn point_gain(&self, lum: f32) -> f32 {
        let own = level(lum);
        let mut ev = 0.;
        if let Some(c) = &self.shadows {
            ev += c.eval(own);
        }
        if let Some(c) = &self.highlights {
            ev += c.eval(own);
        }
        if let Some(p) = &self.pix {
            ev += p.eval(own);
        }
        ev.exp2()
    }
    /// As [`Self::gain`], with Shadows, Highlights and Clarity at the given slider
    /// values (a mask's added to the recipe's).
    pub(crate) fn gain_with(&self, x: f32, y: f32, lum: f32, sliders: [f32; 3]) -> f32 {
        self.gain_with_vignetted(x, y, lum, lum, sliders)
    }
    /// As [`Self::gain_with`], separating unvignetted `lum_unvig` from Highlight Priority's
    /// vignetted `lum_hp`.
    pub(crate) fn gain_with_vignetted(
        &self,
        x: f32,
        y: f32,
        lum_unvig: f32,
        lum_hp: f32,
        sliders: [f32; 3],
    ) -> f32 {
        let own_unvig = level(lum_unvig);
        let own_hp = if lum_hp == lum_unvig {
            own_unvig
        } else {
            level(lum_hp)
        };
        let dvig = own_hp - own_unvig;
        let clarity = if self.clarity_detail.is_some() || self.clarity_pos_unit.is_some() {
            if sliders[2] > 0. {
                self.clarity_pos_unit.as_ref().map_or(0., |[cb, cp]| {
                    let cbase = self.clarity_base(x, y, own_unvig);
                    (cb.eval(cbase) + cp.eval(own_hp)) * sliders[2].min(1.)
                        + Self::clarity_vignette_delta(sliders[2], Some(cp), dvig)
                })
            } else if sliders[2] < 0. {
                self.clarity_detail.as_ref().map_or(0., |d| {
                    d.at(self.clarity_sample(x, y), sliders[2], own_unvig)
                }) + Self::clarity_vignette_delta(sliders[2], None, dvig)
            } else {
                0.
            }
        } else {
            let cbase = if self.clarity_pos.is_some() {
                self.clarity_base(x, y, own_unvig)
            } else {
                own_unvig
            };
            self.clarity_at(x, y, cbase, own_unvig, own_hp)
                + Self::clarity_vignette_delta(
                    self.clarity_slider,
                    self.clarity_pos.as_ref().map(|[_, cp]| cp),
                    dvig,
                )
        };
        if sliders[0] == 0. && sliders[1] == 0. {
            return clarity.exp2();
        }
        let base = self.base(x, y, lum_unvig);
        // The rule's curve of each sign, blended toward its extreme where both sliders
        // are set (`local_tone_rule::Pair`) and scaled by the slider.
        let pair_at = self
            .pair
            .as_ref()
            .and_then(|p| p.at(sliders[0], sliders[1]));
        let blend = pair_at.map(|(b, _)| b);
        let ruled = |up: RuleCurve, down: RuleCurve, slider: f32, which: usize| {
            let kind = if slider > 0. { up } else { down };
            self.rule[kind as usize]
                .as_ref()
                .filter(|_| slider != 0.)
                .map(|unit| {
                    let gain = unit.eval(base);
                    let gain = match blend {
                        Some(b) => gain + b[which][0] * (b[which][1] - gain),
                        None => gain,
                    };
                    let pix = self.rule_pix[kind as usize]
                        .as_ref()
                        .map_or(0., |p| p.eval(own_hp));
                    let hdr = match &self.hdr_highlights {
                        Some(h) if which == 1 => h.change(own_hp, slider, gain + pix),
                        _ => 0.,
                    };
                    (gain + pix) * slider.abs().min(1.) + hdr
                })
        };
        let shadows = ruled(RuleCurve::ShadowsUp, RuleCurve::ShadowsDown, sliders[0], 0);
        let highlights = ruled(
            RuleCurve::HighlightsUp,
            RuleCurve::HighlightsDown,
            sliders[1],
            1,
        );
        let pair_shift = match (pair_at, shadows.is_some() && highlights.is_some()) {
            (Some((_, shift)), true) => shift,
            _ => 0.,
        };
        (shadows.unwrap_or(0.) + highlights.unwrap_or(0.) + pair_shift + clarity).exp2()
    }
    /// Pre-resolved evaluator for Shadows+Highlights log2 gain at map cell `i`, hoisting
    /// slider/pair/curve lookups out of the 160K-cell `shift_dark`/`shift_white` loops.
    pub(crate) fn cell_sh_eval(
        &self,
        shadows: f32,
        highlights: f32,
    ) -> impl Fn(usize) -> f32 + Sync + '_ {
        let logs: &[f32] = &self.base.logs;
        let cell_base: &[f32] = self.base.cell_base();
        let pair_at = self.pair.as_ref().and_then(|p| p.at(shadows, highlights));
        let blend = pair_at.map(|(b, _)| b);
        let s_scale = shadows.abs().min(1.);
        let h_scale = highlights.abs().min(1.);
        let s_kind = if shadows > 0. {
            RuleCurve::ShadowsUp as usize
        } else {
            RuleCurve::ShadowsDown as usize
        };
        let h_kind = if highlights > 0. {
            RuleCurve::HighlightsUp as usize
        } else {
            RuleCurve::HighlightsDown as usize
        };
        let s_curve = (shadows != 0.)
            .then(|| self.rule[s_kind].as_ref())
            .flatten();
        let s_pix = (shadows != 0.)
            .then(|| self.rule_pix[s_kind].as_ref())
            .flatten();
        let h_curve = (highlights != 0.)
            .then(|| self.rule[h_kind].as_ref())
            .flatten();
        let h_pix = (highlights != 0.)
            .then(|| self.rule_pix[h_kind].as_ref())
            .flatten();
        let pair_shift = match (pair_at, s_curve.is_some() && h_curve.is_some()) {
            (Some((_, shift)), true) => shift,
            _ => 0.,
        };
        move |i: usize| {
            let mut total = pair_shift;
            if let Some(unit) = s_curve {
                let mut gain = unit.eval(cell_base[i]);
                if let Some(b) = blend {
                    gain += b[0][0] * (b[0][1] - gain);
                }
                let pix = s_pix.map_or(0., |p| p.eval(logs[i]));
                total += (gain + pix) * s_scale;
            }
            if let Some(unit) = h_curve {
                let mut gain = unit.eval(cell_base[i]);
                if let Some(b) = blend {
                    gain += b[1][0] * (b[1][1] - gain);
                }
                let pix = h_pix.map_or(0., |p| p.eval(logs[i]));
                total += (gain + pix) * h_scale;
            }
            total
        }
    }
    /// What an HDR master's positive Highlights changes near and above white in the rule's
    /// lift at the recipe's Highlights, at a pixel of base level `base` and own level `own`.
    fn hdr_change(&self, base: f32, own: f32) -> f32 {
        let up = RuleCurve::HighlightsUp as usize;
        match (&self.hdr_highlights, &self.rule[up]) {
            (Some(h), Some(unit)) if self.highlights_slider > 0. => {
                let pix = self.rule_pix[up].as_ref().map_or(0., |p| p.eval(own));
                h.change(own, self.highlights_slider, unit.eval(base) + pix)
            }
            _ => 0.,
        }
    }
    /// What the GPU reads of this map's grids (`MapGrid`).
    pub(crate) fn grid(&self) -> MapGrid {
        MapGrid {
            base: self.base.clone(),
            guided: self.shadows.is_some()
                || self.highlights.is_some()
                || self.rule.iter().any(Option::is_some),
            clarity_base: self.clarity_pos.is_some(),
        }
    }
    /// The base level of a pixel: each of the four surrounding map corners predicts the
    /// local Laplacian level at `l` via its 3×3 linear guided model (`a·l + b`, `a ∈ [0, 1]`)
    /// with the [`LAPLACIAN_SIGMA`] remapping for detail finer than the map, and the four
    /// predictions are blended bilinearly by spatial weight. Evaluating the remapping per
    /// corner before spatial blending avoids mid-cell Jensen bumps where `a` changes across
    /// an edge, keeps `∂base/∂l` bounded across soft bokeh transitions (preventing
    /// solarization bands), and tracks sharp multi-stop silhouettes without bright-cell
    /// bleed halos.
    fn base(&self, x: f32, y: f32, lum: f32) -> f32 {
        let l = level(lum);
        let (w, h) = (self.width, self.height);
        let fx = ((x + 0.5) * self.scale[0] - 0.5).clamp(0., (w - 1) as f32);
        let fy = ((y + 0.5) * self.scale[1] - 0.5).clamp(0., (h - 1) as f32);
        let (ix, iy) = (fx as usize, fy as usize);
        let (jx, jy) = ((ix + 1).min(w - 1), (iy + 1).min(h - 1));
        let (tx, ty) = (fx - ix as f32, fy - iy as f32);
        let corners = [
            (iy * w + ix, (1. - tx) * (1. - ty)),
            (iy * w + jx, tx * (1. - ty)),
            (jy * w + ix, (1. - tx) * ty),
            (jy * w + jx, tx * ty),
        ];
        let g = self.base.guided();
        let mut out = 0f32;
        for (idx, sw) in corners {
            let lap_hat = g.a[idx] * l + g.b[idx];
            let d = g.sg[idx] * l + g.og[idx];
            out += sw * (l + (-0.5 * d * d).exp() * (lap_hat - l));
        }
        out
    }
    /// Positive Clarity's base level for a pixel at log2 luminance `own`, using the
    /// full-depth (`1×1`) local Laplacian base with the same fine-detail remapping.
    fn clarity_base(&self, x: f32, y: f32, own: f32) -> f32 {
        let d = (own - self.bilinear(x, y, &self.base.logs)) / LAPLACIAN_SIGMA;
        own + (-0.5 * d * d).exp() * (self.bilinear(x, y, self.base.clarity_laplacian()) - own)
    }
    /// Global Clarity's log2 gain at sample position `x`, `y` (negative via `ClarityField`,
    /// positive via `clarity_rule`'s base and pixel curves).
    fn clarity_at(&self, x: f32, y: f32, base: f32, own_unvig: f32, own_hp: f32) -> f32 {
        let neg = self
            .clarity
            .as_ref()
            .map_or(0., |c| c.at(self.clarity_sample(x, y), own_unvig));
        let pos = self
            .clarity_pos
            .as_ref()
            .map_or(0., |[cb, cp]| cb.eval(base) + cp.eval(own_hp));
        neg + pos
    }
    /// The same four neighbours used by bilinear reconstruction.
    fn clarity_sample(&self, x: f32, y: f32) -> super::clarity::ClaritySample {
        let fx = ((x + 0.5) * self.scale[0] - 0.5).clamp(0., (self.width - 1) as f32);
        let fy = ((y + 0.5) * self.scale[1] - 0.5).clamp(0., (self.height - 1) as f32);
        let (ix, iy) = (fx as usize, fy as usize);
        let (jx, jy) = ((ix + 1).min(self.width - 1), (iy + 1).min(self.height - 1));
        let (tx, ty) = (fx - ix as f32, fy - iy as f32);
        super::clarity::ClaritySample {
            indices: [
                iy * self.width + ix,
                iy * self.width + jx,
                jy * self.width + ix,
                jy * self.width + jx,
            ],
            weights: [
                (1. - tx) * (1. - ty),
                tx * (1. - ty),
                (1. - tx) * ty,
                tx * ty,
            ],
        }
    }
    /// `v` on this grid at camera-image sample position `x`, `y`.
    fn bilinear(&self, x: f32, y: f32, v: &[f32]) -> f32 {
        grid_sample(v, [self.width, self.height], self.scale, [x, y])
    }
}
/// `v` on a `size` grid at camera-image sample position `pos`, bilinearly; `scale` is
/// the grid's size relative to the camera image's.
pub(crate) fn grid_sample(v: &[f32], size: [usize; 2], scale: [f32; 2], pos: [f32; 2]) -> f32 {
    let [width, height] = size;
    let fx = ((pos[0] + 0.5) * scale[0] - 0.5).clamp(0., (width - 1) as f32);
    let fy = ((pos[1] + 0.5) * scale[1] - 0.5).clamp(0., (height - 1) as f32);
    let (ix, iy) = (fx as usize, fy as usize);
    let (jx, jy) = ((ix + 1).min(width - 1), (iy + 1).min(height - 1));
    let (tx, ty) = (fx - ix as f32, fy - iy as f32);
    let top = v[iy * width + ix] * (1. - tx) + v[iy * width + jx] * tx;
    let bottom = v[jy * width + ix] * (1. - tx) + v[jy * width + jx] * tx;
    top * (1. - ty) + bottom * ty
}
/// How much stronger an HDR master's Clarity is near light above white, the base level
/// (log2 scene luminance) that counts as that light, and how near (a fraction of the
/// long edge). Camera Raw 18.7's HDR Clarity departs from its SDR one only beside light
/// above white, where its local contrast is no longer compressed by white: there it
/// lifts the dark side and pulls the light side further (Clarity −50 on the Nikon Z 8
/// photo: −0.53 stop just under white against −0.26 in SDR). Fitted on the twelve
/// validation and holdout photos (docs/records/hdr-stage1-results.md#presence).
const HDR_CLARITY_NEAR_GAIN: f32 = 1.5;
const HDR_CLARITY_LIGHT: f32 = -1.;
const HDR_CLARITY_NEAR: f32 = 0.016;
/// Clarity's per-cell weight in an HDR master: [`HDR_CLARITY_NEAR_GAIN`] within
/// [`HDR_CLARITY_NEAR`] of light above [`HDR_CLARITY_LIGHT`], softened over half that
/// distance, and 1 elsewhere.
fn hdr_clarity_weights(base: &MapBase) -> Vec<f32> {
    let (w, h) = (base.width, base.height);
    let r = ((HDR_CLARITY_NEAR * w.max(h) as f32).round() as usize).max(1);
    let light: Vec<f32> = base
        .lum
        .iter()
        .map(|y| {
            if level(*y) > HDR_CLARITY_LIGHT {
                1.
            } else {
                0.
            }
        })
        .collect();
    let near = blur(&dilate(&light, w, h, r), w, h, (r / 2).max(1));
    near.into_iter()
        .map(|n| 1. + (HDR_CLARITY_NEAR_GAIN - 1.) * n)
        .collect()
}
/// The largest value over a (2r+1)² window, clamped at the borders.
fn dilate(x: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let pass = |src: &[f32], horizontal: bool| -> Vec<f32> {
        (0..w * h)
            .map(|i| {
                let (px, py) = (i % w, i / w);
                (0..=2 * r)
                    .map(|d| {
                        let d = d as isize - r as isize;
                        let (qx, qy) = if horizontal {
                            ((px as isize + d).clamp(0, w as isize - 1) as usize, py)
                        } else {
                            (px, (py as isize + d).clamp(0, h as isize - 1) as usize)
                        };
                        src[qy * w + qx]
                    })
                    .fold(f32::MIN, f32::max)
            })
            .collect()
    };
    pass(&pass(x, true), false)
}
/// Deep-shadow smoothstep taper for negative Clarity on SDR rendered files: fades
/// negative Clarity smoothly from -5.0 EV down to zero at -7.5 EV, where rendered
/// pseudo-scenes lack a RAW `default_black` toe and the RAW bilateral fit otherwise
/// over-lifts deep shadows.
fn rendered_neg_clarity_weights(base: &MapBase) -> Vec<f32> {
    base.logs
        .iter()
        .map(|&l| {
            let u = ((l - (-7.5)) / (-5.0 - (-7.5))).clamp(0., 1.);
            u * u * (3. - 2. * u)
        })
        .collect()
}
/// Mean over a (2r+1)² window, clamped at the borders, via running sums.
pub(crate) fn blur(x: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let scale = (2 * r + 1) as f64;
    let r_i = r as isize;
    let w_i = w as isize;
    let h_i = h as isize;

    // Horizontal pass into a flat buffer, zero per-row allocations.
    let mut rows = vec![0f32; x.len()];
    rows.par_chunks_exact_mut(w)
        .zip(x.par_chunks_exact(w))
        .for_each(|(out, row)| {
            let mut sum = 0f64;
            for k in -r_i..=r_i {
                sum += row[k.clamp(0, w_i - 1) as usize] as f64;
            }
            for (i, dst) in out.iter_mut().enumerate().take(w) {
                *dst = (sum / scale) as f32;
                let add = (i as isize + r_i + 1).clamp(0, w_i - 1) as usize;
                let sub = (i as isize - r_i).clamp(0, w_i - 1) as usize;
                sum += row[add] as f64 - row[sub] as f64;
            }
        });

    // Vertical pass over contiguous column strips (keeps rows L1-resident with zero transpose).
    const STRIP: usize = 64;
    let mut out = vec![0f32; x.len()];
    let strips = w.div_ceil(STRIP);
    let strip_bufs: Vec<Vec<f32>> = (0..strips)
        .into_par_iter()
        .map(|s| {
            let c0 = s * STRIP;
            let c1 = (c0 + STRIP).min(w);
            let sw = c1 - c0;
            let mut sums = [0f64; STRIP];
            for k in -r_i..=r_i {
                let row = &rows[k.clamp(0, h_i - 1) as usize * w + c0..][..sw];
                for j in 0..sw {
                    sums[j] += row[j] as f64;
                }
            }
            let mut buf = vec![0f32; h * sw];
            for y in 0..h {
                let dst = &mut buf[y * sw..(y + 1) * sw];
                let add_row =
                    &rows[(y as isize + r_i + 1).clamp(0, h_i - 1) as usize * w + c0..][..sw];
                let sub_row = &rows[(y as isize - r_i).clamp(0, h_i - 1) as usize * w + c0..][..sw];
                for j in 0..sw {
                    dst[j] = (sums[j] / scale) as f32;
                    sums[j] += add_row[j] as f64 - sub_row[j] as f64;
                }
            }
            buf
        })
        .collect();
    out.par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            for (s, buf) in strip_bufs.iter().enumerate() {
                let c0 = s * STRIP;
                let c1 = (c0 + STRIP).min(w);
                let sw = c1 - c0;
                row[c0..c1].copy_from_slice(&buf[y * sw..(y + 1) * sw]);
            }
        });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_do_not_solarize_a_bright_spot_in_a_dark_scene() {
        let w = 240;
        let lum: Vec<f32> = (0..w * w)
            .map(|i| {
                let r = (i % w) as f32 - 120.;
                let y = (i / w) as f32 - 120.;
                let radius = r.hypot(y);
                (-7. + 7. * ((45. - radius) / 25.).clamp(0., 1.)).exp2()
            })
            .collect();
        let m = LocalToneMap::from_luminance(
            lum.clone(),
            [w as u32; 2],
            [w as u32; 2],
            Sliders {
                highlights: -1.,
                ..Default::default()
            },
            true,
        );
        let out = |x: usize| {
            let y = lum[120 * w + x];
            let global = m.gain(x as f32, 120., y);
            let masked = m.gain_with(x as f32, 120., y, [0., -1., 0.]);
            assert!((global - masked).abs() < 1e-5);
            y * global
        };
        let centre = out(120);
        let rim = (121..165).map(out).fold(0., f32::max);
        // Camera Raw also has a modest edge lift on a clipped plateau: on this
        // probe the rim/centre ratio is 1.30. The broken fit produces 2.20.
        assert!(rim <= centre * 1.35, "centre {centre}, rim {rim}");
    }

    #[test]
    fn dilate_takes_the_largest_value_in_the_window() {
        let mut x = vec![0.; 7 * 5];
        x[2 * 7 + 3] = 1.;
        let d = dilate(&x, 7, 5, 1);
        let lit: Vec<usize> = (0..35).filter(|i| d[*i] == 1.).collect();
        assert_eq!(
            lit,
            [
                7 + 2,
                7 + 3,
                7 + 4,
                14 + 2,
                14 + 3,
                14 + 4,
                21 + 2,
                21 + 3,
                21 + 4
            ]
        );
        assert!(dilate(&[2.; 12], 4, 3, 2).iter().all(|v| *v == 2.));
    }

    #[test]
    fn blur_preserves_constants_and_means() {
        let x = vec![2.; 30];
        assert!(blur(&x, 6, 5, 2).iter().all(|v| (v - 2.).abs() < 1e-6));
        let mut x = vec![0.; 25];
        x[12] = 25.;
        let b = blur(&x, 5, 5, 1);
        assert!((b[12] - 25. / 9.).abs() < 1e-5);
    }

    #[test]
    fn negative_highlights_pull_a_bright_block_in_a_dark_frame() {
        // A block 10 stops over a dark frame, flat or in 2-pixel stripes. The global
        // rule (`local_tone_rule`) pulls the block from its place at the top of the
        // photo's histogram; stripes are read through the base like the flat block.
        let w = 256;
        let block = |stripes: bool| -> Vec<f32> {
            (0..w * w)
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    let inside = (88..168).contains(&x) && (88..168).contains(&y);
                    if inside && (!stripes || y / 2 % 2 == 0) {
                        1.
                    } else {
                        (-10_f32).exp2()
                    }
                })
                .collect()
        };
        let pull = |stripes: bool| {
            let lum = block(stripes);
            let m = LocalToneMap::from_luminance(
                lum,
                [w as u32; 2],
                [w as u32; 2],
                Sliders {
                    highlights: -1.,
                    ..Default::default()
                },
                false,
            );
            m.gain(128., 128., 1.).log2()
        };
        let (flat, striped) = (pull(false), pull(true));
        assert!(flat < -1.5, "flat {flat}");
        assert!(
            (striped - flat).abs() < 2.,
            "flat {flat}, striped {striped}"
        );
    }

    #[test]
    fn an_hdr_masters_clarity_is_stronger_beside_light_above_white() {
        // A frame 3 stops under white with a block 2 stops over it on the left: Clarity's
        // gain is the SDR map's far from the block, and up to HDR_CLARITY_NEAR_GAIN times
        // it beside the block (softened at the edge of the near zone).
        let (w, h) = (256usize, 128usize);
        let lum: Vec<f32> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let texture = if (x / 3 + y / 3) % 2 == 0 { 1.1 } else { 0.9 };
                if (20..60).contains(&x) && (40..90).contains(&y) {
                    4.
                } else {
                    0.125 * texture
                }
            })
            .collect();
        let map = |clarity: f32, hdr: bool| {
            LocalToneMap::from_luminance(
                lum.clone(),
                [w as u32, h as u32],
                [w as u32, h as u32],
                Sliders {
                    clarity,
                    hdr,
                    ..Default::default()
                },
                false,
            )
        };
        let (sdr, hdr) = (map(-0.5, false), map(-0.5, true));
        let at = |m: &LocalToneMap, x: usize, y: usize| {
            let l = lum[y * w + x];
            m.gain(x as f32, y as f32, l).log2()
        };
        // Far from the block (more than the near distance plus its softening).
        assert_eq!(at(&hdr, 230, 64), at(&sdr, 230, 64));
        // Just beside it, where its local contrast moves the gain.
        let (s, d) = (at(&sdr, 62, 64), at(&hdr, 62, 64));
        assert!(s.abs() > 1e-3, "{s}");
        let ratio = d / s;
        assert!(
            ratio > 1.2 && ratio <= HDR_CLARITY_NEAR_GAIN + 1e-3,
            "{s} {d}"
        );
        // Positive Clarity renders unboosted in HDR even right beside light above white.
        let (pos_sdr, pos_hdr) = (map(0.5, false), map(0.5, true));
        let (ps, pd) = (at(&pos_sdr, 62, 64), at(&pos_hdr, 62, 64));
        assert!(ps.abs() > 1e-3, "{ps}");
        assert_eq!(
            pd, ps,
            "positive HDR Clarity must not apply near-white boost"
        );
    }

    #[test]
    fn highlights_tail_pulls_the_edge_of_a_large_block_like_its_inside() {
        // The few pixels around an edge of the block include the dark frame, so their
        // plain mean is low; the tail must still pull the block's first pixels as far
        // as its inside, or the block gets a bright rim.
        let w = 256;
        let lum: Vec<f32> = (0..w * w)
            .map(|i| {
                let inside = (88..168).contains(&(i % w)) && (88..168).contains(&(i / w));
                if inside { 1. } else { (-10_f32).exp2() }
            })
            .collect();
        let m = LocalToneMap::from_luminance(
            lum,
            [w as u32; 2],
            [w as u32; 2],
            Sliders {
                highlights: -1.,
                ..Default::default()
            },
            false,
        );
        let at = |x: f32| m.gain(x, 128., 1.).log2();
        let inside = at(128.);
        for x in [88., 89., 90.] {
            assert!(at(x) < inside + 1., "x {x}: {}, inside {inside}", at(x));
        }
    }

    /// A 240 × 160 map of log2 luminance -2.5 with ±0.3 stops of pixel noise, `dark`
    /// rectangles (x, y, width, height) 4 stops darker, as scene luminance.
    fn scene(dark: &[[usize; 4]]) -> Vec<f32> {
        let (w, h) = (240, 160);
        (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let noise = ((i as u32).wrapping_mul(2_654_435_761) >> 16) as f32 / 65536. - 0.5;
                let inside = dark.iter().any(|[dx, dy, dw, dh]| {
                    (*dx..dx + dw).contains(&x) && (*dy..dy + dh).contains(&y)
                });
                (-2.5 + 0.6 * noise - if inside { 4. } else { 0. }).exp2()
            })
            .collect()
    }
    fn map(lum: &[f32], shadows: f32, local: bool) -> LocalToneMap {
        let sliders = Sliders {
            shadows,
            ..Default::default()
        };
        LocalToneMap::from_luminance(lum.to_vec(), [240, 160], [240, 160], sliders, local)
    }

    #[test]
    fn positive_shadows_lifts_dark_areas_by_the_photo_rule() {
        // Dark areas 4 stops under a textured surround are lifted by the global rule
        // (`local_tone_rule`), the large one and the small one alike at the same level.
        let lum = scene(&[[20, 30, 100, 100], [190, 75, 8, 8]]);
        let m = map(&lum, 1., false);
        let at = |x: usize, y: usize| m.gain(x as f32, y as f32, lum[y * 240 + x]).log2();
        let (large, small) = (at(70, 80), at(194, 79));
        assert!(large > 0.5 && small > 0.2, "large {large}, small {small}");
        // The surround is hardly changed.
        assert!(at(200, 20).abs() < 0.3, "{}", at(200, 20));
    }

    #[test]
    fn masks_read_the_same_shadows_as_the_slider() {
        // `gain_with` (masks) and `gain` (the global slider) are one operator.
        let lum = scene(&[[20, 30, 100, 100], [190, 75, 8, 8]]);
        for s in [-1., -0.3, 0.4, 1.] {
            let global = map(&lum, s, false);
            let masked = map(&lum, s, true);
            for (x, y) in [(70, 80), (194, 79), (200, 20), (5, 155)] {
                let l = lum[y * 240 + x];
                let (x, y) = (x as f32, y as f32);
                let a = global.gain(x, y, l);
                let b = masked.gain_with(x, y, l, [s, 0., 0.]);
                assert!((a - b).abs() < 1e-4 * a, "s {s}: {a} against {b}");
            }
        }
    }

    #[test]
    fn the_rule_is_built_for_either_sign_and_for_masks() {
        let lum = scene(&[[20, 30, 100, 100]]);
        // Neither slider and no mask: nothing to read.
        assert!(map(&lum, 0., false).rule.iter().all(Option::is_none));
        for s in [-0.6, 0.6] {
            let m = map(&lum, s, false);
            assert!(m.rule.iter().all(Option::is_some) && m.shadows.is_some());
        }
        // Masks may move Shadows or Highlights either way anywhere, so the curves are
        // there for them.
        assert!(map(&lum, 0., true).rule.iter().all(Option::is_some));
    }

    #[test]
    fn negative_shadows_darkens_and_positive_highlights_lifts_by_the_rule() {
        // A dark area in a textured surround: the rule's curves of the two signs it
        // took over from the fitted tables keep their direction at every level, and
        // scale with the slider.
        let lum = scene(&[[20, 30, 100, 100]]);
        let m = map(&lum, -1., false);
        let curve = |kind: RuleCurve| m.rule[kind as usize].as_ref().unwrap();
        let (down, up) = (
            curve(RuleCurve::ShadowsDown),
            curve(RuleCurve::HighlightsUp),
        );
        assert!(down.table.iter().all(|g| *g <= 0.) && down.table.iter().any(|g| *g < -0.2));
        assert!(up.table.iter().all(|g| *g >= 0.) && up.table.iter().any(|g| *g > 0.2));
        let half = map(&lum, -0.5, false);
        let (full, half) = (m.shadows.as_ref().unwrap(), half.shadows.as_ref().unwrap());
        for (f, h) in full.table.iter().zip(&half.table) {
            assert!((h - 0.5 * f).abs() < 1e-6, "{h} against half of {f}");
        }
    }

    fn both(lum: &[f32], shadows: f32, highlights: f32, local: bool, hdr: bool) -> LocalToneMap {
        let sliders = Sliders {
            shadows,
            highlights,
            hdr,
            ..Default::default()
        };
        LocalToneMap::from_luminance(lum.to_vec(), [240, 160], [240, 160], sliders, local)
    }

    #[test]
    fn shadows_and_highlights_together_blend_each_curve_toward_its_extreme() {
        // With both sliders set, each one's table is its rule curve blended toward a
        // uniform gain at the curve's extreme by the pair's fraction, then scaled by
        // the slider; with one slider at 0 the other's table is the rule's alone.
        let lum = scene(&[[20, 30, 100, 100], [190, 75, 8, 8]]);
        for (s, h) in [(0.8, -0.6), (-0.5, 1.), (1., 1.), (-0.3, -0.9)] {
            let m = both(&lum, s, h, false, false);
            let pair = m.pair.as_ref().expect("both sliders are set");
            let ([[fs, es], [fh, eh]], shift) = pair.at(s, h).unwrap();
            assert!((0. ..=1.).contains(&fs) && (0. ..=1.).contains(&fh));
            assert!(shift.is_finite() && shift.abs() <= 1.5);
            let unit = |kind: RuleCurve| m.rule[kind as usize].as_ref().unwrap();
            let (us, uh) = (
                unit(if s > 0. {
                    RuleCurve::ShadowsUp
                } else {
                    RuleCurve::ShadowsDown
                }),
                unit(if h > 0. {
                    RuleCurve::HighlightsUp
                } else {
                    RuleCurve::HighlightsDown
                }),
            );
            let (ts, th) = (m.shadows.as_ref().unwrap(), m.highlights.as_ref().unwrap());
            for i in 0..48 {
                let want = s.abs() * (us.table[i] + fs * (es - us.table[i])) + shift;
                assert!((ts.table[i] - want).abs() < 1e-5, "Shadows {s}, {h}: {i}");
                let want = h.abs() * (uh.table[i] + fh * (eh - uh.table[i]));
                assert!(
                    (th.table[i] - want).abs() < 1e-5,
                    "Highlights {s}, {h}: {i}"
                );
            }
            // Equal half sliders scale the uniform shift linearly; vanishing either
            // slider makes the shift vanish smoothly.
            let (_, full_shift) = pair.at(s.signum(), h.signum()).unwrap();
            let (_, half_shift) = pair.at(0.5 * s.signum(), 0.5 * h.signum()).unwrap();
            assert!((half_shift - 0.5 * full_shift).abs() < 1e-5);
            let (_, tiny_shift) = pair.at(1e-4 * s.signum(), h.signum()).unwrap();
            assert!(tiny_shift.abs() < 1e-3);
            assert!(pair.at(s, 0.).is_none() && pair.at(0., h).is_none());
            // One slider alone renders as before.
            let alone = both(&lum, s, 0., false, false);
            assert!(alone.pair.is_none());
            let alone = alone.shadows.unwrap();
            for (got, unit) in alone.table.iter().zip(&us.table) {
                assert_eq!(*got, unit * s.abs());
            }
        }
    }

    #[test]
    fn a_mask_that_sets_the_other_slider_renders_as_the_two_sliders_do() {
        // Shadows from the recipe and Highlights from a mask (or both from a mask) give
        // the gain the same two global values give, at every sign combination.
        let lum = scene(&[[20, 30, 100, 100], [190, 75, 8, 8]]);
        let masks = both(&lum, 0., 0., true, false);
        for (s, h) in [(0.8, -0.6), (-0.5, 1.), (1., 0.25), (-0.3, -0.9), (0.7, 0.)] {
            let global = both(&lum, s, h, false, false);
            for (x, y) in [(70, 80), (194, 79), (200, 20), (10, 150)] {
                let l = lum[y * 240 + x];
                let (x, y) = (x as f32, y as f32);
                let want = global.gain(x, y, l).log2();
                let got = masks.gain_with(x, y, l, [s, h, 0.]).log2();
                assert!(
                    (got - want).abs() < 2e-5,
                    "{s}, {h} at {x}, {y}: {got} against {want}"
                );
            }
        }
    }

    #[test]
    fn an_hdr_master_keeps_the_sum_of_shadows_and_highlights() {
        let lum = scene(&[[20, 30, 100, 100]]);
        let m = both(&lum, 0.8, -0.6, false, true);
        assert!(m.pair.is_none());
        let unit = |kind: RuleCurve| m.rule[kind as usize].as_ref().unwrap();
        let shadows = m.shadows.as_ref().unwrap();
        for (got, unit) in shadows.table.iter().zip(&unit(RuleCurve::ShadowsUp).table) {
            assert_eq!(*got, unit * 0.8);
        }
    }

    /// A frame from 4 stops under the map's graphics white (own level −1.1) on the left
    /// to 4 over it on the right, textured, with a bright block in its middle.
    fn ramp() -> Vec<f32> {
        let (w, h) = (240, 160);
        (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let noise = ((i as u32).wrapping_mul(2_654_435_761) >> 16) as f32 / 65536. - 0.5;
                let block = (100..140).contains(&x) && (60..100).contains(&y);
                (-5.1 + 8. * x as f32 / w as f32 + 0.4 * noise + if block { 1.5 } else { 0. })
                    .exp2()
            })
            .collect()
    }
    fn highlights_map(lum: &[f32], highlights: f32, hdr: bool, local: bool) -> LocalToneMap {
        let sliders = Sliders {
            highlights,
            hdr,
            sensor_white: 2.5,
            ..Default::default()
        };
        LocalToneMap::from_luminance(lum.to_vec(), [240, 160], [240, 160], sliders, local)
    }

    #[test]
    fn an_hdr_masters_positive_highlights_saturate_under_the_sensor_white() {
        let lum = ramp();
        for h in [0.25, 0.5, 1.] {
            let sdr = highlights_map(&lum, h, false, false);
            let hdr = highlights_map(&lum, h, true, false);
            assert!(sdr.hdr_highlights.is_none());
            let shape = hdr.hdr_highlights.unwrap();
            let ceiling = shape.ceiling;
            let mut above = 0;
            for i in (0..lum.len()).step_by(7) {
                let (x, y, l) = ((i % 240) as f32, (i / 240) as f32, lum[i]);
                let (own, a, b) = (level(l), sdr.gain(x, y, l).log2(), hdr.gain(x, y, l).log2());
                if own <= shape.start() {
                    // Under the reshaping the rule renders as in SDR, bit for bit: this
                    // ramp's lifts there stay far under the ceiling.
                    assert_eq!(a, b, "{h} at {x}, {y}");
                } else {
                    // Through the fade and where it applies in full nothing is lifted
                    // past the ceiling.
                    assert!(
                        own + b < ceiling.max(own) + 1e-4,
                        "{h} at {x}, {y}: {own} + {b}"
                    );
                    above += usize::from(own >= shape.knee);
                }
            }
            assert!(above > 500, "{above}");
        }
        // Negative Highlights is the rule's, as in SDR.
        let sdr = highlights_map(&lum, -0.5, false, false);
        let hdr = highlights_map(&lum, -0.5, true, false);
        for i in (0..lum.len()).step_by(7) {
            let (x, y, l) = ((i % 240) as f32, (i / 240) as f32, lum[i]);
            assert_eq!(sdr.gain(x, y, l), hdr.gain(x, y, l));
        }
    }

    #[test]
    fn masks_read_an_hdr_masters_highlights_as_the_slider_does() {
        let lum = ramp();
        for h in [-0.5, 0.3, 1.] {
            let global = highlights_map(&lum, h, true, false);
            let masked = highlights_map(&lum, h, true, true);
            for i in (0..lum.len()).step_by(13) {
                let (x, y, l) = ((i % 240) as f32, (i / 240) as f32, lum[i]);
                let a = global.gain(x, y, l).log2();
                let b = masked.gain_with(x, y, l, [0., h, 0.]).log2();
                assert!((a - b).abs() < 1e-4, "{h} at {x}, {y}: {a} against {b}");
            }
        }
        // A mask that adds Highlights reads it as a global slider of their sum would.
        let sum = highlights_map(&lum, 0.8, true, false);
        let masked = highlights_map(&lum, 0.3, true, true);
        for i in (0..lum.len()).step_by(13) {
            let (x, y, l) = ((i % 240) as f32, (i / 240) as f32, lum[i]);
            let a = sum.gain(x, y, l).log2();
            let b = masked.gain_with(x, y, l, [0., 0.8, 0.]).log2();
            assert!((a - b).abs() < 1e-4, "at {x}, {y}: {a} against {b}");
        }
    }

    #[test]
    fn non_finite_luminance_does_not_overflow_laplacian_base() {
        let base = MapBase::new(vec![0.1, 0.2, f32::INFINITY, f32::NAN], [2, 2]);
        assert!(base.logs.iter().all(|v| v.is_finite()));
        assert!(base.laplacian.iter().all(|v| v.is_finite()));
        assert!(base.clarity_laplacian().iter().all(|v| v.is_finite()));
        let map = LocalToneMap::from_base(
            &std::sync::Arc::new(base),
            [2, 2],
            Sliders {
                shadows: 1.,
                highlights: -1.,
                clarity: 1.,
                ..Default::default()
            },
            false,
        );
        assert!(map.gain(0., 0., 0.1).is_finite());
    }

    #[test]
    fn clarity_laplacian_matches_full_1x1_collapse_and_preserves_constants() {
        use super::super::laplacian::Plane;
        use rawmakase_cancel::Cancel;

        // Constant image preserves value exactly.
        let c_base = MapBase::new(vec![0.25; 64 * 48], [64, 48]);
        let want_c = level(0.25);
        assert!(
            c_base
                .clarity_laplacian()
                .iter()
                .all(|&v| (v - want_c).abs() < 1e-6)
        );

        // Non-square mixed even/odd dimensions with a sharp high-contrast step and smooth
        // gradient: check constant preservation, center-of-mass symmetry down to 1×1,
        // 90° rotation invariance, and global/masked agreement.
        let (w, h) = (64usize, 45usize);
        let lum: Vec<f32> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let ev = if x < w / 2 {
                    -1.0 - 0.5 * (y as f32 / h as f32)
                } else {
                    -5.5 + 0.4 * ((x * 3 + y * 5) as f32 * 0.2).sin()
                };
                ev.exp2()
            })
            .collect();
        let mb = MapBase::new(lum.clone(), [w as u32, h as u32]);
        let got = mb.clarity_laplacian();

        // Center of mass of a linear ramp stays at 0.5000 all the way to 1×1.
        let ramp = Plane {
            w,
            h,
            data: (0..w * h)
                .map(|i| (i % w) as f32 / (w - 1) as f32)
                .collect(),
        };
        let mut p = ramp;
        while p.w > 1 || p.h > 1 {
            p = p.down_sym(Cancel::NEVER);
            let mean: f32 = p.data.iter().sum::<f32>() / p.data.len() as f32;
            assert!(
                (mean - 0.5).abs() < 1e-5,
                "down_sym drifted center of mass at {}×{}: {mean}",
                p.w,
                p.h
            );
        }

        // Exact 90° rotation invariance of the symmetric 1×1 local Laplacian base.
        let mut lum_rot = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                // (x, y) in w×h -> (h - 1 - y, x) in h×w
                lum_rot[x * h + (h - 1 - y)] = lum[y * w + x];
            }
        }
        let mb_rot = MapBase::new(lum_rot, [h as u32, w as u32]);
        let got_rot = mb_rot.clarity_laplacian();
        let mut max_rot_err = 0f32;
        for y in 0..h {
            for x in 0..w {
                let a = got[y * w + x];
                let b = got_rot[x * h + (h - 1 - y)];
                max_rot_err = max_rot_err.max((a - b).abs());
            }
        }
        assert!(
            max_rot_err < 1e-5,
            "symmetric 1×1 clarity_laplacian broke 90° rotation invariance: max_err={max_rot_err}"
        );
        // Verify global vs masked positive Clarity agree bit-close on the 1×1 base.
        let arc = std::sync::Arc::new(mb);
        let global = LocalToneMap::from_base(
            &arc,
            [w as u32, h as u32],
            Sliders {
                clarity: 0.75,
                ..Default::default()
            },
            false,
        );
        let masked = LocalToneMap::from_base(
            &arc,
            [w as u32, h as u32],
            Sliders {
                mask_clarity: true,
                ..Default::default()
            },
            false,
        );
        for (x, y) in [(5, 5), (30, 25), (60, 40)] {
            let l = lum[y * w + x];
            let g = global.gain(x as f32, y as f32, l);
            let m = masked.gain_with(x as f32, y as f32, l, [0., 0., 0.75]);
            assert!((g - m).abs() < 1e-5, "at ({x},{y}): global={g} masked={m}");
        }
        // Degenerate 1×1 and 1×N dimensions stay finite and preserve constants.
        let one = MapBase::new(vec![0.5], [1, 1]);
        assert!((one.clarity_laplacian()[0] - level(0.5)).abs() < 1e-6);
        let strip = MapBase::new(vec![0.25; 17], [17, 1]);
        assert!(
            strip
                .clarity_laplacian()
                .iter()
                .all(|&v| (v - level(0.25)).abs() < 1e-6)
        );
    }

    #[test]
    fn highlights_do_not_halo_dark_background_outside_bright_edge_when_upsampling() {
        // A 512x341 map upsampled ~12x onto a 24 MP photo: a sharp bright object (0 EV)
        // on a smooth dark background (-3.6 EV over a -6 EV outer frame, so the map's
        // background sits on the steep shoulder of Highlights -100). Dark full-res pixels
        // 1..12 px outside the bright edge — including ones inside a straddling map cell
        // whose 4 bilinear corners are bright-contaminated — must not get pulled dark by
        // bilinear bleed from the bright object.
        let (mw, mh) = (64usize, 64usize);
        let scale = 12usize;
        let (sw, sh) = (mw * scale, mh * scale);
        // Box-reduced map luminance of a 768x768 full-res scene:
        // - outer border (dist > 220 px from center): -6.0 EV
        // - mid-dark background (outside bright square [280..480, 280..480]): -3.6 EV
        // - bright square [280..480, 280..480]: 0.0 EV
        // Note 280 is 23.333 map cells, so cell 23 straddles the edge (2/3 bright, 1/3 dark).
        let full_lum = |x: usize, y: usize| -> f32 {
            if (280..480).contains(&x) && (280..480).contains(&y) {
                1.
            } else {
                let d = (x as f32 - 380.).hypot(y as f32 - 380.);
                if d > 220. {
                    (-6f32).exp2()
                } else {
                    (-3.6f32).exp2()
                }
            }
        };
        let mut map_lum = vec![0f32; mw * mh];
        for my in 0..mh {
            for mx in 0..mw {
                let mut sum = 0f32;
                for dy in 0..scale {
                    for dx in 0..scale {
                        sum += full_lum(mx * scale + dx, my * scale + dy);
                    }
                }
                map_lum[my * mw + mx] = sum / (scale * scale) as f32;
            }
        }
        let m = LocalToneMap::from_luminance(
            map_lum,
            [mw as u32, mh as u32],
            [sw as u32, sh as u32],
            Sliders {
                highlights: -1.,
                ..Default::default()
            },
            false,
        );
        let bg = (-3.6f32).exp2();
        // Compare against the last pure-background map cell (mx = 22) just outside the
        // straddling boundary cell (mx = 23): upsampling must not introduce a dark halo
        // beyond the map's own base level.
        let near_map_center = m.gain(22. * scale as f32 + 5.5, 380., bg).log2();
        let mut worst_drop = 0f32;
        for x in 256..280 {
            let ev = m.gain(x as f32, 380., bg).log2();
            worst_drop = worst_drop.min(ev - near_map_center);
        }
        assert!(
            worst_drop > -0.1,
            "dark halo outside bright edge: worst_drop={worst_drop:+.3} EV (near_map_center={near_map_center:+.3} EV)"
        );
    }

    #[test]
    fn highlights_do_not_solarize_soft_bokeh_edge_when_upsampling() {
        // A 512 px map upsampled ~16x onto a high-resolution photo: a bright sky (0 EV)
        // transitions across an out-of-focus bokeh treeline (smooth ramp over 28 full-res
        // pixels, ~1.75 map cells) into dark foliage (-3.5 EV). Under Highlights -100 (and
        // Shadows +100), the upsampled base slope `∂base/∂l` must stay bounded so
        // `l + G_base(base)` stays monotone with no dark trough or bright outline band.
        let (mw, mh) = (64usize, 32usize);
        let scale = 16usize;
        let (sw, sh) = (mw * scale, mh * scale);
        let full_lum = |x: usize, y: usize| -> f32 {
            // Left: bright sky (0 EV), ramp over x in [480..508] to dark treeline (-3.5 EV),
            // far right: darker shadows (-6 EV) so the scene histogram drives a strong curve.
            let t = if y < 64 {
                0.
            } else {
                ((x as f32 - 480.) / 28.).clamp(0., 1.)
            };
            let s = t * t * (3. - 2. * t);
            let ev = if x >= 800 { -6. } else { -3.5 * s };
            ev.exp2()
        };
        let mut map_lum = vec![0f32; mw * mh];
        for my in 0..mh {
            for mx in 0..mw {
                let mut sum = 0f32;
                for dy in 0..scale {
                    for dx in 0..scale {
                        sum += full_lum(mx * scale + dx, my * scale + dy);
                    }
                }
                map_lum[my * mw + mx] = sum / (scale * scale) as f32;
            }
        }
        let base = std::sync::Arc::new(MapBase::new(map_lum, [mw as u32, mh as u32]));
        for (label, sliders, tol) in [
            (
                "highlights-100",
                Sliders {
                    highlights: -1.,
                    ..Default::default()
                },
                1e-4,
            ),
            (
                "shadows+100",
                Sliders {
                    shadows: 1.,
                    ..Default::default()
                },
                0.01,
            ),
        ] {
            let m = LocalToneMap::from_base(&base, [sw as u32, sh as u32], sliders, false);
            let y = 256usize;
            // Across the falling bokeh ramp [480..=508], output luminance must stay
            // monotone non-increasing (no dark trough + bright ridge solarization band;
            // Shadows +100 allows ≤ 0.01 EV of normal coarse-base local-contrast lift
            // near the flat toe of the smoothstep).
            let mut prev = {
                let l0 = full_lum(480, y);
                (l0 * m.gain(480., y as f32, l0)).log2()
            };
            for x in 481..=508 {
                let lum = full_lum(x, y);
                let cur = (lum * m.gain(x as f32, y as f32, lum)).log2();
                assert!(
                    cur <= prev + tol,
                    "{label}: solarization reversal at x={x}: {prev:+.4} -> {cur:+.4} EV (delta {:+.4} EV)",
                    cur - prev
                );
                prev = cur;
            }
        }
        // Verify MapGrid layout omits guided planes for Clarity-only and stacks them
        // cleanly before clarity_laplacian when both are active.
        let clarity_only = LocalToneMap::from_base(
            &base,
            [sw as u32, sh as u32],
            Sliders {
                clarity: 1.,
                ..Default::default()
            },
            false,
        )
        .grid();
        assert_eq!(clarity_only.guided_at(), None);
        assert_eq!(clarity_only.clarity_base_at(), Some(clarity_only.cells()));
        assert_eq!(clarity_only.values().len(), 2 * clarity_only.cells());

        let hl_only = LocalToneMap::from_base(
            &base,
            [sw as u32, sh as u32],
            Sliders {
                highlights: -1.,
                ..Default::default()
            },
            false,
        )
        .grid();
        assert_eq!(hl_only.guided_at(), Some(hl_only.cells()));
        assert_eq!(hl_only.clarity_base_at(), None);
        assert_eq!(hl_only.values().len(), 5 * hl_only.cells());
        assert!(!hl_only.same(&clarity_only));

        let both = LocalToneMap::from_base(
            &base,
            [sw as u32, sh as u32],
            Sliders {
                highlights: -1.,
                clarity: 1.,
                ..Default::default()
            },
            false,
        )
        .grid();
        assert_eq!(both.guided_at(), Some(both.cells()));
        assert_eq!(both.clarity_base_at(), Some(5 * both.cells()));
        assert_eq!(both.values().len(), 6 * both.cells());
        assert!(!both.same(&hl_only));
    }

    #[test]
    fn upsampling_bokeh_and_edge_matrix_stays_monotone_and_bounded() {
        // High-upsampling synthetic matrix (12x = 24 MP, 18x = 61 MP) covering sub-cell
        // to multi-cell bokeh widths, 2.5–5.0 stop contrasts, sub-cell phase shifts, and
        // all Shadows/Highlights directions. Also pins `∂base/∂l <= 1.15` across edges so
        // no future change can reintroduce JBU's steep logistic fold (`∂base/∂l ≈ 2.8–3.7`).
        let (mw, mh) = (48usize, 24usize);
        for scale in [12usize, 18usize] {
            let (sw, sh) = (mw * scale, mh * scale);
            for (width_cells, contrast_ev, phase) in [
                (0.4f32, 3.5f32, 0.0f32),
                (0.8, 3.5, 0.33),
                (1.5, 4.0, 0.67),
                (2.5, 5.0, 0.25),
                (1.2, 2.5, 0.5),
            ] {
                let x0 = (22. + phase) * scale as f32;
                let rw = (width_cells * scale as f32).max(2.);
                let full_lum = |x: usize, _y: usize| -> f32 {
                    if x >= 36 * scale {
                        (-6f32).exp2()
                    } else {
                        let t = ((x as f32 - x0) / rw).clamp(0., 1.);
                        let s = t * t * (3. - 2. * t);
                        (-contrast_ev * s).exp2()
                    }
                };
                let mut map_lum = vec![0f32; mw * mh];
                for my in 0..mh {
                    for mx in 0..mw {
                        let mut sum = 0f32;
                        for dy in 0..scale {
                            for dx in 0..scale {
                                sum += full_lum(mx * scale + dx, my * scale + dy);
                            }
                        }
                        map_lum[my * mw + mx] = sum / (scale * scale) as f32;
                    }
                }
                let base = std::sync::Arc::new(MapBase::new(map_lum, [mw as u32, mh as u32]));
                let y = (mh / 2) * scale;
                // Numerical slope bound `∂base/∂l <= 1.15` across the transition cell.
                let m_probe = LocalToneMap::from_base(
                    &base,
                    [sw as u32, sh as u32],
                    Sliders {
                        highlights: -1.,
                        ..Default::default()
                    },
                    false,
                );
                let eps = 0.02f32;
                for fx_off in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
                    let px = x0 + fx_off * rw;
                    for step in 0..=20 {
                        let l = -contrast_ev * (step as f32 / 20.);
                        let b_hi = m_probe.base(px, y as f32, (l + eps).exp2());
                        let b_lo = m_probe.base(px, y as f32, (l - eps).exp2());
                        let slope = (b_hi - b_lo) / (2. * eps);
                        assert!(
                            slope <= 1.15,
                            "scale={scale} w={width_cells} c={contrast_ev} p={phase}: ∂base/∂l={slope:.3} > 1.15 at px={px:.1} l={l:.2}"
                        );
                    }
                }
                // Upsampled `base` itself must stay strictly monotone non-increasing
                // along every falling bokeh ramp, and Shadows/Highlights outputs must
                // not fold into a solarization band.
                let start = x0.floor() as usize;
                let end = (x0 + rw).ceil() as usize;
                let mut prev_base = m_probe.base(start as f32, y as f32, full_lum(start, y));
                for x in (start + 1)..=end {
                    let cur_base = m_probe.base(x as f32, y as f32, full_lum(x, y));
                    assert!(
                        cur_base <= prev_base + 0.02,
                        "base reversal scale={scale} w={width_cells} c={contrast_ev} p={phase} x={x}: {prev_base:+.4} -> {cur_base:+.4}"
                    );
                    prev_base = cur_base;
                }
                for (label, sliders, tol) in [
                    (
                        "H-100",
                        Sliders {
                            highlights: -1.,
                            ..Default::default()
                        },
                        0.04,
                    ),
                    (
                        "H-50",
                        Sliders {
                            highlights: -0.5,
                            ..Default::default()
                        },
                        0.04,
                    ),
                    (
                        "S+100",
                        Sliders {
                            shadows: 1.,
                            ..Default::default()
                        },
                        0.04,
                    ),
                    (
                        "S-100",
                        Sliders {
                            shadows: -1.,
                            ..Default::default()
                        },
                        0.025,
                    ),
                ] {
                    let m = LocalToneMap::from_base(&base, [sw as u32, sh as u32], sliders, false);
                    let mut prev = {
                        let l0 = full_lum(start, y);
                        (l0 * m.gain(start as f32, y as f32, l0)).log2()
                    };
                    for x in (start + 1)..=end {
                        let lum = full_lum(x, y);
                        let cur = (lum * m.gain(x as f32, y as f32, lum)).log2();
                        assert!(
                            cur <= prev + tol,
                            "{label} scale={scale} w={width_cells} c={contrast_ev} p={phase} x={x}: {prev:+.4} -> {cur:+.4} EV (delta {:+.4})",
                            cur - prev
                        );
                        prev = cur;
                    }
                }
            }
        }
    }

    #[test]
    fn upsampling_sharp_silhouettes_and_thin_features_have_no_halos() {
        // 1) Sharp bright-on-dark silhouette across every sub-cell phase and curved
        //    bird-head geometry at 12x and 18x upsampling: no dark halo down to 1 px.
        let (mw, mh) = (48usize, 48usize);
        for scale in [12usize, 18usize] {
            let (sw, sh) = (mw * scale, mh * scale);
            let bg = (-3.6f32).exp2();
            // Sub-cell shifted vertical bright blocks.
            for shift in [0usize, scale / 4, scale / 2, (3 * scale) / 4, scale - 1] {
                let x0 = 20 * scale + shift;
                let x1 = x0 + 10 * scale;
                let full_lum = |x: usize, y: usize| -> f32 {
                    if x < 6 * scale || x >= 42 * scale || y < 6 * scale || y >= 42 * scale {
                        (-6f32).exp2()
                    } else if (x0..x1).contains(&x) && (14 * scale..34 * scale).contains(&y) {
                        1.0
                    } else {
                        bg
                    }
                };
                let mut map_lum = vec![0f32; mw * mh];
                for my in 0..mh {
                    for mx in 0..mw {
                        let mut sum = 0f32;
                        for dy in 0..scale {
                            for dx in 0..scale {
                                sum += full_lum(mx * scale + dx, my * scale + dy);
                            }
                        }
                        map_lum[my * mw + mx] = sum / (scale * scale) as f32;
                    }
                }
                let m = LocalToneMap::from_luminance(
                    map_lum,
                    [mw as u32, mh as u32],
                    [sw as u32, sh as u32],
                    Sliders {
                        highlights: -1.,
                        ..Default::default()
                    },
                    false,
                );
                let y = 24 * scale;
                let ref_dark = m.gain((x0 - 2 * scale) as f32, y as f32, bg).log2();
                for dx in 1..=(2 * scale) {
                    let drop = m.gain((x0 - dx) as f32, y as f32, bg).log2() - ref_dark;
                    assert!(
                        drop > -0.10,
                        "scale={scale} shift={shift} -{dx}px: dark halo {drop:+.3} EV"
                    );
                }
            }
            // Curved circular silhouette (bird head) checked along 0°, 30°, 45°, 60°, 90°.
            let cx = 24.3 * scale as f32;
            let cy = 24.7 * scale as f32;
            let r = 6.2 * scale as f32;
            let full_circle = |x: usize, y: usize| -> f32 {
                let d = (x as f32 - cx).hypot(y as f32 - cy);
                if d <= r {
                    1.0
                } else if d > 18. * scale as f32 {
                    (-6f32).exp2()
                } else {
                    bg
                }
            };
            let mut map_lum = vec![0f32; mw * mh];
            for my in 0..mh {
                for mx in 0..mw {
                    let mut sum = 0f32;
                    for dy in 0..scale {
                        for dx in 0..scale {
                            sum += full_circle(mx * scale + dx, my * scale + dy);
                        }
                    }
                    map_lum[my * mw + mx] = sum / (scale * scale) as f32;
                }
            }
            let m = LocalToneMap::from_luminance(
                map_lum,
                [mw as u32, mh as u32],
                [sw as u32, sh as u32],
                Sliders {
                    highlights: -1.,
                    ..Default::default()
                },
                false,
            );
            for deg in [0f32, 30., 45., 60., 90.] {
                let rad = deg.to_radians();
                let (ux, uy) = (rad.cos(), rad.sin());
                let ref_r = r + 3. * scale as f32;
                let ref_dark = m.gain(cx + ref_r * ux, cy + ref_r * uy, bg).log2();
                for dr in 1..=(2 * scale) {
                    let rr = r + dr as f32;
                    let drop = m.gain(cx + rr * ux, cy + rr * uy, bg).log2() - ref_dark;
                    assert!(
                        drop > -0.10,
                        "circle scale={scale} deg={deg} +{dr}px: dark halo {drop:+.3} EV"
                    );
                }
            }
        }
        // 2) Thin dark twig (3 px wide) on bright sky & thin bright specular (3 px wide)
        //    on dark background at 16x upsampling: no ringing halo or dark moat.
        let scale = 16usize;
        let (sw, sh) = (mw * scale, mh * scale);
        let sky = 1.0f32;
        let twig = (-3.8f32).exp2();
        let dark_scene = |x: usize, _y: usize| -> f32 {
            if x >= 36 * scale {
                (-6f32).exp2()
            } else if (20 * scale + 5..20 * scale + 8).contains(&x) {
                twig
            } else {
                sky
            }
        };
        let mut map_lum = vec![0f32; mw * mh];
        for my in 0..mh {
            for mx in 0..mw {
                let mut sum = 0f32;
                for dy in 0..scale {
                    for dx in 0..scale {
                        sum += dark_scene(mx * scale + dx, my * scale + dy);
                    }
                }
                map_lum[my * mw + mx] = sum / (scale * scale) as f32;
            }
        }
        let m = LocalToneMap::from_luminance(
            map_lum,
            [mw as u32, mh as u32],
            [sw as u32, sh as u32],
            Sliders {
                highlights: -1.,
                ..Default::default()
            },
            false,
        );
        let y = 24 * scale;
        let sky_far = (sky * m.gain((16 * scale) as f32, y as f32, sky)).log2();
        let twig_out = (twig * m.gain((20 * scale + 6) as f32, y as f32, twig)).log2();
        assert!(
            twig_out < sky_far - 1.0,
            "thin dark twig should stay clearly darker than sky: twig={twig_out:+.2}, sky={sky_far:+.2}"
        );
        for x in [
            20 * scale + 3,
            20 * scale + 4,
            20 * scale + 8,
            20 * scale + 9,
        ] {
            let sky_near = (sky * m.gain(x as f32, y as f32, sky)).log2();
            assert!(
                (sky_near - sky_far).abs() < 0.12,
                "sky ringing beside thin dark twig at x={x}: {sky_near:+.3} vs {sky_far:+.3}"
            );
        }
        // 3) Small bright lamp (2x2 map cells at 0 EV) in a dark night scene (-8 EV):
        //    `laplacian` attenuates the lamp well below 0 EV, so `a_lap < a_g`. Self-guided
        //    `g_hat` (`a_g = var / (var + ε)`) must recognize the lamp as on-grid rather than
        //    a sub-cell outlier, keeping `base` close to `laplacian` instead of pulling it
        //    up toward 0 EV.
        let mut night = vec![(-8f32).exp2(); mw * mh];
        for dy in 0..2 {
            for dx in 0..2 {
                night[(24 + dy) * mw + (24 + dx)] = 1.0;
            }
        }
        let m_night = LocalToneMap::from_luminance(
            night,
            [mw as u32, mh as u32],
            [mw as u32, mh as u32],
            Sliders {
                highlights: -1.,
                ..Default::default()
            },
            false,
        );
        let lamp_idx = 24 * mw + 24;
        let lamp_lap = m_night.base.laplacian[lamp_idx];
        let lamp_base = m_night.base(24., 24., 1.0);
        assert!(
            (lamp_base - lamp_lap).abs() < 0.25,
            "small bright lamp in dark scene pulled away from laplacian: base={lamp_base:+.3} vs lap={lamp_lap:+.3}"
        );
    }

    #[test]
    fn guided_upsampling_preserves_flat_centers_and_stays_continuous() {
        let (w, h) = (32usize, 32usize);
        let lum: Vec<f32> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if (10..22).contains(&x) && (10..22).contains(&y) {
                    1.
                } else {
                    (-4. - 0.05 * x as f32).exp2()
                }
            })
            .collect();
        let m = LocalToneMap::from_luminance(
            lum.clone(),
            [w as u32, h as u32],
            [w as u32, h as u32],
            Sliders {
                highlights: -1.,
                ..Default::default()
            },
            false,
        );
        // Uniform maps match `laplacian` exactly (`a = 0`, `mean(lap) == lap`).
        let flat = LocalToneMap::from_luminance(
            vec![0.5; 64],
            [8, 8],
            [8, 8],
            Sliders {
                highlights: -1.,
                ..Default::default()
            },
            false,
        );
        for y in 0..8 {
            for x in 0..8 {
                let got = flat.base(x as f32, y as f32, 0.5);
                let want = flat.base.laplacian[y * 8 + x];
                assert!((got - want).abs() < 1e-6, "flat ({x},{y}): {got} vs {want}");
            }
        }
        // At 1:1 grid centers with matching luminance, the 3×3 guided fit stays close to
        // `laplacian` across both the bright square interior (where `laplacian` still has
        // gentle pyramid curvature) and the 4-stop sharp edge.
        for y in 0..h {
            for x in 0..w {
                let idx = y * w + x;
                let got = m.base(x as f32, y as f32, lum[idx]);
                let want = m.base.laplacian[idx];
                let tol = if (12..20).contains(&x) && (12..20).contains(&y) {
                    0.05
                } else {
                    0.15
                };
                assert!(
                    (got - want).abs() < tol,
                    "({x},{y}): got {got} against {want} (tol {tol})"
                );
            }
        }
        // Varying `l` in 0.001-stop steps across the edge must stay continuous with no
        // jump anywhere in the dynamic range.
        let mut prev = m.base(9.5, 16., (-6f32).exp2());
        for step in 1..=6000 {
            let l = -6. + step as f32 * 0.001;
            let cur = m.base(9.5, 16., l.exp2());
            assert!(
                (cur - prev).abs() < 0.02,
                "discontinuity at l={l:.3}: {prev} -> {cur}"
            );
            prev = cur;
        }
    }

    #[test]
    fn guided_upsampling_is_spatially_smooth_across_full_cells_and_edges() {
        // Dense 1/12-cell sweep (~1 full-res pixel at 24 MP) across every high-contrast
        // edge configuration (including the left border and isolated dark/bright stripes)
        // on the real local Laplacian map. Per-corner guided upsampling must never
        // exhibit a narrow window-shift step or mid-cell Jensen bump across a map cell.
        let (w, h) = (12usize, 5usize);
        let cases: &[(&str, [f32; 12], f32)] = &[
            (
                "straddling-stripe",
                [0., 0., 0., 0., -3.6, -0.8, -0.8, 0., 0., 0., 0., 0.],
                -3.6,
            ),
            (
                "border-stripe",
                [-3.6, -0.8, -0.8, 0., 0., 0., 0., 0., 0., 0., 0., 0.],
                -3.6,
            ),
            (
                "two-stop-step",
                [0., 0., 0., -2., -2., 0., 0., 0., 0., 0., 0., 0.],
                -2.0,
            ),
            (
                "six-stop-step",
                [0., 0., 0., -6., -6., 0., 0., 0., 0., 0., 0., 0.],
                -6.0,
            ),
        ];
        for &(name, row, l_ev) in cases {
            let lum: Vec<f32> = (0..h)
                .flat_map(|_| row.iter().map(|&ev| ev.exp2()))
                .collect();
            let m = LocalToneMap::from_luminance(
                lum,
                [w as u32, h as u32],
                [w as u32, h as u32],
                Sliders {
                    highlights: -1.,
                    ..Default::default()
                },
                false,
            );
            let lum_px = l_ev.exp2();
            let mut prev = m.base(0.0, 2.0, lum_px);
            for step in 1..=(w - 1) * 12 {
                let fx = step as f32 / 12.0;
                let cur = m.base(fx, 2.0, lum_px);
                assert!(
                    (cur - prev).abs() < 0.15,
                    "{name}: sharp per-pixel step at fx={fx:.3} (l={l_ev}): {prev:.4} -> {cur:.4}"
                );
                prev = cur;
            }
        }
    }

    #[test]
    fn guided_upsampling_stays_continuous_through_range_underflow() {
        // On a uniform 0 EV map (`a = 0`, `g_hat = lap_hat = 0`), sweeping `l` from 0
        // down to -14 crosses the `LAPLACIAN_SIGMA` Gaussian tail into underflow.
        // `base(l)` must stay strictly monotone, finite, and free of any jump.
        let (w, h) = (8usize, 8usize);
        let m = LocalToneMap::from_luminance(
            vec![1.0f32; w * h],
            [w as u32, h as u32],
            [w as u32, h as u32],
            Sliders {
                highlights: -1.,
                ..Default::default()
            },
            false,
        );
        let mut prev = m.base(3.3, 3.4, 1.0);
        assert!(prev.abs() < 1e-5, "at l=0: got {prev}");
        for step in 1..=14000 {
            let l = -(step as f32) * 0.001;
            let cur = m.base(3.3, 3.4, l.exp2());
            assert!(cur.is_finite(), "non-finite base at l={l:.3}");
            assert!(
                cur <= prev + 1e-6 && cur >= l - 1e-5 && cur <= 1e-5,
                "out of monotone bounds at l={l:.3}: {prev} -> {cur}"
            );
            assert!(
                (cur - prev).abs() < 0.005,
                "discontinuity at l={l:.3}: {prev} -> {cur}"
            );
            prev = cur;
        }
        assert!(
            (prev - (-14.0)).abs() < 1e-4,
            "at l=-14: expected -14, got {prev}"
        );
    }

    #[test]
    fn rendered_negative_clarity_tapers_in_deep_shadows_only() {
        let (w, h) = (128usize, 64usize);
        // Dark textured left half (-9 EV), midtone textured right half (-3 EV).
        let lum: Vec<f32> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let tex = if (x / 2 + y / 2) % 2 == 0 { 1.25 } else { 0.8 };
                let base = if x < w / 2 {
                    (-9f32).exp2()
                } else {
                    (-3f32).exp2()
                };
                base * tex
            })
            .collect();
        let sliders = Sliders {
            clarity: -1.,
            mask_clarity: true,
            ..Default::default()
        };
        let raw = LocalToneMap::from_base(
            &std::sync::Arc::new(MapBase::new(lum.clone(), [w as u32, h as u32])),
            [w as u32, h as u32],
            sliders,
            false,
        );
        let ren = LocalToneMap::from_base(
            &std::sync::Arc::new(
                MapBase::new(lum.clone(), [w as u32, h as u32]).with_rendered(true),
            ),
            [w as u32, h as u32],
            sliders,
            false,
        );
        let dark_idx = 32 * w + 16;
        let mid_idx = 32 * w + 96;
        let dark_raw = raw.gain(16., 32., lum[dark_idx]).log2();
        let dark_ren = ren.gain(16., 32., lum[dark_idx]).log2();
        assert!(
            dark_ren.abs() < 1e-4,
            "expected deep shadow taper to zero on rendered: raw={dark_raw}, ren={dark_ren}"
        );
        let dark_mask = ren.gain_with(16., 32., lum[dark_idx], [0., 0., -1.]).log2();
        assert!(
            dark_mask.abs() < 1e-4,
            "expected masked deep shadow taper on rendered: {dark_mask}"
        );
        // Midtones (-3 EV, well above -5 EV) stay untouched.
        let mid_raw = raw.gain(96., 32., lum[mid_idx]).log2();
        let mid_ren = ren.gain(96., 32., lum[mid_idx]).log2();
        assert!(
            (mid_ren - mid_raw).abs() < 1e-4,
            "midtone changed: raw={mid_raw}, ren={mid_ren}"
        );
    }

    #[test]
    fn map_base_lazy_inits_do_not_deadlock_on_rayon_reentry() {
        // On a 1-thread FIFO (`breadth_first`) Rayon pool, the first nested Rayon split
        // inside an initializer deterministically dequeues the sibling `join` branch onto
        // the exact same thread. Computing outside `OnceLock` must not deadlock on
        // re-entry, and `a_done` asserts that re-entry actually occurred for each field.
        use std::sync::atomic::{AtomicBool, Ordering};
        let (w, h) = (48usize, 32usize);
        let lum: Vec<f32> = (0..w * h)
            .map(|i| 0.02 + 0.8 * (i as f32 / (w * h) as f32))
            .collect();
        let make_base = || std::sync::Arc::new(MapBase::new(lum.clone(), [w as u32, h as u32]));
        #[allow(deprecated)]
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .breadth_first()
            .build()
            .unwrap();
        let assert_reentered = |name: &str, f: &(dyn Fn() + Sync)| {
            let a_done = AtomicBool::new(false);
            let b_reentered = AtomicBool::new(false);
            pool.install(|| {
                rayon::join(
                    || {
                        f();
                        a_done.store(true, Ordering::SeqCst);
                    },
                    || {
                        if !a_done.load(Ordering::SeqCst) {
                            b_reentered.store(true, Ordering::SeqCst);
                        }
                        f();
                    },
                );
            });
            assert!(
                b_reentered.load(Ordering::SeqCst),
                "{name} did not actually trigger same-thread Rayon re-entry"
            );
        };

        let base = make_base();
        assert_reentered("guided", &|| {
            assert_eq!(base.guided().a.len(), w * h);
        });

        let base = make_base();
        let _ = base.guided();
        assert_reentered("cell_base", &|| {
            assert_eq!(base.cell_base().len(), w * h);
        });

        let base = make_base();
        assert_reentered("rule_curves", &|| {
            let _ = base.rule_curves();
        });

        let base = make_base();
        assert_reentered("clarity_laplacian", &|| {
            assert_eq!(base.clarity_laplacian().len(), w * h);
        });

        let base = make_base();
        let _ = base.clarity_laplacian();
        assert_reentered("clarity_rule", &|| {
            let _ = base.clarity_rule();
        });

        let base = make_base();
        assert_reentered("detail", &|| {
            let _ = base.detail();
        });

        let base = make_base();
        assert_reentered("q_pre", &|| {
            let q = base.q_pre(|| {
                base.logs()
                    .par_iter()
                    .copied()
                    .reduce(|| f32::INFINITY, f32::min)
            });
            assert!(q.is_finite());
        });
    }
}
