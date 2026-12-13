//! GPU multi-pass extension filter runner shared by [`super::Processor`] (preview & HDR)
//! and [`super::export::ExportBackend`] (banded SDR/HDR export).
//!
//! Compiles hardened WGSL passes lazily by `(content_digest, pass_index, packed_u8_mask)`,
//! enforces adapter storage-buffer / VRAM / work limits via [`fits_filters_for_limits`], records
//! bridge conversions, deterministic resampling, mask extraction, and auto-blending,
//! and reads back a 4-byte `fault` atomic word per submission to catch loop-budget aborts
//! or NaN/Inf outputs without ever displaying or caching a faulted GPU frame.
use crate::color::OutputSpace;
use crate::develop::filters::{
    FilterCtx, MaskBlend, ResolvedFilter, ResolvedFilters, eff_div_and_reach,
};
use crate::develop::masks::MaskWeights;
use crate::model::filters::FilterStage;
use bytemuck::{Pod, Zeroable};
use std::collections::{HashMap, HashSet};
use wgpu::util::DeviceExt;

/// Preview working-set VRAM budget for GPU extension filters (calibrated in Phase 0).
pub(crate) const PREVIEW_FILTER_VRAM_CAP: u64 = 512 << 20;
/// Export band working-set VRAM budget for GPU extension filters (sized for 24–60 MP
/// banded exports with up to 280 px effective reach).
pub(crate) const EXPORT_FILTER_VRAM_CAP: u64 = 384 << 20;
/// Maximum `pixels * RM_MAX_ITERS` work budget per preview submission on the shared UI device.
pub(crate) const MAX_PREVIEW_FILTER_WORK: u64 = 12_000_000_000;
/// Bit set in the GPU fault atomic when a shader exceeds its `RM_MAX_ITERS` loop budget.
const FAULT_BUDGET_BIT: u32 = 1u32 << 31;
/// Minimum `max_storage_buffers_per_shader_stage` required by filter & bridge shaders.
pub(crate) const REQUIRED_STORAGE_BUFFERS: u32 = 7;

/// Sentinel error returned when a GPU filter shader faults (loop budget exceeded or NaN/Inf).
///
/// Unlike device/driver errors, a [`GpuFilterFault`] disables only the faulting filter's
/// `content_digest` on GPU and lets the caller fall back immediately to CPU WASM while
/// keeping the GPU active for filterless renders and healthy filters.
#[derive(Debug)]
pub(crate) struct GpuFilterFault {
    pub(crate) message: String,
}

impl std::fmt::Display for GpuFilterFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for GpuFilterFault {}

/// Color-space bridge mode for `filter_bridge.wgsl`'s `rgb3_to_rgba4` / `rgba4_to_rgb3`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum ColorBridgeMode {
    LinearRec2020 = 0,
    Srgb = 1,
    AdobeRgb = 2,
    ProPhoto = 3,
    HdrLinearProPhoto = 4,
    HdrEncodedProPhoto = 5,
}

