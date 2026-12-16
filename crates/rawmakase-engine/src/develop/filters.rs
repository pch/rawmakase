//! Engine-owned extension filter types and CPU stage execution.
//!
//! `rawmakase-engine` owns these concrete types independently of
//! `rawmakase-extension-protocol`, `rawmakase-filter-kernel`, and
//! `rawmakase-filter-runtime` so `rawmakase-core`, `rawmakase-cli`, and
//! `rawmakase-wasm` never pull in extension crates, `wasmtime`, or `naga`.
use crate::color::OutputSpace;
use crate::color::rec2020::{output_space_to_rec2020, rec2020_to_output_space};
use crate::develop::masks::MaskWeights;
use crate::model::filters::FilterStage;
use bytemuck::{Pod, Zeroable};
use rawmakase_cancel::Cancel;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Original full-resolution photo dimensions in the orientation of `im`'s pixels,
/// mirroring [`crate::camera_data::CameraImage::photo_scale`] so reduced (`fast`)
/// decodes (Library thumbnails, editable previews) report exact full-photo metadata
/// dimensions without rounding drift on odd sizes (e.g., `1003x668` decoded at `502x334`).
pub(crate) fn photo_dimensions(im: &crate::camera_data::CameraImage) -> [u32; 2] {
    let mw = im.metadata.width;
    let mh = im.metadata.height;
    let photo = mw.max(mh);
    let own = im.width.max(im.height);
    if im.fast && photo > own && own > 0 && mw > 0 && mh > 0 {
        if (im.width >= im.height) == (mw >= mh) {
            [mw, mh]
        } else {
            [mh, mw]
        }
    } else {
        [im.width, im.height]
    }
}

/// How a masked filter blends its output with `"src"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MaskBlend {
    /// Host composites `mix(src, dst, clamp(mask * min(mask_amount, 1.0), 0.0, 1.0))`.
    Auto,
    /// Kernel reads `sample_mask(dx, dy)` and `ctx.mask_amount` directly.
    Kernel,
}

/// Spatial access pattern of a filter pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FilterPassKind {
    Point,
    Horizontal,
    Vertical,
    Neighbourhood,
}

impl FilterPassKind {
    /// Per-invocation GPU loop iteration cap verified in Phase 0.
    pub const fn max_gpu_iters(self) -> u32 {
        match self {
            Self::Point => 256,
            Self::Horizontal | Self::Vertical => 512,
            // Worst-case Fit-scale `rel_scale < 2.0` on a `scale-div >= 2, reach = 16`
            // 2D neighbourhood pass produces `active_reach <= 32`, i.e. up to
            // `(2 * 32 + 2)^2 = 4356` loop header checks per invocation.
            Self::Neighbourhood => 5120,
        }
    }
}

/// Immutable pass context matching the WASM `#[repr(C)]` and WGSL `var<uniform>` layouts.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct FilterCtx {
    pub origin: [u32; 2],
    pub buf_size: [u32; 2],
    pub full_size: [u32; 2],
    pub photo_size: [u32; 2],
    pub scale: f32,
    pub render_scale: f32,
    pub nominal_scale: f32,
    pub reach_x: u32,
    pub reach_y: u32,
    pub seed: u32,
    pub is_hdr: u32,
    pub is_masked: u32,
    pub mask_amount: f32,
    pub pass_index: u32,
    pub filter_index: u32,
    pub _pad: u32,
}

/// One pass of a resolved filter's execution DAG.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPass {
    pub kind: FilterPassKind,
    pub reach: u32,
    pub scale_div: u32,
    /// Input buffer indices: `0` = `"src"`, `1..=4` = named intermediate buffers.
    pub inputs: Vec<usize>,
    /// Output buffer index: `1..=4` = named intermediate, `usize::MAX` = `"dst"`.
    pub output: usize,
}

/// Hardened, validated WGSL source for one filter pass (produced by `rawmakase-filter-runtime`).
#[derive(Clone, Debug)]
pub struct GpuPassProgram {
    /// Complete validated WGSL compute shader with `@compute @workgroup_size(16, 16) fn _rm_main`.
    pub wgsl: Arc<str>,
    pub kind: FilterPassKind,
    pub max_iters: u32,
}

