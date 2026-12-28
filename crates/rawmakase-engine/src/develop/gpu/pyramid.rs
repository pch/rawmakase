//! Shared GPU Laplacian pyramid compute runner for Color Noise Reduction,
//! Luminance Noise Reduction, Texture, and measurement box reduction.
//!
//! Used by both headless exports ([`super::export::ExportBackend`]) and interactive
//! Develop previews ([`super::Processor`]) via [`PyramidHost`], so both paths execute
//! the exact same GPU pyramid kernels and CPU quantile logic.
//!
//! Temporary pyramid working buffers live only for the duration of each stage call
//! and are dropped before downstream banded develop/finish dispatches begin (cached
//! band buffers from a previous photo are released on idle or OOM retry).

use super::uniforms::PyramidParams;
use crate::develop::{
    color_noise::{self, ChromaDenoise, PreDenoiseCa},
    laplacian,
    luminance_noise::{self, LuminanceDenoise},
    texture,
};
use rawmakase_cancel::Cancel;
use std::{sync::mpsc, time::Duration};
use wgpu::util::DeviceExt;

const PIPELINE_NAMES: [&str; 29] = [
    "chroma_extract",
    "down_vec2_h",
    "down_vec2_v",
    "up_vec2_h",
    "up_vec2_v_sub",
    "chroma_block_stats_l0",
    "chroma_block_stats",
    "mask_down_l0",
    "mask_down",
    "up_vec2_v_reconstruct_chroma",
    "up_vec2_v_reconstruct_chroma_writeback",
    "luma_extract",
    "down_f32_h",
    "down_f32_v",
    "up_f32_h",
    "up_f32_v_sub",
    "luma_block_stats",
    "up_f32_v_reconstruct_luma",
    "luma_writeback",
    "texture_extract",
    "up_f32_v_compress_texture",
    "up_f32_v_add_inplace",
    "texture_apply_channel",
    "box_reduce",
    "halve_rgb",
    "chroma_extract_ca",
    "mask_l0_ca",
    "luma_extract_ca",
    "up_vec2_v_reconstruct_chroma_writeback_luma",
];

const P_CHROMA_EXTRACT: usize = 0;
const P_DOWN_VEC2_H: usize = 1;
const P_DOWN_VEC2_V: usize = 2;
const P_UP_VEC2_H: usize = 3;
const P_UP_VEC2_V_SUB: usize = 4;
const P_CHROMA_STATS_L0: usize = 5;
const P_CHROMA_STATS: usize = 6;
const P_MASK_DOWN_L0: usize = 7;
const P_MASK_DOWN: usize = 8;
const P_UP_VEC2_RECON: usize = 9;
const P_UP_VEC2_RECON_WRITEBACK: usize = 10;
const P_LUMA_EXTRACT: usize = 11;
const P_DOWN_F32_H: usize = 12;
const P_DOWN_F32_V: usize = 13;
const P_UP_F32_H: usize = 14;
const P_UP_F32_V_SUB: usize = 15;
const P_LUMA_STATS: usize = 16;
const P_UP_F32_RECON_LUMA: usize = 17;
const P_LUMA_WRITEBACK: usize = 18;
const P_TEXTURE_EXTRACT: usize = 19;
const P_UP_F32_COMPRESS_TEX: usize = 20;
const P_UP_F32_ADD_INPLACE: usize = 21;
const P_TEXTURE_APPLY: usize = 22;
const P_BOX_REDUCE: usize = 23;
const P_HALVE_RGB: usize = 24;
const P_CHROMA_EXTRACT_CA: usize = 25;
const P_MASK_L0_CA: usize = 26;
const P_LUMA_EXTRACT_CA: usize = 27;
const P_UP_VEC2_RECON_WRITEBACK_LUMA: usize = 28;

/// Host abstraction decoupling [`GpuPyramid`] from headless export vs. UI preview submission.
pub(super) trait PyramidHost {
    type Error;
    fn device(&self) -> &wgpu::Device;
    fn submit(&self, encoder: wgpu::CommandEncoder) -> wgpu::SubmissionIndex;
    fn wait(
        &self,
        submission: wgpu::SubmissionIndex,
        cancel: Cancel<'_>,
    ) -> std::result::Result<(), Self::Error>;
    fn cancelled(&self) -> Self::Error;
    fn readback_error(&self, message: String) -> Self::Error;
    fn exceeds_limits(&self, message: String) -> Self::Error;
}

struct TextureLevels {
    levels: Vec<(u32, u32, usize)>,
    residual: (u32, u32),
}

/// Compiled compute pipelines for the shared GPU Laplacian pyramid passes.
pub(super) struct GpuPyramid {
    layout: wgpu::BindGroupLayout,
    pipelines: [wgpu::ComputePipeline; 29],
    dummy: wgpu::Buffer,
}

impl GpuPyramid {
    /// Compiles all pyramid compute pipelines on `device`.
    pub(super) fn new(device: &wgpu::Device) -> Self {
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
            label: Some("Pyramid bindings"),
            entries: &[
                storage(0, true),
                storage(1, true),
                storage(2, false),
                storage(4, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pyramid.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("pyramid.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Pyramid layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipelines = PIPELINE_NAMES.map(|entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        let dummy = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Pyramid dummy"),
            size: 16,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        Self {
            layout,
            pipelines,
            dummy,
        }
    }

    fn alloc_storage(
        device: &wgpu::Device,
        label: &str,
        bytes: u64,
        copy_src: bool,
    ) -> wgpu::Buffer {
        let mut usage = wgpu::BufferUsages::STORAGE;
        if copy_src {
            usage |= wgpu::BufferUsages::COPY_SRC;
        }
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: bytes.next_multiple_of(4).max(16),
            usage,
            mapped_at_creation: false,
        })
    }