impl ColorBridgeMode {
    pub(crate) fn from_output_space(space: OutputSpace) -> Self {
        match space {
            OutputSpace::Srgb => Self::Srgb,
            OutputSpace::AdobeRgb => Self::AdobeRgb,
            OutputSpace::ProPhoto => Self::ProPhoto,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct BridgeParams {
    width: u32,
    height: u32,
    dst_width: u32,
    dst_height: u32,
    mode: u32,
    write_judged: u32,
    scale_div: u32,
    mask_groups: u32,
    mask_slot: u32,
    mask_amount: f32,
    packed_u8_mask: u32,
    f32_offset: u32,
}

/// Parameters describing one stage invocation (Display or Finish) on a single plane.
pub(crate) struct StageRun {
    pub(crate) stage: FilterStage,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) origin: [u32; 2],
    pub(crate) full_size: [u32; 2],
    pub(crate) photo_size: [u32; 2],
    pub(crate) render_scale: f32,
    pub(crate) is_hdr: bool,
    pub(crate) in_mode: ColorBridgeMode,
    pub(crate) in_offset: u32,
    pub(crate) out_mode: ColorBridgeMode,
    pub(crate) out_offset: u32,
    /// When `out_mode == Srgb`, writes ROMM ProPhoto at `[3*n..6*n]` of `out_rgb3`.
    pub(crate) write_dual_judged: bool,
}

/// Tracks which filters were recorded into one GPU submission so any non-zero fault bit
/// maps back cleanly to its filter digest.
#[derive(Default)]
pub(crate) struct FilterSubmission {
    recorded: Vec<(u32, [u8; 32], String)>,
}

impl FilterSubmission {
    pub(crate) fn is_empty(&self) -> bool {
        self.recorded.is_empty()
    }

    fn record_filter(&mut self, digest: [u8; 32], name: &str) -> u32 {
        if let Some(&(bit, _, _)) = self.recorded.iter().find(|(_, d, _)| *d == digest) {
            return bit;
        }
        let bit = (self.recorded.len() as u32) % 31;
        self.recorded.push((bit, digest, name.to_owned()));
        bit
    }
}

/// Pure limit/VRAM/work check usable both with a live [`wgpu::Device`] and in unit tests
/// with synthetic [`wgpu::Limits`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn fits_filters_for_limits(
    limits: &wgpu::Limits,
    width: u32,
    height: u32,
    filters: &ResolvedFilters,
    render_scale: f32,
    vram_cap_bytes: u64,
    max_work: Option<u64>,
    mask_groups: usize,
) -> bool {
    if filters.is_empty() {
        return true;
    }
    if filters.any_gpu_disabled() {
        return false;
    }
    if limits.max_storage_buffers_per_shader_stage < REQUIRED_STORAGE_BUFFERS {
        return false;
    }
    let max_wg = limits.max_compute_workgroups_per_dimension;
    if width == 0 || height == 0 || width.div_ceil(16) > max_wg || height.div_ceil(16) > max_wg {
        return false;
    }
    let max_binding = limits
        .max_storage_buffer_binding_size
        .min(limits.max_buffer_size);
    let n = u64::from(width) * u64::from(height);
    let base_rgba = n.saturating_mul(16);
    if base_rgba > max_binding {
        return false;
    }

    let mut has_auto_blend = false;
    let mut has_masked = false;
    // `GpuFilterRunner` retains `inter[0..4]`, `resampled[0..3]`, `dst_small`,
    // `sep_rgba`, and `sep_mask` across all filters in a submission, so size
    // each slot to the maximum demanded across the entire filter list.
    let mut inter_sizes = [0u64; 4];
    let mut resample_slots = [0u64; 3];
    let mut dst_small_bytes: u64 = 0;
    let mut max_sep_rgba_bytes: u64 = 0;
    let mut max_sep_mask_bytes: u64 = 0;
    let mut total_work: u64 = 0;

    for filter in filters.display.iter().chain(&filters.finish) {
        if filter.mask_group.is_some() {
            has_masked = true;
            if filter.mask_blend == MaskBlend::Auto {
                has_auto_blend = true;
            }
        }
        let mut buf_divs = [1u32; 5]; // slot 0 = src (div 1), slots 1..=4 = intermediates
        for pass in &filter.passes {
            let (eff_div, _) = eff_div_and_reach(pass.scale_div, pass.reach, render_scale);
            let pw = u64::from(width.div_ceil(eff_div));
            let ph = u64::from(height.div_ceil(eff_div));
            let pbytes = pw.saturating_mul(ph).saturating_mul(16);
            if pbytes > max_binding {
                return false;
            }
            for (slot_i, &inp_idx) in pass.inputs.iter().take(3).enumerate() {
                let sdiv = buf_divs.get(inp_idx).copied().unwrap_or(1);
                if sdiv != eff_div {
                    resample_slots[slot_i] = resample_slots[slot_i].max(pbytes);
                    if sdiv < eff_div && eff_div / sdiv >= 8 {
                        let sh = u64::from(height.div_ceil(sdiv));
                        let sep = pw.saturating_mul(sh).saturating_mul(16);
                        if sep > max_binding {
                            return false;
                        }
                        max_sep_rgba_bytes = max_sep_rgba_bytes.max(sep);
                    }
                }
            }
            if filter.mask_group.is_some() && eff_div >= 8 {
                let sep_m = pw.saturating_mul(u64::from(height)).saturating_mul(4);
                if sep_m > max_binding {
                    return false;
                }
                max_sep_mask_bytes = max_sep_mask_bytes.max(sep_m);
            }
            if pass.output == usize::MAX {
                if eff_div > 1 {
                    dst_small_bytes = dst_small_bytes.max(pbytes);
                }
            } else if pass.output >= 1 && pass.output <= 4 {
                inter_sizes[pass.output - 1] = inter_sizes[pass.output - 1].max(pbytes);
                buf_divs[pass.output] = eff_div;
            }
            total_work = total_work.saturating_add(
                pw.saturating_mul(ph)
                    .saturating_mul(u64::from(pass.kind.max_gpu_iters())),
            );
        }
    }
    let max_inter_bytes = inter_sizes
        .iter()
        .copied()
        .sum::<u64>()
        .saturating_add(resample_slots.iter().copied().sum::<u64>())
        .saturating_add(dst_small_bytes);

    if let Some(cap) = max_work
        && total_work > cap
    {
        return false;
    }

    let ping_pong_slots = if has_auto_blend { 3u64 } else { 2u64 };
    let mask_bytes = if has_masked {
        let raw = n
            .saturating_mul(mask_groups.max(1) as u64)
            .next_multiple_of(4);
        let f32_plane = n.saturating_mul(4);
        if raw > max_binding || f32_plane > max_binding {
            return false;
        }
        raw + f32_plane + max_sep_mask_bytes
    } else {
        0
    };

    let total_vram = base_rgba
        .saturating_mul(ping_pong_slots)
        .saturating_add(max_inter_bytes)
        .saturating_add(max_sep_rgba_bytes)
        .saturating_add(mask_bytes);
    total_vram <= vram_cap_bytes
}

struct BridgePipelines {
    layout: wgpu::BindGroupLayout,
    rgb3_to_rgba4: wgpu::ComputePipeline,
    rgba4_to_rgb3: wgpu::ComputePipeline,
    downsample_rgba: wgpu::ComputePipeline,
    downsample_rgba_h: wgpu::ComputePipeline,
    downsample_rgba_v: wgpu::ComputePipeline,
    upsample_rgba: wgpu::ComputePipeline,
    extract_mask: wgpu::ComputePipeline,
    extract_mask_h: wgpu::ComputePipeline,
    downsample_mask_v: wgpu::ComputePipeline,
    mask_auto_blend: wgpu::ComputePipeline,
}

impl BridgePipelines {
    fn new(device: &wgpu::Device) -> Self {
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Filter bridge bindings"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage(1, true),
                storage(2, true),
                storage(3, true),
                storage(4, true),
                storage(5, false),
                storage(6, false),
                storage(7, false),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("filter_bridge.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("filter_bridge.wgsl").into()),
        });
        let pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Filter bridge layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pl_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Self {
            layout,
            rgb3_to_rgba4: make("rgb3_to_rgba4"),
            rgba4_to_rgb3: make("rgba4_to_rgb3"),
            downsample_rgba: make("downsample_rgba"),
            downsample_rgba_h: make("downsample_rgba_h"),
            downsample_rgba_v: make("downsample_rgba_v"),
            upsample_rgba: make("upsample_rgba"),
            extract_mask: make("extract_mask"),
            extract_mask_h: make("extract_mask_h"),
            downsample_mask_v: make("downsample_mask_v"),
            mask_auto_blend: make("mask_auto_blend"),
        }
    }
}