/// Compiled GPU WGSL programs for all passes of one filter.
#[derive(Clone, Debug)]
pub struct GpuFilterProgram {
    /// Passes compiled for `mask_buf` holding `f32` weights (used for global filters
    /// and downsampled masked passes where `eff_div > 1`).
    pub passes_f32_mask: Vec<GpuPassProgram>,
    /// Passes compiled for `mask_buf` holding packed `u8` weights (used for masked
    /// passes at `eff_div == 1` reading `MaskWeights` directly).
    pub passes_u8_mask: Vec<GpuPassProgram>,
}

/// Runtime fault produced when executing a filter kernel on CPU or GPU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilterFault {
    Cancelled,
    TrapOrFuel(String),
    NonFinite,
    GpuError(String),
}

/// Arguments for [`CpuFilterKernel::apply_tiled`].
pub struct CpuApplyArgs<'a> {
    pub passes: &'a [ResolvedPass],
    pub num_buffers: usize,
    pub params_bytes: &'a [u8],
    /// Input RGBA `f32` buffer (`width * height * 4`, linear Rec. 2020 D65).
    pub src: &'a [f32],
    /// Optional single-channel `f32` mask buffer (`width * height`, `0..=1`).
    pub mask: Option<&'a [f32]>,
    pub width: usize,
    pub height: usize,
    pub origin: [u32; 2],
    pub full_size: [u32; 2],
    pub photo_size: [u32; 2],
    pub render_scale: f32,
    pub seed: u32,
    pub is_hdr: bool,
    pub mask_amount: f32,
    pub mask_blend: MaskBlend,
    pub filter_index: u32,
}

/// Engine trait implemented by `rawmakase-filter-runtime` to run CPU WASM kernels.
pub trait CpuFilterKernel: Send + Sync {
    fn apply_tiled(
        &self,
        args: CpuApplyArgs<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Vec<f32>, FilterFault>;
}

/// Category of a user-visible filter status or runtime warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FilterNoticeKind {
    /// Extension is installed but disabled; filter still renders from pure data.
    DisabledExtension,
    /// Extension is not installed; filter skipped non-destructively.
    MissingExtension,
    /// Extension version range or kernel invalid; filter skipped non-destructively.
    IncompatibleExtension,
    /// Source edit has HDR active and filter declares `hdr = false`; skipped in both HDR & SDR.
    HdrUnsupported,
    /// `migrate_params` trapped, timed out, or returned invalid values; saved params untouched.
    MigrationFailed,
    /// Kernel trapped, hit fuel/loop budget, or produced non-finite output at render time.
    RuntimeFault,
}

/// User-visible notice/warning attached to a specific filter instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterNotice {
    pub instance_id: String,
    pub extension_id: String,
    pub filter_id: String,
    pub filter_name: String,
    pub mask_group: Option<usize>,
    pub kind: FilterNoticeKind,
    pub message: String,
}

/// One resolved, runnable extension filter instance captured for a render.
#[derive(Clone)]
pub struct ResolvedFilter {
    pub instance_id: String,
    pub extension_id: String,
    pub filter_id: String,
    pub filter_name: String,
    pub stage: FilterStage,
    /// Owning `MaskGroup` index in `Recipe::masks`, or `None` for global filters.
    pub mask_group: Option<usize>,
    /// Owning mask's Amount (`0..=2`, `1.0` for global).
    pub mask_amount: f32,
    pub mask_blend: MaskBlend,
    pub seed: u32,
    pub hdr: bool,
    pub content_digest: [u8; 32],
    pub num_buffers: usize,
    pub passes: Vec<ResolvedPass>,
    pub params_bytes: Arc<[u8]>,
    pub cpu: Arc<dyn CpuFilterKernel>,
    pub gpu: Arc<GpuFilterProgram>,
    /// True if this filter's `content_digest` was disabled on GPU earlier in this session.
    pub gpu_disabled: bool,
}

impl std::fmt::Debug for ResolvedFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedFilter")
            .field("instance_id", &self.instance_id)
            .field("extension_id", &self.extension_id)
            .field("filter_id", &self.filter_id)
            .field("stage", &self.stage)
            .field("mask_group", &self.mask_group)
            .field("gpu_disabled", &self.gpu_disabled)
            .finish()
    }
}

/// Callback used by the GPU backend to record a session-wide GPU disable for a
/// faulting filter digest without depending on `rawmakase-filter-runtime`.
pub type GpuDisabler = Arc<dyn Fn([u8; 32], String) + Send + Sync>;