    fn check_limits<H: PyramidHost>(
        host: &H,
        max_buffer_bytes: u64,
        w: u32,
        h: u32,
    ) -> std::result::Result<(), H::Error> {
        let limits = host.device().limits();
        let max_binding = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        let max_wg = limits.max_compute_workgroups_per_dimension;
        if max_buffer_bytes > max_binding || w.div_ceil(16) > max_wg || h.div_ceil(16) > max_wg {
            return Err(
                host.exceeds_limits("Pyramid working buffer or dispatch exceeds GPU limits".into())
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: usize,
        src_a: &wgpu::Buffer,
        src_b: &wgpu::Buffer,
        dst: &wgpu::Buffer,
        uniform: PyramidParams,
    ) {
        self.dispatch_with_guide(
            device,
            encoder,
            pipeline,
            src_a,
            src_b,
            dst,
            uniform,
            &self.dummy,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_with_guide(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: usize,
        src_a: &wgpu::Buffer,
        src_b: &wgpu::Buffer,
        dst: &wgpu::Buffer,
        uniform: PyramidParams,
        guide: &wgpu::Buffer,
    ) {
        if uniform.dst_w == 0 || uniform.dst_h == 0 {
            return;
        }
        let u_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Pyramid uniform"),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Pyramid pass bindings"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: src_a.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: src_b.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: dst.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: u_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: guide.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(PIPELINE_NAMES[pipeline]),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipelines[pipeline]);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(uniform.dst_w.div_ceil(16), uniform.dst_h.div_ceil(16), 1);
    }

    /// Copies `bytes` from `src` to a fresh staging buffer, submits `encoder`, waits with
    /// cancellation support, and returns the readback `f32` vector.
    fn submit_and_readback_f32<H: PyramidHost>(
        host: &H,
        mut encoder: wgpu::CommandEncoder,
        src: &wgpu::Buffer,
        float_count: usize,
        cancel: Cancel<'_>,
    ) -> std::result::Result<Vec<f32>, H::Error> {
        if cancel.is_cancelled() {
            return Err(host.cancelled());
        }
        let byte_len = (float_count as u64 * 4).max(4);
        let staging = host.device().create_buffer(&wgpu::BufferDescriptor {
            label: Some("Pyramid readback staging"),
            size: byte_len,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(src, 0, &staging, 0, byte_len);
        let submission = host.submit(encoder);

        let (tx, rx) = mpsc::sync_channel(1);
        let slice = staging.slice(..byte_len);
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        if let Err(err) = host.wait(submission, cancel) {
            staging.unmap();
            return Err(err);
        }
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                staging.unmap();
                return Err(host.readback_error(format!("Pyramid readback map failed: {e}")));
            }
            Err(_) => {
                staging.unmap();
                return Err(host.readback_error("Pyramid readback timed out".into()));
            }
        }
        if cancel.is_cancelled() {
            staging.unmap();
            return Err(host.cancelled());
        }
        let data = {
            let mapped = slice
                .get_mapped_range()
                .map_err(|e| host.readback_error(format!("Pyramid mapped range failed: {e}")))?;
            bytemuck::cast_slice::<u8, f32>(&mapped[..float_count * 4]).to_vec()
        };
        staging.unmap();
        Ok(data)
    }

    /// Runs [`ChromaDenoise`] (with optional pre-denoise Bayer lateral CA) in-place on the
    /// GPU camera RGB buffer `photo` (`width` × `height`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_chroma_denoise<H: PyramidHost>(
        &self,
        host: &H,
        photo: &wgpu::Buffer,
        width: u32,
        height: u32,
        wb: [f32; 3],
        photo_scale: f32,
        denoise: ChromaDenoise,
        chromatic: Option<&PreDenoiseCa>,
        cancel: Cancel<'_>,
    ) -> std::result::Result<(), H::Error> {
        if cancel.is_cancelled() {
            return Err(host.cancelled());
        }
        let offset = -photo_scale.log2();
        let mut levels: Vec<(u32, u32, f32, f32)> = Vec::new();
        let (mut w, mut h) = (width, height);
        for level in 0..=color_noise::LEVELS {
            let photo_level = level as f32 + offset;
            let share = laplacian::filtered_share(photo_level, color_noise::LEVELS + 1);
            if share <= 0. || w < 4 || h < 4 {
                break;
            }
            levels.push((w, h, photo_level, share));
            w = w.div_ceil(2);
            h = h.div_ceil(2);
        }
        if levels.is_empty() {
            debug_assert!(
                chromatic.is_none(),
                "PreDenoiseCa must not be constructed when the chroma pyramid is empty"
            );
            return Ok(());
        }
        let residual_size = (w, h);

        let n0 = u64::from(width) * u64::from(height);
        Self::check_limits(host, n0 * 8, width, height)?;

        let device = host.device();
        let wb_safe = wb.map(|v| v.max(0.001));
        let ca_buf = chromatic.map(|ca| {
            let data = ca.gpu_params(wb);
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Pre-denoise CA params"),
                contents: bytemuck::cast_slice(&data),
                usage: wgpu::BufferUsages::STORAGE,
            })
        });

        // Allocate chroma pyramid planes (`levels.len() + 1`, last is unfiltered residual).
        let mut planes: Vec<wgpu::Buffer> = Vec::with_capacity(levels.len() + 1);
        for &(lw, lh, _, _) in &levels {
            planes.push(Self::alloc_storage(
                device,
                "Chroma pyramid plane",
                u64::from(lw) * u64::from(lh) * 8,
                false,
            ));
        }
        planes.push(Self::alloc_storage(
            device,
            "Chroma pyramid residual",
            u64::from(residual_size.0) * u64::from(residual_size.1) * 8,
            false,
        ));

        // Scratch buffer holds max(ceil(w/2) * h, w * ceil(h/2)) vec2 floats.
        let scratch_px = (u64::from(width.div_ceil(2)) * u64::from(height))
            .max(u64::from(width) * u64::from(height.div_ceil(2)));
        let scratch = Self::alloc_storage(device, "Chroma pyramid scratch", scratch_px * 8, false);

        // Mask ping-pong buffers start at level 1 (`ceil(w/2) x ceil(h/2)`), since level 0
        // reads `photo` directly without allocating a full-res mask buffer.
        let mask_a = if levels.len() > 1 {
            let (w1, h1) = (width.div_ceil(2), height.div_ceil(2));
            Some(Self::alloc_storage(
                device,
                "Chroma mask A",
                u64::from(w1) * u64::from(h1) * 4,
                false,
            ))
        } else {
            None
        };
        let mask_b = if levels.len() > 2 {
            let (w2, h2) = (
                width.div_ceil(2).div_ceil(2),
                height.div_ceil(2).div_ceil(2),
            );
            Some(Self::alloc_storage(
                device,
                "Chroma mask B",
                u64::from(w2) * u64::from(h2) * 4,
                false,
            ))
        } else {
            None
        };

        // Pack all levels' 8x8 block stats into one contiguous buffer for a single readback.
        let mut stats_offsets: Vec<(usize, u32, u32)> = Vec::with_capacity(levels.len());
        let mut total_stat_floats: usize = 0;
        for &(lw, lh, _, _) in &levels {
            let bw = lw / color_noise::BLOCK as u32;
            let bh = lh / color_noise::BLOCK as u32;
            stats_offsets.push((total_stat_floats, bw, bh));
            total_stat_floats += (bw as usize) * (bh as usize) * 2;
        }
        let stats_buf = Self::alloc_storage(
            device,
            "Chroma block stats",
            (total_stat_floats as u64 * 4).max(16),
            true,
        );

        // --- Pass 1: Extract + full top-down pyramid + mask down + block stats ---
        let mut encoder = device.create_command_encoder(&Default::default());
        match &ca_buf {
            Some(ca) => self.dispatch(
                device,
                &mut encoder,
                P_CHROMA_EXTRACT_CA,
                photo,
                ca,
                &planes[0],
                PyramidParams {
                    src_w: width,
                    src_h: height,
                    dst_w: width,
                    dst_h: height,
                    ..Default::default()
                },
            ),
            None => self.dispatch(
                device,
                &mut encoder,
                P_CHROMA_EXTRACT,
                photo,
                &self.dummy,
                &planes[0],
                PyramidParams {
                    src_w: width,
                    src_h: height,
                    dst_w: width,
                    dst_h: height,
                    ..Default::default()
                },
            ),
        }

        for (l, &(lw, lh, _, _)) in levels.iter().enumerate() {
            let (cw, ch) = (lw.div_ceil(2), lh.div_ceil(2));
            // Downsample chroma[l] -> chroma[l + 1]
            self.dispatch(
                device,
                &mut encoder,
                P_DOWN_VEC2_H,
                &planes[l],
                &self.dummy,
                &scratch,
                PyramidParams {
                    src_w: lw,
                    src_h: lh,
                    dst_w: cw,
                    dst_h: lh,
                    ..Default::default()
                },
            );
            self.dispatch(
                device,
                &mut encoder,
                P_DOWN_VEC2_V,
                &scratch,
                &self.dummy,
                &planes[l + 1],
                PyramidParams {
                    src_w: cw,
                    src_h: lh,
                    dst_w: cw,
                    dst_h: ch,
                    ..Default::default()
                },
            );
            // Expand chroma[l + 1] and subtract in-place from chroma[l] -> detail[l]
            self.dispatch(
                device,
                &mut encoder,
                P_UP_VEC2_H,
                &planes[l + 1],
                &self.dummy,
                &scratch,
                PyramidParams {
                    src_w: cw,
                    src_h: ch,
                    dst_w: lw,
                    dst_h: ch,
                    ..Default::default()
                },
            );
            self.dispatch(
                device,
                &mut encoder,
                P_UP_VEC2_V_SUB,
                &scratch,
                &self.dummy,
                &planes[l],
                PyramidParams {
                    src_w: lw,
                    src_h: ch,
                    dst_w: lw,
                    dst_h: lh,
                    ..Default::default()
                },
            );

            // Compute 8x8 block stats for level `l`
            let (stat_off, bw, bh) = stats_offsets[l];
            if l == 0
                && let Some(ca) = &ca_buf
            {
                // Reuse `scratch` (>= W * H * 4 bytes) for the CA-remapped level-0 packed
                // measurability mask so both stats and mask_down read the exact CA samples
                // without allocating a full-res mask buffer.
                if (bw > 0 && bh > 0) || levels.len() > 1 {
                    self.dispatch(
                        device,
                        &mut encoder,
                        P_MASK_L0_CA,
                        photo,
                        ca,
                        &scratch,
                        PyramidParams {
                            src_w: lw,
                            src_h: lh,
                            dst_w: lw,
                            dst_h: lh,
                            ..Default::default()
                        },
                    );
                }
                if bw > 0 && bh > 0 {
                    self.dispatch(
                        device,
                        &mut encoder,
                        P_CHROMA_STATS,
                        &planes[0],
                        &scratch,
                        &stats_buf,
                        PyramidParams {
                            src_w: lw,
                            src_h: lh,
                            dst_w: bw,
                            dst_h: bh,
                            aux0: stat_off as u32,
                            ..Default::default()
                        },
                    );
                }
                if levels.len() > 1 {
                    self.dispatch(
                        device,
                        &mut encoder,
                        P_MASK_DOWN,
                        &scratch,
                        &self.dummy,
                        mask_a.as_ref().expect("mask_a allocated"),
                        PyramidParams {
                            src_w: lw,
                            src_h: lh,
                            dst_w: cw,
                            dst_h: ch,
                            ..Default::default()
                        },
                    );
                }
                continue;
            }
            if bw > 0 && bh > 0 {
                if l == 0 {
                    self.dispatch(
                        device,
                        &mut encoder,
                        P_CHROMA_STATS_L0,
                        &planes[0],
                        photo,
                        &stats_buf,
                        PyramidParams {
                            src_w: lw,
                            src_h: lh,
                            dst_w: bw,
                            dst_h: bh,
                            aux0: stat_off as u32,
                            f0: wb_safe[0],
                            f1: wb_safe[1],
                            f2: wb_safe[2],
                            f3: color_noise::MEASURABLE_PEAK,
                            ..Default::default()
                        },
                    );
                } else {
                    let cur_mask = if l % 2 == 1 {
                        mask_a.as_ref().expect("mask_a allocated")
                    } else {
                        mask_b.as_ref().expect("mask_b allocated")
                    };
                    self.dispatch(
                        device,
                        &mut encoder,
                        P_CHROMA_STATS,
                        &planes[l],
                        cur_mask,
                        &stats_buf,
                        PyramidParams {
                            src_w: lw,
                            src_h: lh,
                            dst_w: bw,
                            dst_h: bh,
                            aux0: stat_off as u32,
                            ..Default::default()
                        },
                    );
                }
            }

            // Downsample measurability mask for level `l + 1` if another level follows.
            if l + 1 < levels.len() {
                if l == 0 {
                    self.dispatch(
                        device,
                        &mut encoder,
                        P_MASK_DOWN_L0,
                        photo,
                        &self.dummy,
                        mask_a.as_ref().expect("mask_a allocated"),
                        PyramidParams {
                            src_w: lw,
                            src_h: lh,
                            dst_w: cw,
                            dst_h: ch,
                            f0: wb_safe[0],
                            f1: wb_safe[1],
                            f2: wb_safe[2],
                            f3: color_noise::MEASURABLE_PEAK,
                            ..Default::default()
                        },
                    );
                } else {
                    let (src_mask, dst_mask) = if l % 2 == 1 {
                        (
                            mask_a.as_ref().expect("mask_a"),
                            mask_b.as_ref().expect("mask_b"),
                        )
                    } else {
                        (
                            mask_b.as_ref().expect("mask_b"),
                            mask_a.as_ref().expect("mask_a"),
                        )
                    };
                    self.dispatch(
                        device,
                        &mut encoder,
                        P_MASK_DOWN,
                        src_mask,
                        &self.dummy,
                        dst_mask,
                        PyramidParams {
                            src_w: lw,
                            src_h: lh,
                            dst_w: cw,
                            dst_h: ch,
                            ..Default::default()
                        },
                    );
                }
            }
        }

        // Read back the tiny block-stats buffer (or submit without readback if 0 blocks).
        let raw_stats = if total_stat_floats > 0 {
            Self::submit_and_readback_f32(host, encoder, &stats_buf, total_stat_floats, cancel)?
        } else {
            let sub = host.submit(encoder);
            host.wait(sub, cancel)?;
            Vec::new()
        };
        drop(mask_a);
        drop(mask_b);
        drop(stats_buf);

        // --- CPU exact quantile & per-level thresholds ---
        let mut thresholds = vec![0f32; levels.len()];
        let mut floors = vec![1f32; levels.len()];
        let mut finer_noise = 0f32;
        let mut finest_noise = 0f32;
        let mut level1_noise = None;
        for (l, &(_, _, photo_level, _)) in levels.iter().enumerate() {
            let (off, bw, bh) = stats_offsets[l];
            let count = (bw as usize) * (bh as usize);
            let mut blocks = Vec::with_capacity(count);
            for b in 0..count {
                let energy = raw_stats[off + b * 2];
                if energy >= 0. {
                    blocks.push((energy, raw_stats[off + b * 2 + 1]));
                }
            }
            let measured = color_noise::smoothest(blocks);
            let noise = color_noise::chain_level_noise(l, measured, finer_noise);
            if l == 0 {
                finest_noise = noise;
            } else if l == 1 {
                level1_noise = measured;
            }
            finer_noise = noise;
            thresholds[l] = denoise.threshold_at(photo_level, noise, finest_noise);
        }
        for (l, &(_, _, photo_level, _)) in levels.iter().enumerate() {
            floors[l] = denoise.unsupported_floor(photo_level, level1_noise, offset);
        }

        if cancel.is_cancelled() {
            return Err(host.cancelled());
        }

        // --- Pass 2: Bottom-up reconstruction + fused level-0 writeback into `photo` ---
        // Coarser levels (`l >= 1`) ping-pong into two smaller buffers (`<= W/2×H/2` and
        // `<= W/4×H/4`) so `planes[l]` (detail) stays read-only for 3×3 directional support.
        // Level 0 fuses reconstruction and writeback directly into `photo`, avoiding an
        // extra full-resolution chroma buffer.
        let recon_a = if levels.len() > 1 {
            let (w1, h1, _, _) = levels[1];
            Some(Self::alloc_storage(
                device,
                "Chroma recon A",
                u64::from(w1) * u64::from(h1) * 8,
                false,
            ))
        } else {
            None
        };
        let recon_b = if levels.len() > 2 {
            let (w2, h2, _, _) = levels[2];
            Some(Self::alloc_storage(
                device,
                "Chroma recon B",
                u64::from(w2) * u64::from(h2) * 8,
                false,
            ))
        } else {
            None
        };
        let luma_ca = ca_buf.as_ref().map(|_| {
            Self::alloc_storage(
                device,
                "Chroma CA luma",
                u64::from(width) * u64::from(height) * 4,
                false,
            )
        });

        let mut encoder = device.create_command_encoder(&Default::default());
        for l in (1..levels.len()).rev() {
            let (lw, lh, _, share) = levels[l];
            let (cw, ch) = (lw.div_ceil(2), lh.div_ceil(2));
            let coarse_buf = if l + 1 == levels.len() {
                &planes[l + 1]
            } else if l % 2 == 1 {
                recon_b.as_ref().expect("recon_b allocated")
            } else {
                recon_a.as_ref().expect("recon_a allocated")
            };
            let dst_buf = if l % 2 == 1 {
                recon_a.as_ref().expect("recon_a allocated")
            } else {
                recon_b.as_ref().expect("recon_b allocated")
            };
            self.dispatch(
                device,
                &mut encoder,
                P_UP_VEC2_H,
                coarse_buf,
                &self.dummy,
                &scratch,
                PyramidParams {
                    src_w: cw,
                    src_h: ch,
                    dst_w: lw,
                    dst_h: ch,
                    ..Default::default()
                },
            );
            self.dispatch(
                device,
                &mut encoder,
                P_UP_VEC2_RECON,
                &scratch,
                &planes[l],
                dst_buf,
                PyramidParams {
                    src_w: lw,
                    src_h: ch,
                    dst_w: lw,
                    dst_h: lh,
                    f0: thresholds[l],
                    f1: share,
                    f2: floors[l],
                    ..Default::default()
                },
            );
        }

        // Level 0: expand coarse into `scratch`, then fuse reconstruction + RGB writeback.
        let (lw, lh, _, share) = levels[0];
        let (cw, ch) = (lw.div_ceil(2), lh.div_ceil(2));
        let coarse0 = if levels.len() > 1 {
            recon_a.as_ref().expect("recon_a allocated")
        } else {
            &planes[1]
        };
        self.dispatch(
            device,
            &mut encoder,
            P_UP_VEC2_H,
            coarse0,
            &self.dummy,
            &scratch,
            PyramidParams {
                src_w: cw,
                src_h: ch,
                dst_w: lw,
                dst_h: ch,
                ..Default::default()
            },
        );
        match (&ca_buf, &luma_ca) {
            (Some(ca), Some(luma)) => {
                self.dispatch(
                    device,
                    &mut encoder,
                    P_LUMA_EXTRACT_CA,
                    photo,
                    ca,
                    luma,
                    PyramidParams {
                        src_w: width,
                        src_h: height,
                        dst_w: width,
                        dst_h: height,
                        ..Default::default()
                    },
                );
                self.dispatch_with_guide(
                    device,
                    &mut encoder,
                    P_UP_VEC2_RECON_WRITEBACK_LUMA,
                    &scratch,
                    &planes[0],
                    photo,
                    PyramidParams {
                        src_w: lw,
                        src_h: ch,
                        dst_w: lw,
                        dst_h: lh,
                        f0: thresholds[0],
                        f1: share,
                        f2: floors[0],
                        ..Default::default()
                    },
                    luma,
                );
            }
            _ => self.dispatch(
                device,
                &mut encoder,
                P_UP_VEC2_RECON_WRITEBACK,
                &scratch,
                &planes[0],
                photo,
                PyramidParams {
                    src_w: lw,
                    src_h: ch,
                    dst_w: lw,
                    dst_h: lh,
                    f0: thresholds[0],
                    f1: share,
                    f2: floors[0],
                    ..Default::default()
                },
            ),
        }
        let sub = host.submit(encoder);
        host.wait(sub, cancel)?;
        Ok(())
    }