/// Reusable GPU filter compute runner, pipeline cache, and fault readback buffers.
pub(crate) struct GpuFilterRunner {
    bridge: BridgePipelines,
    filter_layout: wgpu::BindGroupLayout,
    filter_pipeline_layout: wgpu::PipelineLayout,
    /// Compiled filter pass pipelines keyed by `(content_digest, pass_index, packed_u8_mask)`.
    pipelines: HashMap<([u8; 32], usize, bool), wgpu::ComputePipeline>,
    /// Digests disabled on GPU during this session due to a fault on this device.
    disabled_digests: HashSet<[u8; 32]>,
    // Tiny distinct 16-byte stand-in buffers (separate RO and RW to avoid aliasing).
    dummy_ro: wgpu::Buffer,
    dummy_rw_f32: wgpu::Buffer,
    dummy_rw_rgba: wgpu::Buffer,
    dummy_rw_u32: wgpu::Buffer,
    // Reusable working RGBA buffers: ping, pong, optional blend output, 4 intermediates,
    // 3 resampled input slots, and 1 downsampled dst scratch.
    ping: Option<wgpu::Buffer>,
    pong: Option<wgpu::Buffer>,
    blend: Option<wgpu::Buffer>,
    inter: [Option<wgpu::Buffer>; 4],
    resampled: [Option<wgpu::Buffer>; 3],
    dst_small: Option<wgpu::Buffer>,
    sep_rgba: Option<wgpu::Buffer>,
    raw_mask: Option<wgpu::Buffer>,
    f32_mask: Option<wgpu::Buffer>,
    sep_mask: Option<wgpu::Buffer>,
    /// 4-byte `atomic<u32>` fault buffer written by filter passes.
    fault_buf: wgpu::Buffer,
    /// Double-buffered 4-byte `MAP_READ` staging buffers (slot 0 for preview, 0/1 for export).
    fault_staging: [wgpu::Buffer; 2],
}