/// Immutable captured filter execution plan for one render or export job.
#[derive(Clone, Default)]
pub struct ResolvedFilters {
    /// Whether the source edit has HDR active (`recipe.hdr.is_active()`).
    pub is_hdr_edit: bool,
    /// Runnable `display`-stage filters (masked in `MaskGroup` order, then global).
    pub display: Vec<ResolvedFilter>,
    /// Runnable `finish`-stage filters (masked in `MaskGroup` order, then global).
    pub finish: Vec<ResolvedFilter>,
    /// Resolution-time notices (missing, disabled, incompatible, HDR-skipped, migration failed).
    pub notices: Vec<FilterNotice>,
    /// Content/state/param/GPU-disable digest for cache keying (`Shown::cached_hit`, histograms).
    pub cache_key: [u8; 32],
    /// Optional callback to record a GPU-faulting digest as disabled for this session.
    pub gpu_disabler: Option<GpuDisabler>,
}

impl std::fmt::Debug for ResolvedFilters {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedFilters")
            .field("is_hdr_edit", &self.is_hdr_edit)
            .field("display", &self.display.len())
            .field("finish", &self.finish.len())
            .field("notices", &self.notices.len())
            .finish()
    }
}

impl ResolvedFilters {
    /// Empty filter plan (zero-overhead fast path for filterless photos and pre-filter stages).
    pub fn none() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.display.is_empty() && self.finish.is_empty()
    }

    pub fn has_any(&self) -> bool {
        !self.is_empty()
    }

    pub fn has_display(&self) -> bool {
        !self.display.is_empty()
    }

    pub fn has_finish(&self) -> bool {
        !self.finish.is_empty()
    }

    pub fn cache_key(&self) -> [u8; 32] {
        self.cache_key
    }

    /// Whether `mask_group` has at least one runnable filter in either stage.
    pub fn has_runnable_for_mask(&self, group_idx: usize) -> bool {
        self.display
            .iter()
            .chain(self.finish.iter())
            .any(|f| f.mask_group == Some(group_idx))
    }

    /// Whether any runnable filter in this plan has been disabled on GPU for this session.
    pub fn any_gpu_disabled(&self) -> bool {
        self.display
            .iter()
            .chain(self.finish.iter())
            .any(|f| f.gpu_disabled)
    }

    /// Maximum number of named intermediate buffers used by any single filter in this plan.
    pub fn max_active_buffers(&self) -> usize {
        self.display
            .iter()
            .chain(self.finish.iter())
            .map(|f| f.num_buffers)
            .max()
            .unwrap_or(0)
    }

    /// Records a GPU fault for `digest` via the runtime callback (if attached).
    pub fn disable_gpu_digest(&self, digest: [u8; 32], reason: String) {
        if let Some(cb) = &self.gpu_disabler {
            cb(digest, reason);
        }
    }

    /// Returns the slice of runnable filters for `stage`.
    pub fn for_stage(&self, stage: FilterStage) -> &[ResolvedFilter] {
        match stage {
            FilterStage::Display => &self.display,
            FilterStage::Finish => &self.finish,
        }
    }

    /// Computes total `(halo_x, halo_y, align)` for all runnable filters in `stage`
    /// at `render_scale`.
    pub fn stage_halo(&self, stage: FilterStage, render_scale: f32) -> (u32, u32, u32) {
        let mut hx = 0u32;
        let mut hy = 0u32;
        let mut align = 1u32;
        for f in self.for_stage(stage) {
            let (fx, fy, fa) = filter_halo_at(&f.passes, render_scale);
            hx = hx.saturating_add(fx);
            hy = hy.saturating_add(fy);
            align = align.max(fa);
        }
        (hx, hy, align)
    }

    /// Computes total `(halo_x, halo_y, align)` across both `Display` and `Finish` stages.
    pub fn total_halo(&self, render_scale: f32) -> (u32, u32, u32) {
        let (dx, dy, da) = self.stage_halo(FilterStage::Display, render_scale);
        let (fx, fy, fa) = self.stage_halo(FilterStage::Finish, render_scale);
        (dx.saturating_add(fx), dy.saturating_add(fy), da.max(fa))
    }

    /// Runs all CPU filters for `stage` in place over an RGBA `f32` linear Rec. 2020 buffer.
    ///
    /// If an individual filter traps, exceeds fuel, or outputs non-finite pixels, that
    /// filter is skipped cleanly (leaving the buffer at its pre-filter pixels) and a
    /// [`FilterNotice`] is appended to `runtime_notices`. Cancellation propagates immediately.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_cpu_rgba_rec2020(
        &self,
        stage: FilterStage,
        buf: &mut Vec<f32>,
        width: usize,
        height: usize,
        origin: [u32; 2],
        full_size: [u32; 2],
        photo_size: [u32; 2],
        render_scale: f32,
        is_hdr: bool,
        weights: Option<&MaskWeights>,
        cancel: Cancel<'_>,
        runtime_notices: &mut Vec<FilterNotice>,
    ) -> anyhow::Result<()> {
        let list = self.for_stage(stage);
        if list.is_empty() || width == 0 || height == 0 {
            return Ok(());
        }
        for (idx, filter) in list.iter().enumerate() {
            if cancel.is_cancelled() {
                cancel.check("Render cancelled")?;
            }
            let mask_vec = filter
                .mask_group
                .and_then(|g| weights.and_then(|w| w.extract_mask_f32(g, width * height)));
            if filter.mask_group.is_some() && mask_vec.is_none() {
                // No weights available for this mask group: skip safely.
                continue;
            }
            match filter.cpu.apply_tiled(
                CpuApplyArgs {
                    passes: &filter.passes,
                    num_buffers: filter.num_buffers,
                    params_bytes: &filter.params_bytes,
                    src: buf,
                    mask: mask_vec.as_deref(),
                    width,
                    height,
                    origin,
                    full_size,
                    photo_size,
                    render_scale,
                    seed: filter.seed,
                    is_hdr,
                    mask_amount: filter.mask_amount,
                    mask_blend: filter.mask_blend,
                    filter_index: idx as u32,
                },
                cancel,
            ) {
                Ok(out) => *buf = out,
                Err(FilterFault::Cancelled) => {
                    return Err(rawmakase_cancel::Cancelled::new("Render cancelled").into());
                }
                Err(fault) => {
                    let reason = match fault {
                        FilterFault::TrapOrFuel(msg) => msg,
                        FilterFault::NonFinite => "produced non-finite pixels".into(),
                        FilterFault::GpuError(msg) => msg,
                        FilterFault::Cancelled => unreachable!(),
                    };
                    runtime_notices.push(FilterNotice {
                        instance_id: filter.instance_id.clone(),
                        extension_id: filter.extension_id.clone(),
                        filter_id: filter.filter_id.clone(),
                        filter_name: filter.filter_name.clone(),
                        mask_group: filter.mask_group,
                        kind: FilterNoticeKind::RuntimeFault,
                        message: format!("{} failed: {reason}", filter.filter_name),
                    });
                }
            }
        }
        Ok(())
    }

    /// Runs `Display`-stage CPU filters over an unclipped linear Rec. 2020 D65
    /// `Rendered` pixel slice (`[f32; 3]`), then encodes into `space`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_cpu_display_sdr(
        &self,
        pixels: &mut [[f32; 3]],
        width: usize,
        height: usize,
        origin: [u32; 2],
        full_size: [u32; 2],
        photo_size: [u32; 2],
        render_scale: f32,
        space: OutputSpace,
        weights: Option<&MaskWeights>,
        cancel: Cancel<'_>,
        runtime_notices: &mut Vec<FilterNotice>,
    ) -> anyhow::Result<()> {
        let n = width * height;
        let mut rgba = vec![0.0f32; n * 4];
        rgba.par_chunks_exact_mut(4)
            .zip(pixels.par_iter())
            .for_each(|(dst, src)| {
                dst[0] = src[0];
                dst[1] = src[1];
                dst[2] = src[2];
                dst[3] = 1.0;
            });
        self.apply_cpu_rgba_rec2020(
            FilterStage::Display,
            &mut rgba,
            width,
            height,
            origin,
            full_size,
            photo_size,
            render_scale,
            false,
            weights,
            cancel,
            runtime_notices,
        )?;
        pixels
            .par_iter_mut()
            .zip(rgba.par_chunks_exact(4))
            .for_each(|(dst, src)| {
                let rec = [src[0], src[1], src[2]];
                let out_lin = rec2020_to_output_space(space, rec);
                *dst = [
                    space.encode(out_lin[0].clamp(0.0, 1.0)).clamp(0.0, 1.0),
                    space.encode(out_lin[1].clamp(0.0, 1.0)).clamp(0.0, 1.0),
                    space.encode(out_lin[2].clamp(0.0, 1.0)).clamp(0.0, 1.0),
                ];
            });
        Ok(())
    }

    /// Runs `Finish`-stage CPU filters over an encoded SDR `Rendered` buffer (`space`),
    /// decoding to linear Rec. 2020 D65, executing the filters, and re-encoding back to `space`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_cpu_finish_sdr(
        &self,
        pixels: &mut [[f32; 3]],
        width: usize,
        height: usize,
        origin: [u32; 2],
        full_size: [u32; 2],
        photo_size: [u32; 2],
        render_scale: f32,
        space: OutputSpace,
        weights: Option<&MaskWeights>,
        cancel: Cancel<'_>,
        runtime_notices: &mut Vec<FilterNotice>,
    ) -> anyhow::Result<()> {
        if !self.has_finish() || width == 0 || height == 0 {
            return Ok(());
        }
        let n = width * height;
        let mut rgba = vec![0.0f32; n * 4];
        rgba.par_chunks_exact_mut(4)
            .zip(pixels.par_iter())
            .for_each(|(dst, src)| {
                let lin = [
                    space.decode(src[0].clamp(0.0, 1.0)),
                    space.decode(src[1].clamp(0.0, 1.0)),
                    space.decode(src[2].clamp(0.0, 1.0)),
                ];
                let rec = output_space_to_rec2020(space, lin);
                dst[0] = rec[0];
                dst[1] = rec[1];
                dst[2] = rec[2];
                dst[3] = 1.0;
            });
        self.apply_cpu_rgba_rec2020(
            FilterStage::Finish,
            &mut rgba,
            width,
            height,
            origin,
            full_size,
            photo_size,
            render_scale,
            false,
            weights,
            cancel,
            runtime_notices,
        )?;
        pixels
            .par_iter_mut()
            .zip(rgba.par_chunks_exact(4))
            .for_each(|(dst, src)| {
                let lin = rec2020_to_output_space(space, [src[0], src[1], src[2]]);
                *dst = [
                    space.encode(lin[0].clamp(0.0, 1.0)).clamp(0.0, 1.0),
                    space.encode(lin[1].clamp(0.0, 1.0)).clamp(0.0, 1.0),
                    space.encode(lin[2].clamp(0.0, 1.0)).clamp(0.0, 1.0),
                ];
            });
        Ok(())
    }

    /// Runs `stage` CPU filters over an unclipped linear ProPhoto RGB buffer (HDR master),
    /// converting linear ProPhoto ↔ linear Rec. 2020 D65 without clipping highlights `> 1.0`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_cpu_hdr_prophoto(
        &self,
        stage: FilterStage,
        pixels: &mut [[f32; 3]],
        width: usize,
        height: usize,
        origin: [u32; 2],
        full_size: [u32; 2],
        photo_size: [u32; 2],
        render_scale: f32,
        weights: Option<&MaskWeights>,
        cancel: Cancel<'_>,
        runtime_notices: &mut Vec<FilterNotice>,
    ) -> anyhow::Result<()> {
        if self.for_stage(stage).is_empty() || width == 0 || height == 0 {
            return Ok(());
        }
        let n = width * height;
        let mut rgba = vec![0.0f32; n * 4];
        rgba.par_chunks_exact_mut(4)
            .zip(pixels.par_iter())
            .for_each(|(dst, src)| {
                let rec = crate::color::rec2020::prophoto_to_rec2020(*src);
                dst[0] = rec[0];
                dst[1] = rec[1];
                dst[2] = rec[2];
                dst[3] = 1.0;
            });
        self.apply_cpu_rgba_rec2020(
            stage,
            &mut rgba,
            width,
            height,
            origin,
            full_size,
            photo_size,
            render_scale,
            true,
            weights,
            cancel,
            runtime_notices,
        )?;
        pixels
            .par_iter_mut()
            .zip(rgba.par_chunks_exact(4))
            .for_each(|(dst, src)| {
                *dst = crate::color::rec2020::rec2020_to_prophoto([src[0], src[1], src[2]]);
            });
        Ok(())
    }
}