    /// Runs [`LuminanceDenoise`] in-place on the GPU camera RGB buffer `photo` (`width` × `height`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_luminance_denoise<H: PyramidHost>(
        &self,
        host: &H,
        photo: &wgpu::Buffer,
        width: u32,
        height: u32,
        wb: [f32; 3],
        photo_scale: f32,
        denoise: LuminanceDenoise,
        cancel: Cancel<'_>,
    ) -> std::result::Result<(), H::Error> {
        if cancel.is_cancelled() {
            return Err(host.cancelled());
        }
        let offset = -photo_scale.log2();
        let mut levels: Vec<(u32, u32, f32, f32)> = Vec::new();
        let (mut w, mut h) = (width, height);
        for level in 0..luminance_noise::LEVELS {
            let photo_level = level as f32 + offset;
            let share = laplacian::filtered_share(photo_level, luminance_noise::LEVELS);
            if share <= 0. || w < 4 || h < 4 {
                break;
            }
            levels.push((w, h, photo_level, share));
            w = w.div_ceil(2);
            h = h.div_ceil(2);
        }
        if levels.is_empty() {
            return Ok(());
        }
        let residual_size = (w, h);

        let n0 = u64::from(width) * u64::from(height);
        Self::check_limits(host, n0 * 4, width, height)?;

        let device = host.device();
        let wb_safe = wb.map(|v| v.max(0.001));

        // Ping-pong Gaussian/reconstructed buffers (`plane_a` holds level 0, `plane_b` holds level 1+).
        let plane_a = Self::alloc_storage(device, "Luma plane A", n0 * 4, false);
        let n1 = u64::from(width.div_ceil(2)) * u64::from(height.div_ceil(2));
        let plane_b = Self::alloc_storage(device, "Luma plane B", n1 * 4, false);
        // The finest band reads clipping from the camera buffer. Coarser
        // bands carry it through the same filter footprint as chroma.
        let n2 = u64::from(width.div_ceil(4)) * u64::from(height.div_ceil(4));
        let mask_a = Self::alloc_storage(device, "Luma noise mask A", n1 * 4, false);
        let mask_b = Self::alloc_storage(device, "Luma noise mask B", n2 * 4, false);

        // Detail bands (`levels.len()` buffers) and residual buffer.
        let mut bands: Vec<wgpu::Buffer> = Vec::with_capacity(levels.len());
        for &(lw, lh, _, _) in &levels {
            bands.push(Self::alloc_storage(
                device,
                "Luma detail band",
                u64::from(lw) * u64::from(lh) * 4,
                false,
            ));
        }
        let scratch_px = (u64::from(width.div_ceil(2)) * u64::from(height))
            .max(u64::from(width) * u64::from(height.div_ceil(2)));
        let scratch = Self::alloc_storage(device, "Luma pyramid scratch", scratch_px * 4, false);

        let mut stats_offsets: Vec<(usize, u32, u32)> = Vec::with_capacity(levels.len());
        let mut total_stat_floats: usize = 0;
        for &(lw, lh, _, _) in &levels {
            let bw = lw / 8;
            let bh = lh / 8;
            stats_offsets.push((total_stat_floats, bw, bh));
            let count = (bw as usize) * (bh as usize) * 2;
            // Two floats per block (`energy`, `clean`). The finest band also supplies
            // the luminance-only fallback stream.
            total_stat_floats += if stats_offsets.len() == 1 {
                2 * count
            } else {
                count
            };
        }
        let stats_buf = Self::alloc_storage(
            device,
            "Luma block stats",
            (total_stat_floats as u64 * 4).max(16),
            true,
        );

        // --- Pass 1: Extract luma + top-down pyramid + detail bands + block stats ---
        let mut encoder = device.create_command_encoder(&Default::default());
        self.dispatch(
            device,
            &mut encoder,
            P_LUMA_EXTRACT,
            photo,
            &self.dummy,
            &plane_a,
            PyramidParams {
                src_w: width,
                src_h: height,
                dst_w: width,
                dst_h: height,
                ..Default::default()
            },
        );

        for (l, &(lw, lh, _, _)) in levels.iter().enumerate() {
            let (cw, ch) = (lw.div_ceil(2), lh.div_ceil(2));
            let (cur, next) = if l % 2 == 0 {
                (&plane_a, &plane_b)
            } else {
                (&plane_b, &plane_a)
            };
            // Downsample cur -> next
            self.dispatch(
                device,
                &mut encoder,
                P_DOWN_F32_H,
                cur,
                &self.dummy,
                &scratch,
                PyramidParams {
                    src_w: lw,
                    src_h: lh,
                    dst_w: cw,
                    dst_h: lh,
                    ..Default::default()
                },
            );
            self.dispatch(
                device,
                &mut encoder,
                P_DOWN_F32_V,
                &scratch,
                &self.dummy,
                next,
                PyramidParams {
                    src_w: cw,
                    src_h: lh,
                    dst_w: cw,
                    dst_h: ch,
                    ..Default::default()
                },
            );
            // Expand next -> scratch, compute band[l] = cur - up(next)
            self.dispatch(
                device,
                &mut encoder,
                P_UP_F32_H,
                next,
                &self.dummy,
                &scratch,
                PyramidParams {
                    src_w: cw,
                    src_h: ch,
                    dst_w: lw,
                    dst_h: ch,
                    ..Default::default()
                },
            );
            self.dispatch(
                device,
                &mut encoder,
                P_UP_F32_V_SUB,
                cur,
                &scratch,
                &bands[l],
                PyramidParams {
                    src_w: lw,
                    src_h: ch,
                    dst_w: lw,
                    dst_h: lh,
                    ..Default::default()
                },
            );
            let (stat_off, bw, bh) = stats_offsets[l];
            let (mask, next_mask) = if l.is_multiple_of(2) {
                (&mask_b, &mask_a)
            } else {
                (&mask_a, &mask_b)
            };
            let mask_input = if l == 0 { photo } else { mask };
            if bw > 0 && bh > 0 {
                self.dispatch_with_guide(
                    device,
                    &mut encoder,
                    P_LUMA_STATS,
                    &bands[l],
                    mask_input,
                    &stats_buf,
                    PyramidParams {
                        src_w: lw,
                        src_h: lh,
                        dst_w: bw,
                        dst_h: bh,
                        aux0: stat_off as u32,
                        aux1: u32::from(l == 0),
                        aux2: luminance_noise::white_threshold(wb_safe).to_bits(),
                        f0: wb_safe[0],
                        f1: wb_safe[1],
                        f2: wb_safe[2],
                        f3: color_noise::MEASURABLE_PEAK,
                        ..Default::default()
                    },
                    cur,
                );
            }
            if l + 1 < levels.len() {
                let pass = if l == 0 { P_MASK_DOWN_L0 } else { P_MASK_DOWN };
                self.dispatch(
                    device,
                    &mut encoder,
                    pass,
                    mask_input,
                    &self.dummy,
                    next_mask,
                    PyramidParams {
                        src_w: lw,
                        src_h: lh,
                        dst_w: cw,
                        dst_h: ch,
                        f0: wb_safe[0],
                        f1: wb_safe[1],
                        f2: wb_safe[2],
                        f3: color_noise::MEASURABLE_PEAK,
                        ..Default::default()
                    },
                );
            }
        }

        let raw_stats = if total_stat_floats > 0 {
            Self::submit_and_readback_f32(host, encoder, &stats_buf, total_stat_floats, cancel)?
        } else {
            let sub = host.submit(encoder);
            host.wait(sub, cancel)?;
            Vec::new()
        };
        drop(mask_a);
        drop(mask_b);
        drop(stats_buf);

        // --- CPU exact quantile & per-level thresholds/strengths ---
        let mut thresholds = vec![0f32; levels.len()];
        let mut strengths = vec![0f32; levels.len()];
        let mut finer_noise = None;
        for (l, &(_, _, photo_level, _)) in levels.iter().enumerate() {
            let (off, bw, bh) = stats_offsets[l];
            let count = (bw as usize) * (bh as usize);
            let estimate = |start| {
                let blocks: Vec<(f32, bool)> = raw_stats[start..start + 2 * count]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .filter_map(|&[energy, clean]| (energy >= 0.).then_some((energy, clean >= 0.5)))
                    .collect();
                luminance_noise::band_noise_from_blocks(&blocks)
            };
            let mut measured = estimate(off);
            if l == 0 && measured.is_none() {
                measured = estimate(off + 2 * count);
            }
            let noise = luminance_noise::chain_level_noise(measured, finer_noise);
            finer_noise = Some(noise);
            thresholds[l] = denoise.threshold_at(photo_level, noise);
            strengths[l] = denoise.strength_at(photo_level);
        }

        if cancel.is_cancelled() {
            return Err(host.cancelled());
        }

        // --- Pass 2: Bottom-up reconstruction + writeback into `photo` ---
        // After `levels.len()` downsamples, the unfiltered residual sits in `plane_a` if
        // `levels.len()` is even, or `plane_b` if odd — which naturally aligns so level `l`
        // reads coarse from `(l + 1) % 2` and writes reconstructed level `l` to `l % 2`,
        // finishing with level 0 in `plane_a`!
        let _ = residual_size;
        let mut encoder = device.create_command_encoder(&Default::default());
        for l in (0..levels.len()).rev() {
            let (lw, lh, _, share) = levels[l];
            let (cw, ch) = (lw.div_ceil(2), lh.div_ceil(2));
            let (coarse_buf, dst_buf) = if l % 2 == 0 {
                (&plane_b, &plane_a)
            } else {
                (&plane_a, &plane_b)
            };
            self.dispatch(
                device,
                &mut encoder,
                P_UP_F32_H,
                coarse_buf,
                &self.dummy,
                &scratch,
                PyramidParams {
                    src_w: cw,
                    src_h: ch,
                    dst_w: lw,
                    dst_h: ch,
                    ..Default::default()
                },
            );
            self.dispatch(
                device,
                &mut encoder,
                P_UP_F32_RECON_LUMA,
                &scratch,
                &bands[l],
                dst_buf,
                PyramidParams {
                    src_w: lw,
                    src_h: ch,
                    dst_w: lw,
                    dst_h: lh,
                    f0: thresholds[l],
                    f1: share,
                    f2: strengths[l],
                    ..Default::default()
                },
            );
        }
        self.dispatch(
            device,
            &mut encoder,
            P_LUMA_WRITEBACK,
            &plane_a,
            &self.dummy,
            photo,
            PyramidParams {
                src_w: width,
                src_h: height,
                dst_w: width,
                dst_h: height,
                ..Default::default()
            },
        );
        let sub = host.submit(encoder);
        host.wait(sub, cancel)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn record_texture_channel(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        photo: &wgpu::Buffer,
        planes: &[wgpu::Buffer],
        scratch: &wgpu::Buffer,
        width: u32,
        height: u32,
        levels: &[(u32, u32, usize)],
        channel: u32,
    ) {
        self.dispatch(
            device,
            encoder,
            P_TEXTURE_EXTRACT,
            photo,
            &self.dummy,
            &planes[0],
            PyramidParams {
                src_w: width,
                src_h: height,
                dst_w: width,
                dst_h: height,
                aux0: channel,
                ..Default::default()
            },
        );
        // Top-down: downsample `planes[k] -> planes[k+1]` and overwrite `planes[k]`
        // in-place with the compressed weighted detail band for level `tex_level`.
        for (k, &(lw, lh, tex_level)) in levels.iter().enumerate() {
            let (cw, ch) = (lw.div_ceil(2), lh.div_ceil(2));
            self.dispatch(
                device,
                encoder,
                P_DOWN_F32_H,
                &planes[k],
                &self.dummy,
                scratch,
                PyramidParams {
                    src_w: lw,
                    src_h: lh,
                    dst_w: cw,
                    dst_h: lh,
                    ..Default::default()
                },
            );
            self.dispatch(
                device,
                encoder,
                P_DOWN_F32_V,
                scratch,
                &self.dummy,
                &planes[k + 1],
                PyramidParams {
                    src_w: cw,
                    src_h: lh,
                    dst_w: cw,
                    dst_h: ch,
                    ..Default::default()
                },
            );
            self.dispatch(
                device,
                encoder,
                P_UP_F32_H,
                &planes[k + 1],
                &self.dummy,
                scratch,
                PyramidParams {
                    src_w: cw,
                    src_h: ch,
                    dst_w: lw,
                    dst_h: ch,
                    ..Default::default()
                },
            );
            self.dispatch(
                device,
                encoder,
                P_UP_F32_COMPRESS_TEX,
                scratch,
                &self.dummy,
                &planes[k],
                PyramidParams {
                    src_w: lw,
                    src_h: ch,
                    dst_w: lw,
                    dst_h: lh,
                    f0: texture::WEIGHTS[tex_level],
                    f1: texture::THRESHOLDS[tex_level],
                    ..Default::default()
                },
            );
        }
        // Bottom-up: expand accumulated detail `planes[k+1]` and add into `planes[k]`.
        if levels.len() >= 2 {
            for k in (0..levels.len() - 1).rev() {
                let (lw, lh, _) = levels[k];
                let (cw, ch) = (lw.div_ceil(2), lh.div_ceil(2));
                self.dispatch(
                    device,
                    encoder,
                    P_UP_F32_H,
                    &planes[k + 1],
                    &self.dummy,
                    scratch,
                    PyramidParams {
                        src_w: cw,
                        src_h: ch,
                        dst_w: lw,
                        dst_h: ch,
                        ..Default::default()
                    },
                );
                self.dispatch(
                    device,
                    encoder,
                    P_UP_F32_ADD_INPLACE,
                    scratch,
                    &self.dummy,
                    &planes[k],
                    PyramidParams {
                        src_w: lw,
                        src_h: ch,
                        dst_w: lw,
                        dst_h: lh,
                        ..Default::default()
                    },
                );
            }
        }
    }

    fn texture_levels(width: u32, height: u32, level_offset: usize) -> TextureLevels {
        let mut levels = Vec::new();
        let (mut w, mut h) = (width, height);
        let mut level = level_offset;
        while level < texture::LEVELS && w >= 4 && h >= 4 {
            levels.push((w, h, level));
            w = w.div_ceil(2);
            h = h.div_ceil(2);
            level += 1;
        }
        TextureLevels {
            levels,
            residual: (w, h),
        }
    }

    /// Runs measured Texture (`texture.rs`) in-place on the GPU camera RGB buffer `photo`
    /// (`width` × `height`), submitting one channel at a time with zero readbacks so
    /// cancellation is checked between channels and each submission stays bounded.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_texture<H: PyramidHost>(
        &self,
        host: &H,
        photo: &wgpu::Buffer,
        width: u32,
        height: u32,
        level_offset: usize,
        amount: f32,
        cancel: Cancel<'_>,
    ) -> std::result::Result<(), H::Error> {
        if cancel.is_cancelled() {
            return Err(host.cancelled());
        }
        let strength = texture::strength(amount);
        if strength == 0. {
            return Ok(());
        }
        let TextureLevels {
            levels,
            residual: residual_size,
        } = Self::texture_levels(width, height, level_offset);
        if levels.is_empty() {
            return Ok(());
        }

        let n0 = u64::from(width) * u64::from(height);
        Self::check_limits(host, n0 * 4, width, height)?;

        let device = host.device();
        let mut planes: Vec<wgpu::Buffer> = Vec::with_capacity(levels.len() + 1);
        for &(lw, lh, _) in &levels {
            planes.push(Self::alloc_storage(
                device,
                "Texture pyramid plane",
                u64::from(lw) * u64::from(lh) * 4,
                false,
            ));
        }
        planes.push(Self::alloc_storage(
            device,
            "Texture pyramid coarse",
            u64::from(residual_size.0) * u64::from(residual_size.1) * 4,
            false,
        ));
        let scratch_px = (u64::from(width.div_ceil(2)) * u64::from(height))
            .max(u64::from(width) * u64::from(height.div_ceil(2)));
        let scratch = Self::alloc_storage(device, "Texture pyramid scratch", scratch_px * 4, false);

        for channel in 0..3u32 {
            if cancel.is_cancelled() {
                return Err(host.cancelled());
            }
            let mut encoder = device.create_command_encoder(&Default::default());
            self.record_texture_channel(
                device,
                &mut encoder,
                photo,
                &planes,
                &scratch,
                width,
                height,
                &levels,
                channel,
            );
            self.dispatch(
                device,
                &mut encoder,
                P_TEXTURE_APPLY,
                &planes[0],
                &self.dummy,
                photo,
                PyramidParams {
                    src_w: width,
                    src_h: height,
                    dst_w: width,
                    dst_h: height,
                    aux0: channel,
                    f0: strength,
                    f1: texture::DETAIL_STEP,
                    ..Default::default()
                },
            );
            let sub = host.submit(encoder);
            host.wait(sub, cancel)?;
        }
        Ok(())
    }

    /// Computes [`texture::TextureDetail`] on the GPU from `photo` (`width` × `height`),
    /// submitting and reading back one channel at a time so Develop's `StageCache` can
    /// reuse the quantized detail across Texture slider movements and mask Texture.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn compute_texture_detail<H: PyramidHost>(
        &self,
        host: &H,
        photo: &wgpu::Buffer,
        width: u32,
        height: u32,
        level_offset: usize,
        cancel: Cancel<'_>,
    ) -> std::result::Result<texture::TextureDetail, H::Error> {
        if cancel.is_cancelled() {
            return Err(host.cancelled());
        }
        let pixel_count = width as usize * height as usize;
        let TextureLevels {
            levels,
            residual: residual_size,
        } = Self::texture_levels(width, height, level_offset);
        if levels.is_empty() {
            return Ok(texture::TextureDetail::from_channels([
                vec![0i16; pixel_count],
                vec![0i16; pixel_count],
                vec![0i16; pixel_count],
            ]));
        }

        let n0 = u64::from(width) * u64::from(height);
        Self::check_limits(host, n0 * 4, width, height)?;

        let device = host.device();
        let mut planes: Vec<wgpu::Buffer> = Vec::with_capacity(levels.len() + 1);
        for (k, &(lw, lh, _)) in levels.iter().enumerate() {
            planes.push(Self::alloc_storage(
                device,
                "Texture pyramid plane",
                u64::from(lw) * u64::from(lh) * 4,
                k == 0,
            ));
        }
        planes.push(Self::alloc_storage(
            device,
            "Texture pyramid coarse",
            u64::from(residual_size.0) * u64::from(residual_size.1) * 4,
            false,
        ));
        let scratch_px = (u64::from(width.div_ceil(2)) * u64::from(height))
            .max(u64::from(width) * u64::from(height.div_ceil(2)));
        let scratch = Self::alloc_storage(device, "Texture pyramid scratch", scratch_px * 4, false);

        let mut channels: [Vec<i16>; 3] = Default::default();
        for (channel, out) in channels.iter_mut().enumerate() {
            if cancel.is_cancelled() {
                return Err(host.cancelled());
            }
            let mut encoder = device.create_command_encoder(&Default::default());
            self.record_texture_channel(
                device,
                &mut encoder,
                photo,
                &planes,
                &scratch,
                width,
                height,
                &levels,
                channel as u32,
            );
            let floats =
                Self::submit_and_readback_f32(host, encoder, &planes[0], pixel_count, cancel)?;
            *out = texture::quantize_detail(&floats);
        }
        Ok(texture::TextureDetail::from_channels(channels))
    }

    /// Box-reduces `photo` (`width` × `height` camera RGB) with active-crop clamping to
    /// `out_w` × `out_h` and reads back the small RGB buffer (matching
    /// `pipeline::sampling::crop_clamped_preview`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn box_reduce<H: PyramidHost>(
        &self,
        host: &H,
        photo: &wgpu::Buffer,
        width: u32,
        height: u32,
        crop: [u32; 4],
        out_w: u32,
        out_h: u32,
        cancel: Cancel<'_>,
    ) -> std::result::Result<Vec<[f32; 3]>, H::Error> {
        self.box_reduce_mode(
            host, photo, width, height, crop, out_w, out_h, false, cancel,
        )
    }

    /// As [`Self::box_reduce`], but keeps signed below-black demosaiced samples unclipped
    /// during box integration (matching `pipeline::sampling::signed_measurement_source`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn box_reduce_signed<H: PyramidHost>(
        &self,
        host: &H,
        photo: &wgpu::Buffer,
        width: u32,
        height: u32,
        crop: [u32; 4],
        out_w: u32,
        out_h: u32,
        cancel: Cancel<'_>,
    ) -> std::result::Result<Vec<[f32; 3]>, H::Error> {
        self.box_reduce_mode(host, photo, width, height, crop, out_w, out_h, true, cancel)
    }

    #[allow(clippy::too_many_arguments)]
    fn box_reduce_mode<H: PyramidHost>(
        &self,
        host: &H,
        photo: &wgpu::Buffer,
        width: u32,
        height: u32,
        crop: [u32; 4],
        out_w: u32,
        out_h: u32,
        signed: bool,
        cancel: Cancel<'_>,
    ) -> std::result::Result<Vec<[f32; 3]>, H::Error> {
        if cancel.is_cancelled() {
            return Err(host.cancelled());
        }
        if width == 0 || height == 0 || out_w == 0 || out_h == 0 {
            return Ok(Vec::new());
        }
        let cx0 = crop[0].min(width - 1);
        let cy0 = crop[1].min(height - 1);
        let cx1 = crop[2].clamp(cx0 + 1, width);
        let cy1 = crop[3].clamp(cy0 + 1, height);
        let out_floats = out_w as usize * out_h as usize * 3;
        Self::check_limits(host, out_floats as u64 * 4, out_w, out_h)?;
        let device = host.device();
        let reduced = Self::alloc_storage(device, "Box reduced copy", out_floats as u64 * 4, true);
        let mut encoder = device.create_command_encoder(&Default::default());
        self.dispatch(
            device,
            &mut encoder,
            P_BOX_REDUCE,
            photo,
            &self.dummy,
            &reduced,
            PyramidParams {
                src_w: width,
                src_h: height,
                dst_w: out_w,
                dst_h: out_h,
                aux0: cx0,
                aux1: cy0,
                aux2: cx1,
                aux3: cy1,
                f0: if signed { 1.0 } else { 0.0 },
                ..Default::default()
            },
        );
        let floats = Self::submit_and_readback_f32(host, encoder, &reduced, out_floats, cancel)?;
        Ok(floats.as_chunks::<3>().0.to_vec())
    }

    /// Repeatedly halves `photo` (`width` × `height` camera RGB) `steps` times (`steps >= 1`)
    /// with 2×2 `clip_at_black` box averaging matching `pyramid.rs::halve`. Intermediate
    /// buffers are dropped once the command buffer completes, returning only the final level's
    /// dimensions and device buffer (`STORAGE | COPY_SRC`).
    pub(super) fn halve_to_level<H: PyramidHost>(
        &self,
        host: &H,
        photo: &wgpu::Buffer,
        width: u32,
        height: u32,
        steps: usize,
        cancel: Cancel<'_>,
    ) -> std::result::Result<(u32, u32, wgpu::Buffer), H::Error> {
        if cancel.is_cancelled() {
            return Err(host.cancelled());
        }
        debug_assert!(steps >= 1 && width > 0 && height > 0);
        let device = host.device();
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut cur_w = width;
        let mut cur_h = height;
        let mut temps: Vec<wgpu::Buffer> = Vec::with_capacity(steps);
        for step in 0..steps {
            let next_w = cur_w.div_ceil(2);
            let next_h = cur_h.div_ceil(2);
            let bytes = next_w as u64 * next_h as u64 * 12;
            Self::check_limits(host, bytes, next_w, next_h)?;
            let is_last = step + 1 == steps;
            let dst = Self::alloc_storage(device, "Preview pyramid level", bytes, is_last);
            let src = temps.last().unwrap_or(photo);
            self.dispatch(
                device,
                &mut encoder,
                P_HALVE_RGB,
                src,
                &self.dummy,
                &dst,
                PyramidParams {
                    src_w: cur_w,
                    src_h: cur_h,
                    dst_w: next_w,
                    dst_h: next_h,
                    ..Default::default()
                },
            );
            temps.push(dst);
            cur_w = next_w;
            cur_h = next_h;
        }
        let sub = host.submit(encoder);
        host.wait(sub, cancel)?;
        let out = temps.pop().expect("steps >= 1 produces a buffer");
        Ok((cur_w, cur_h, out))
    }

    /// Reads back the camera RGB buffer `photo` (`width` × `height`) in bounded 12 MiB
    /// slices directly into `Vec<[f32; 3]>`, avoiding a full-photo staging buffer or an
    /// extra `Vec<f32>` copy. Only needed when CPU-side retouching, Texture, Auto Mask,
    /// range masks, or a fallback path needs CPU pixels (or for a reduced Fit level).
    pub(super) fn readback_photo<H: PyramidHost>(
        host: &H,
        photo: &wgpu::Buffer,
        width: u32,
        height: u32,
        cancel: Cancel<'_>,
    ) -> std::result::Result<Vec<[f32; 3]>, H::Error> {
        const SLICE_PIXELS: usize = 1024 * 1024; // 12 MiB per slice (1M RGB f32 pixels).
        let pixel_count = width as usize * height as usize;
        if pixel_count == 0 {
            return Ok(Vec::new());
        }
        if cancel.is_cancelled() {
            return Err(host.cancelled());
        }
        let slice_pixels = pixel_count.min(SLICE_PIXELS);
        let staging = host.device().create_buffer(&wgpu::BufferDescriptor {
            label: Some("Pyramid readback staging"),
            size: (slice_pixels * 12) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut out = vec![[0f32; 3]; pixel_count];
        let mut offset_px = 0;
        while offset_px < pixel_count {
            if cancel.is_cancelled() {
                return Err(host.cancelled());
            }
            let count_px = (pixel_count - offset_px).min(slice_pixels);
            let src_byte_offset = (offset_px * 12) as u64;
            let byte_len = (count_px * 12) as u64;
            let mut encoder = host.device().create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(photo, src_byte_offset, &staging, 0, byte_len);
            let submission = host.submit(encoder);
            let (tx, rx) = mpsc::sync_channel(1);
            let slice = staging.slice(..byte_len);
            slice.map_async(wgpu::MapMode::Read, move |res| {
                let _ = tx.send(res);
            });
            if let Err(err) = host.wait(submission, cancel) {
                staging.unmap();
                return Err(err);
            }
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    staging.unmap();
                    return Err(host.readback_error(format!("Pyramid readback map failed: {e}")));
                }
                Err(_) => {
                    staging.unmap();
                    return Err(host.readback_error("Pyramid readback timed out".into()));
                }
            }
            if cancel.is_cancelled() {
                staging.unmap();
                return Err(host.cancelled());
            }
            {
                let mapped = slice.get_mapped_range().map_err(|e| {
                    host.readback_error(format!("Pyramid mapped range failed: {e}"))
                })?;
                bytemuck::cast_slice_mut::<[f32; 3], u8>(&mut out[offset_px..offset_px + count_px])
                    .copy_from_slice(&mapped);
            }
            staging.unmap();
            offset_px += count_px;
        }
        Ok(out)
    }
}

#[cfg(test)]
pub(super) fn wgsl_source() -> &'static str {
    include_str!("pyramid.wgsl")
}