impl GpuFilterRunner {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let filter_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Extension filter bindings"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage(1, true),
                storage(2, true),
                storage(3, true),
                storage(4, true),
                storage(5, true),
                storage(6, false),
                storage(7, false),
            ],
        });
        let filter_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Extension filter layout"),
                bind_group_layouts: &[Some(&filter_layout)],
                immediate_size: 0,
            });
        let dummy = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: 16,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let fault_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Extension filter fault"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let make_staging = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: 4,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        };
        Self {
            bridge: BridgePipelines::new(device),
            filter_layout,
            filter_pipeline_layout,
            pipelines: HashMap::new(),
            disabled_digests: HashSet::new(),
            dummy_ro: dummy("Filter dummy RO"),
            dummy_rw_f32: dummy("Filter dummy RW f32"),
            dummy_rw_rgba: dummy("Filter dummy RW rgba"),
            dummy_rw_u32: dummy("Filter dummy RW u32"),
            ping: None,
            pong: None,
            blend: None,
            inter: Default::default(),
            resampled: Default::default(),
            dst_small: None,
            sep_rgba: None,
            raw_mask: None,
            f32_mask: None,
            sep_mask: None,
            fault_buf,
            fault_staging: [
                make_staging("Extension filter fault staging 0"),
                make_staging("Extension filter fault staging 1"),
            ],
        }
    }

    pub(crate) fn release_buffers(&mut self) {
        self.ping = None;
        self.pong = None;
        self.blend = None;
        self.inter = Default::default();
        self.resampled = Default::default();
        self.dst_small = None;
        self.sep_rgba = None;
        self.raw_mask = None;
        self.f32_mask = None;
        self.sep_mask = None;
    }

    pub(crate) fn has_disabled_digest(&self, filters: &ResolvedFilters) -> bool {
        filters
            .display
            .iter()
            .chain(&filters.finish)
            .any(|f| self.disabled_digests.contains(&f.content_digest))
    }

    pub(crate) fn take_disabled_digests(&mut self) -> HashSet<[u8; 32]> {
        std::mem::take(&mut self.disabled_digests)
    }

    pub(crate) fn clear_fault(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.clear_buffer(&self.fault_buf, 0, None);
    }

    pub(crate) fn copy_fault_to_staging(&self, encoder: &mut wgpu::CommandEncoder, slot: usize) {
        encoder.copy_buffer_to_buffer(&self.fault_buf, 0, &self.fault_staging[slot], 0, 4);
    }

    pub(crate) fn fault_staging(&self, slot: usize) -> &wgpu::Buffer {
        &self.fault_staging[slot]
    }

    /// Evaluates the read-back 4-byte fault word. If non-zero, marks every faulting
    /// filter digest disabled on GPU (both locally and via `filters.disable_gpu_digest`)
    /// and returns `Err(GpuFilterFault)`.
    pub(crate) fn check_fault_word(
        &mut self,
        fault_word: u32,
        submission: &FilterSubmission,
        filters: &ResolvedFilters,
    ) -> Result<(), GpuFilterFault> {
        if fault_word == 0 {
            return Ok(());
        }
        let budget = (fault_word & FAULT_BUDGET_BIT) != 0;
        let reason = if budget {
            "exceeded GPU loop budget"
        } else {
            "produced non-finite pixels on GPU"
        };
        let mut names = Vec::new();
        for &(bit, digest, ref name) in &submission.recorded {
            if (fault_word & (1u32 << bit)) != 0 || (fault_word & !FAULT_BUDGET_BIT) == 0 {
                self.disabled_digests.insert(digest);
                filters.disable_gpu_digest(digest, reason.to_owned());
                names.push(name.as_str());
            }
        }
        let list = if names.is_empty() {
            "Extension filter".to_owned()
        } else {
            names.join(", ")
        };
        Err(GpuFilterFault {
            message: format!("{list} {reason}; falling back to CPU"),
        })
    }

    fn ensure_buf(
        device: &wgpu::Device,
        slot: &mut Option<wgpu::Buffer>,
        label: &str,
        bytes: u64,
        usage: wgpu::BufferUsages,
    ) -> wgpu::Buffer {
        let size = bytes.next_multiple_of(4).max(16);
        let reuse = slot
            .as_ref()
            .is_some_and(|b| b.size() >= size && b.size() <= size.saturating_mul(2).max(65536));
        if !reuse {
            *slot = None;
            *slot = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            }));
        }
        slot.clone().expect("buffer allocated")
    }

    fn pass_pipeline(
        &mut self,
        device: &wgpu::Device,
        filters: &ResolvedFilters,
        filter: &ResolvedFilter,
        pass_index: usize,
        packed_u8_mask: bool,
    ) -> anyhow::Result<wgpu::ComputePipeline> {
        let key = (filter.content_digest, pass_index, packed_u8_mask);
        if let Some(p) = self.pipelines.get(&key) {
            return Ok(p.clone());
        }
        let pass_prog = if packed_u8_mask {
            &filter.gpu.passes_u8_mask[pass_index]
        } else {
            &filter.gpu.passes_f32_mask[pass_index]
        };
        let val_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal_scope = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(&filter.filter_id),
            source: wgpu::ShaderSource::Wgsl(pass_prog.wgsl.as_ref().into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(&filter.filter_id),
            layout: Some(&self.filter_pipeline_layout),
            module: &module,
            entry_point: Some("_rm_main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let internal_err = pollster::block_on(internal_scope.pop());
        let val_err = pollster::block_on(val_scope.pop());
        if let Some(err) = val_err.or(internal_err) {
            let reason = format!(
                "{} failed on GPU shader compilation: {err}",
                filter.filter_name
            );
            self.disabled_digests.insert(filter.content_digest);
            filters.disable_gpu_digest(filter.content_digest, reason.clone());
            return Err(anyhow::Error::new(GpuFilterFault { message: reason }));
        }
        self.pipelines.insert(key, pipeline.clone());
        Ok(pipeline)
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_bridge(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::ComputePipeline,
        params: &BridgeParams,
        in_f32: Option<&wgpu::Buffer>,
        in_rgba: Option<&wgpu::Buffer>,
        in_rgba2: Option<&wgpu::Buffer>,
        in_u32: Option<&wgpu::Buffer>,
        out_f32: Option<&wgpu::Buffer>,
        out_rgba: Option<&wgpu::Buffer>,
        out_u32: Option<&wgpu::Buffer>,
        dispatch_w: u32,
        dispatch_h: u32,
    ) {
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Filter bridge params"),
            contents: bytemuck::bytes_of(params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Filter bridge group"),
            layout: &self.bridge.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: in_f32.unwrap_or(&self.dummy_ro).as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: in_rgba.unwrap_or(&self.dummy_ro).as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: in_rgba2.unwrap_or(&self.dummy_ro).as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: in_u32.unwrap_or(&self.dummy_ro).as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: out_f32.unwrap_or(&self.dummy_rw_f32).as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: out_rgba.unwrap_or(&self.dummy_rw_rgba).as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: out_u32.unwrap_or(&self.dummy_rw_u32).as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Filter bridge"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(dispatch_w.div_ceil(16), dispatch_h.div_ceil(16), 1);
    }

    /// Uploads `weights.data` into `self.raw_mask` if any runnable filter in `list` is masked.
    fn upload_masks_if_needed(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        list: &[ResolvedFilter],
        weights: Option<&MaskWeights>,
    ) -> Option<wgpu::Buffer> {
        let needs_mask = list.iter().any(|f| f.mask_group.is_some());
        if !needs_mask {
            return None;
        }
        let w = weights?;
        if w.groups() == 0 || w.data.is_empty() {
            return None;
        }
        let padded_len = w.data.len().next_multiple_of(4);
        let buf = Self::ensure_buf(
            device,
            &mut self.raw_mask,
            "Extension filter raw masks",
            padded_len as u64,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        if padded_len == w.data.len() {
            queue.write_buffer(&buf, 0, &w.data);
        } else {
            let mut padded = Vec::with_capacity(padded_len);
            padded.extend_from_slice(&w.data);
            padded.resize(padded_len, 0);
            queue.write_buffer(&buf, 0, &padded);
        }
        Some(buf)
    }

    /// Records `rgb3 -> rgba4`, all filters for `run.stage`, and `rgba4 -> out_rgb3`
    /// (plus optional separate `extra_judged_rgb3` ProPhoto conversion when `!dual`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_stage(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        filters: &ResolvedFilters,
        weights: Option<&MaskWeights>,
        in_rgb3: &wgpu::Buffer,
        out_rgb3: &wgpu::Buffer,
        extra_judged_rgb3: Option<&wgpu::Buffer>,
        run: &StageRun,
        submission: &mut FilterSubmission,
    ) -> anyhow::Result<()> {
        let list = filters.for_stage(run.stage);
        if list.is_empty() || run.width == 0 || run.height == 0 {
            return Ok(());
        }
        let base_bytes = u64::from(run.width) * u64::from(run.height) * 16;
        let mut cur_rgba = Self::ensure_buf(
            device,
            &mut self.ping,
            "Filter ping rgba",
            base_bytes,
            wgpu::BufferUsages::STORAGE,
        );
        let mut dst_rgba = Self::ensure_buf(
            device,
            &mut self.pong,
            "Filter pong rgba",
            base_bytes,
            wgpu::BufferUsages::STORAGE,
        );
        // Take ownership out of `self.ping`/`self.pong` while running so `self.blend`
        // can never alias either handle; restored unconditionally before returning.
        self.ping = None;
        self.pong = None;

        let res = (|| -> anyhow::Result<()> {
            // 1. Convert rgb3 -> linear Rec.2020 rgba4 into `cur_rgba`.
            self.dispatch_bridge(
                device,
                encoder,
                &self.bridge.rgb3_to_rgba4,
                &BridgeParams {
                    width: run.width,
                    height: run.height,
                    mode: run.in_mode as u32,
                    f32_offset: run.in_offset,
                    ..Default::default()
                },
                Some(in_rgb3),
                None,
                None,
                None,
                None,
                Some(&cur_rgba),
                None,
                run.width,
                run.height,
            );

            let raw_mask_buf = self.upload_masks_if_needed(device, queue, list, weights);
            let mask_groups = weights.map_or(0, MaskWeights::groups);

            // 2. Execute each filter's pass DAG sequentially.
            for (stage_idx, filter) in list.iter().enumerate() {
                let mask_slot = match filter.mask_group {
                    Some(g) => match weights.and_then(|w| w.slot_for_group(g)) {
                        Some(slot) if raw_mask_buf.is_some() => Some(slot),
                        _ => continue, // No active mask coverage for this group: skip safely.
                    },
                    None => None,
                };
                let fault_bit =
                    submission.record_filter(filter.content_digest, &filter.filter_name);
                let params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Extension filter params"),
                    contents: if filter.params_bytes.is_empty() {
                        &[0u8; 16]
                    } else {
                        &filter.params_bytes
                    },
                    usage: wgpu::BufferUsages::STORAGE,
                });

                // Track each named intermediate buffer's (buffer, w, h, eff_div).
                let mut inter_state: [Option<(wgpu::Buffer, u32, u32, u32)>; 4] =
                    Default::default();
                let mut last_f32_mask: Option<(usize, u32)> = None;

                for (pass_idx, pass) in filter.passes.iter().enumerate() {
                    let (eff_div, active_reach) =
                        eff_div_and_reach(pass.scale_div, pass.reach, run.render_scale);
                    let pw = run.width.div_ceil(eff_div);
                    let ph = run.height.div_ceil(eff_div);
                    let pass_bytes = u64::from(pw) * u64::from(ph) * 16;

                    // Resolve and resample up to 3 inputs to `(pw, ph, eff_div)`.
                    let mut bound_inputs: [Option<wgpu::Buffer>; 3] = [None, None, None];
                    for (slot_i, &inp_idx) in pass.inputs.iter().take(3).enumerate() {
                        let (src_buf, sw, sh, sdiv) = if inp_idx == 0 {
                            (cur_rgba.clone(), run.width, run.height, 1u32)
                        } else {
                            inter_state[inp_idx - 1]
                                .clone()
                                .expect("DAG guarantees input buffer was written by earlier pass")
                        };
                        if sdiv == eff_div {
                            bound_inputs[slot_i] = Some(src_buf);
                        } else {
                            let tmp = Self::ensure_buf(
                                device,
                                &mut self.resampled[slot_i],
                                "Filter resampled input",
                                pass_bytes,
                                wgpu::BufferUsages::STORAGE,
                            );
                            if sdiv < eff_div {
                                let k = eff_div / sdiv;
                                if k >= 8 {
                                    // Separable H-box then V-box keeps memory access coalesced
                                    // and is algebraically identical to 2D box averaging.
                                    let sep = Self::ensure_buf(
                                        device,
                                        &mut self.sep_rgba,
                                        "Filter separable downsample rgba",
                                        u64::from(pw) * u64::from(sh) * 16,
                                        wgpu::BufferUsages::STORAGE,
                                    );
                                    self.dispatch_bridge(
                                        device,
                                        encoder,
                                        &self.bridge.downsample_rgba_h,
                                        &BridgeParams {
                                            width: sw,
                                            height: sh,
                                            dst_width: pw,
                                            dst_height: sh,
                                            scale_div: k,
                                            ..Default::default()
                                        },
                                        None,
                                        Some(&src_buf),
                                        None,
                                        None,
                                        None,
                                        Some(&sep),
                                        None,
                                        pw,
                                        sh,
                                    );
                                    self.dispatch_bridge(
                                        device,
                                        encoder,
                                        &self.bridge.downsample_rgba_v,
                                        &BridgeParams {
                                            width: pw,
                                            height: sh,
                                            dst_width: pw,
                                            dst_height: ph,
                                            scale_div: k,
                                            ..Default::default()
                                        },
                                        None,
                                        Some(&sep),
                                        None,
                                        None,
                                        None,
                                        Some(&tmp),
                                        None,
                                        pw,
                                        ph,
                                    );
                                } else {
                                    self.dispatch_bridge(
                                        device,
                                        encoder,
                                        &self.bridge.downsample_rgba,
                                        &BridgeParams {
                                            width: sw,
                                            height: sh,
                                            dst_width: pw,
                                            dst_height: ph,
                                            scale_div: k,
                                            ..Default::default()
                                        },
                                        None,
                                        Some(&src_buf),
                                        None,
                                        None,
                                        None,
                                        Some(&tmp),
                                        None,
                                        pw,
                                        ph,
                                    );
                                }
                            } else {
                                self.dispatch_bridge(
                                    device,
                                    encoder,
                                    &self.bridge.upsample_rgba,
                                    &BridgeParams {
                                        width: sw,
                                        height: sh,
                                        dst_width: pw,
                                        dst_height: ph,
                                        scale_div: sdiv / eff_div,
                                        ..Default::default()
                                    },
                                    None,
                                    Some(&src_buf),
                                    None,
                                    None,
                                    None,
                                    Some(&tmp),
                                    None,
                                    pw,
                                    ph,
                                );
                            }
                            bound_inputs[slot_i] = Some(tmp);
                        }
                    }

                    // Resolve mask buffer for this pass.
                    let (mask_buf, packed_u8) = match (mask_slot, &raw_mask_buf) {
                        (Some(_slot), Some(raw)) if mask_groups == 1 && eff_div == 1 => {
                            (raw.clone(), true)
                        }
                        (Some(slot), Some(raw)) => {
                            let f32_buf = Self::ensure_buf(
                                device,
                                &mut self.f32_mask,
                                "Filter f32 mask",
                                u64::from(pw) * u64::from(ph) * 4,
                                wgpu::BufferUsages::STORAGE,
                            );
                            if last_f32_mask != Some((slot, eff_div)) {
                                if eff_div >= 8 {
                                    let sep = Self::ensure_buf(
                                        device,
                                        &mut self.sep_mask,
                                        "Filter separable downsample mask",
                                        u64::from(pw) * u64::from(run.height) * 4,
                                        wgpu::BufferUsages::STORAGE,
                                    );
                                    self.dispatch_bridge(
                                        device,
                                        encoder,
                                        &self.bridge.extract_mask_h,
                                        &BridgeParams {
                                            width: run.width,
                                            height: run.height,
                                            dst_width: pw,
                                            dst_height: run.height,
                                            scale_div: eff_div,
                                            mask_groups: mask_groups as u32,
                                            mask_slot: slot as u32,
                                            ..Default::default()
                                        },
                                        None,
                                        None,
                                        None,
                                        Some(raw),
                                        None,
                                        None,
                                        Some(&sep),
                                        pw,
                                        run.height,
                                    );
                                    self.dispatch_bridge(
                                        device,
                                        encoder,
                                        &self.bridge.downsample_mask_v,
                                        &BridgeParams {
                                            width: pw,
                                            height: run.height,
                                            dst_width: pw,
                                            dst_height: ph,
                                            scale_div: eff_div,
                                            ..Default::default()
                                        },
                                        None,
                                        None,
                                        None,
                                        Some(&sep),
                                        None,
                                        None,
                                        Some(&f32_buf),
                                        pw,
                                        ph,
                                    );
                                } else {
                                    self.dispatch_bridge(
                                        device,
                                        encoder,
                                        &self.bridge.extract_mask,
                                        &BridgeParams {
                                            width: run.width,
                                            height: run.height,
                                            dst_width: pw,
                                            dst_height: ph,
                                            scale_div: eff_div,
                                            mask_groups: mask_groups as u32,
                                            mask_slot: slot as u32,
                                            ..Default::default()
                                        },
                                        None,
                                        None,
                                        None,
                                        Some(raw),
                                        None,
                                        None,
                                        Some(&f32_buf),
                                        pw,
                                        ph,
                                    );
                                }
                                last_f32_mask = Some((slot, eff_div));
                            }
                            (f32_buf, false)
                        }
                        _ => (self.dummy_ro.clone(), false),
                    };

                    // Resolve output buffer.
                    let (out_buf, upsample_dst_by) = if pass.output == usize::MAX {
                        if eff_div == 1 {
                            (dst_rgba.clone(), None)
                        } else {
                            let small = Self::ensure_buf(
                                device,
                                &mut self.dst_small,
                                "Filter downsampled dst",
                                pass_bytes,
                                wgpu::BufferUsages::STORAGE,
                            );
                            (small, Some(eff_div))
                        }
                    } else {
                        let idx = pass.output - 1;
                        // Defensive guard: never alias an input buffer as read+write output in one pass.
                        if pass.inputs.contains(&pass.output) {
                            let reason = format!(
                                "{} pass {pass_idx} aliases input and output buffer",
                                filter.filter_name
                            );
                            self.disabled_digests.insert(filter.content_digest);
                            filters.disable_gpu_digest(filter.content_digest, reason.clone());
                            return Err(anyhow::Error::new(GpuFilterFault { message: reason }));
                        }
                        let buf = Self::ensure_buf(
                            device,
                            &mut self.inter[idx],
                            "Filter intermediate",
                            pass_bytes,
                            wgpu::BufferUsages::STORAGE,
                        );
                        inter_state[idx] = Some((buf.clone(), pw, ph, eff_div));
                        (buf, None)
                    };

                    let (reach_x, reach_y) = match pass.kind {
                        crate::develop::filters::FilterPassKind::Point => (0, 0),
                        crate::develop::filters::FilterPassKind::Horizontal => (active_reach, 0),
                        crate::develop::filters::FilterPassKind::Vertical => (0, active_reach),
                        crate::develop::filters::FilterPassKind::Neighbourhood => {
                            (active_reach, active_reach)
                        }
                    };
                    let ctx = FilterCtx {
                        origin: [run.origin[0] / eff_div, run.origin[1] / eff_div],
                        buf_size: [pw, ph],
                        full_size: [
                            run.full_size[0].div_ceil(eff_div),
                            run.full_size[1].div_ceil(eff_div),
                        ],
                        photo_size: run.photo_size,
                        scale: run.render_scale / (eff_div as f32),
                        render_scale: run.render_scale,
                        nominal_scale: 1.0 / (pass.scale_div as f32),
                        reach_x,
                        reach_y,
                        seed: filter.seed,
                        is_hdr: run.is_hdr as u32,
                        is_masked: mask_slot.is_some() as u32,
                        mask_amount: filter.mask_amount,
                        pass_index: pass_idx as u32,
                        filter_index: stage_idx as u32,
                        _pad: fault_bit,
                    };
                    let ctx_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("FilterCtx"),
                        contents: bytemuck::bytes_of(&ctx),
                        usage: wgpu::BufferUsages::UNIFORM,
                    });
                    let pipeline =
                        self.pass_pipeline(device, filters, filter, pass_idx, packed_u8)?;
                    let in0 = bound_inputs[0].as_ref().unwrap_or(&self.dummy_ro);
                    let in1 = bound_inputs[1].as_ref().unwrap_or(&self.dummy_ro);
                    let in2 = bound_inputs[2].as_ref().unwrap_or(&self.dummy_ro);
                    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Extension filter group"),
                        layout: &self.filter_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: ctx_buf.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: params_buf.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: in0.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: in1.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 4,
                                resource: in2.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 5,
                                resource: mask_buf.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 6,
                                resource: out_buf.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 7,
                                resource: self.fault_buf.as_entire_binding(),
                            },
                        ],
                    });
                    {
                        let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("Extension filter pass"),
                            timestamp_writes: None,
                        });
                        cpass.set_pipeline(&pipeline);
                        cpass.set_bind_group(0, &group, &[]);
                        cpass.dispatch_workgroups(pw.div_ceil(16), ph.div_ceil(16), 1);
                    }

                    if let Some(up_k) = upsample_dst_by {
                        self.dispatch_bridge(
                            device,
                            encoder,
                            &self.bridge.upsample_rgba,
                            &BridgeParams {
                                width: pw,
                                height: ph,
                                dst_width: run.width,
                                dst_height: run.height,
                                scale_div: up_k,
                                ..Default::default()
                            },
                            None,
                            Some(&out_buf),
                            None,
                            None,
                            None,
                            Some(&dst_rgba),
                            None,
                            run.width,
                            run.height,
                        );
                    }
                }

                // Host auto-blend for masked filters declaring `MaskBlend::Auto`.
                if let (Some(slot), Some(raw)) = (mask_slot, &raw_mask_buf)
                    && filter.mask_blend == MaskBlend::Auto
                {
                    let (blend_mask, packed_u8) = if mask_groups == 1 {
                        (raw.clone(), true)
                    } else {
                        let f32_buf = Self::ensure_buf(
                            device,
                            &mut self.f32_mask,
                            "Filter f32 auto-blend mask",
                            u64::from(run.width) * u64::from(run.height) * 4,
                            wgpu::BufferUsages::STORAGE,
                        );
                        if last_f32_mask != Some((slot, 1)) {
                            self.dispatch_bridge(
                                device,
                                encoder,
                                &self.bridge.extract_mask,
                                &BridgeParams {
                                    width: run.width,
                                    height: run.height,
                                    dst_width: run.width,
                                    dst_height: run.height,
                                    scale_div: 1,
                                    mask_groups: mask_groups as u32,
                                    mask_slot: slot as u32,
                                    ..Default::default()
                                },
                                None,
                                None,
                                None,
                                Some(raw),
                                None,
                                None,
                                Some(&f32_buf),
                                run.width,
                                run.height,
                            );
                        }
                        (f32_buf, false)
                    };
                    let blend_out = Self::ensure_buf(
                        device,
                        &mut self.blend,
                        "Filter auto-blend rgba",
                        base_bytes,
                        wgpu::BufferUsages::STORAGE,
                    );
                    self.dispatch_bridge(
                        device,
                        encoder,
                        &self.bridge.mask_auto_blend,
                        &BridgeParams {
                            width: run.width,
                            height: run.height,
                            mask_amount: filter.mask_amount,
                            packed_u8_mask: packed_u8 as u32,
                            ..Default::default()
                        },
                        None,
                        Some(&cur_rgba),
                        Some(&dst_rgba),
                        Some(&blend_mask),
                        None,
                        Some(&blend_out),
                        None,
                        run.width,
                        run.height,
                    );
                    // Keep `cur_rgba` pointing at the newly blended result and reuse old `cur_rgba` as `blend`.
                    let prev_cur = std::mem::replace(&mut cur_rgba, blend_out);
                    self.blend = Some(prev_cur);
                } else {
                    std::mem::swap(&mut cur_rgba, &mut dst_rgba);
                }
            }

            // 3. Convert final linear Rec.2020 rgba4 -> out_rgb3 (with optional dual judged plane).
            self.dispatch_bridge(
                device,
                encoder,
                &self.bridge.rgba4_to_rgb3,
                &BridgeParams {
                    width: run.width,
                    height: run.height,
                    mode: run.out_mode as u32,
                    write_judged: run.write_dual_judged as u32,
                    f32_offset: run.out_offset,
                    ..Default::default()
                },
                None,
                Some(&cur_rgba),
                None,
                None,
                Some(out_rgb3),
                None,
                None,
                run.width,
                run.height,
            );

            // Optional separate ProPhoto judged buffer when `!dual` and `wants_judged`.
            if let Some(judged_buf) = extra_judged_rgb3 {
                self.dispatch_bridge(
                    device,
                    encoder,
                    &self.bridge.rgba4_to_rgb3,
                    &BridgeParams {
                        width: run.width,
                        height: run.height,
                        mode: ColorBridgeMode::ProPhoto as u32,
                        write_judged: 0,
                        f32_offset: 0,
                        ..Default::default()
                    },
                    None,
                    Some(&cur_rgba),
                    None,
                    None,
                    Some(judged_buf),
                    None,
                    None,
                    run.width,
                    run.height,
                );
            }
            Ok(())
        })();

        // Always restore the two pairwise-distinct ping/pong handles (never aliasing `self.blend`).
        self.ping = Some(cur_rgba);
        self.pong = Some(dst_rgba);
        res
    }
}