/// Computes the effective divisor `eff_div` and clamped active reach at `render_scale`.
pub fn eff_div_and_reach(scale_div: u32, reach: u32, render_scale: f32) -> (u32, u32) {
    let eff_div = if scale_div <= 1 {
        1
    } else {
        let raw = (scale_div as f32 * render_scale).floor().max(1.0);
        let shift = raw.log2().floor() as u32;
        (1u32 << shift).clamp(1, scale_div)
    };
    let active_reach = if reach == 0 {
        0
    } else {
        let rel_scale = (scale_div as f32 * render_scale) / (eff_div as f32);
        (reach as f32 * rel_scale).ceil().max(1.0) as u32
    };
    (eff_div, active_reach)
}

/// Computes `(halo_x, halo_y, align)` for a filter's pass DAG at `render_scale`.
pub fn filter_halo_at(passes: &[ResolvedPass], render_scale: f32) -> (u32, u32, u32) {
    let mut dep_rx: BTreeMap<usize, u32> = BTreeMap::from([(0, 0)]);
    let mut dep_ry: BTreeMap<usize, u32> = BTreeMap::from([(0, 0)]);
    let mut div_map: BTreeMap<usize, u32> = BTreeMap::from([(0, 1)]);
    let mut align = 1u32;

    for pass in passes {
        let (eff_div, active_reach) = eff_div_and_reach(pass.scale_div, pass.reach, render_scale);
        align = align.max(eff_div);
        let mut in_rx = 0u32;
        let mut in_ry = 0u32;
        for &inp in &pass.inputs {
            let rx = dep_rx.get(&inp).copied().unwrap_or(0);
            let ry = dep_ry.get(&inp).copied().unwrap_or(0);
            let src_div = div_map.get(&inp).copied().unwrap_or(1);
            let up_margin = if eff_div < src_div {
                src_div + (src_div / 2) - eff_div
            } else {
                0
            };
            in_rx = in_rx.max(rx.saturating_add(up_margin));
            in_ry = in_ry.max(ry.saturating_add(up_margin));
        }
        let full_r = active_reach.saturating_mul(eff_div);
        let (add_x, add_y) = match pass.kind {
            FilterPassKind::Point => (0, 0),
            FilterPassKind::Horizontal => (full_r, 0),
            FilterPassKind::Vertical => (0, full_r),
            FilterPassKind::Neighbourhood => (full_r, full_r),
        };
        dep_rx.insert(pass.output, in_rx.saturating_add(add_x));
        dep_ry.insert(pass.output, in_ry.saturating_add(add_y));
        div_map.insert(pass.output, eff_div);
    }

    let mut fx = dep_rx.get(&usize::MAX).copied().unwrap_or(0);
    let mut fy = dep_ry.get(&usize::MAX).copied().unwrap_or(0);
    if let Some(&dst_div) = div_map.get(&usize::MAX)
        && dst_div > 1
    {
        let final_up = dst_div + (dst_div / 2) - 1;
        fx = fx.saturating_add(final_up);
        fy = fy.saturating_add(final_up);
    }
    (fx, fy, align)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct AlwaysCancelKernel;
    impl CpuFilterKernel for AlwaysCancelKernel {
        fn apply_tiled(
            &self,
            _args: CpuApplyArgs<'_>,
            _cancel: Cancel<'_>,
        ) -> Result<Vec<f32>, FilterFault> {
            Err(FilterFault::Cancelled)
        }
    }

    #[test]
    fn kernel_cancelled_fault_propagates_even_when_cancel_token_is_clear() {
        let mut buf = vec![0.5f32; 4];
        let filter = ResolvedFilter {
            instance_id: "f-1".into(),
            extension_id: "dev.test.ext".into(),
            filter_id: "cancel".into(),
            filter_name: "Cancel".into(),
            stage: FilterStage::Display,
            mask_group: None,
            mask_amount: 1.0,
            mask_blend: MaskBlend::Auto,
            seed: 1,
            hdr: false,
            content_digest: [0; 32],
            num_buffers: 0,
            passes: vec![ResolvedPass {
                kind: FilterPassKind::Point,
                reach: 0,
                scale_div: 1,
                inputs: vec![0],
                output: usize::MAX,
            }],
            params_bytes: Arc::from([]),
            cpu: Arc::new(AlwaysCancelKernel),
            gpu: Arc::new(GpuFilterProgram {
                passes_f32_mask: Vec::new(),
                passes_u8_mask: Vec::new(),
            }),
            gpu_disabled: false,
        };
        let resolved = ResolvedFilters {
            display: vec![filter],
            ..ResolvedFilters::none()
        };
        let mut notices = Vec::new();
        let err = resolved
            .apply_cpu_rgba_rec2020(
                FilterStage::Display,
                &mut buf,
                1,
                1,
                [0, 0],
                [1, 1],
                [1, 1],
                1.0,
                false,
                None,
                Cancel::NEVER,
                &mut notices,
            )
            .unwrap_err();
        assert!(
            err.downcast_ref::<rawmakase_cancel::Cancelled>().is_some(),
            "expected Cancelled error, got: {err:#}"
        );
    }
}
